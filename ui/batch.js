"use strict";

function createBatchDialog() {
  const dialog = $("batch-dialog");
  const form = $("batch-form");
  const encoding = $("batch-encoding");
  const extractLayout = $("batch-extract-layout");
  const extractPlacement = $("batch-extract-placement");
  const mergeConflict = $("batch-extract-merge-conflict");
  const merging = () => mode === "extract" && extractPlacement.value === "merge";
  extractLayout.value = defaultExtractionLayout();
  extractPlacement.value = defaultExtractionPlacement();
  encoding.replaceChildren(...Array.from($("encoding").options, option => option.cloneNode(true)));

  let items = [];
  let mode = "extract";
  let parent = null;
  let active = null;
  let activeKeys = [];
  let cancelling = false;
  let exporting = false;
  let credentialLoad = null;
  let filters = { extract: "all", test: "all", convert: "all" };
  let detail = null;
  let readingFolder = false;
  const filterButtons = [...$("batch-filters").querySelectorAll("button")];

  const modes = { extract: t("解压"), test: t("校验"), convert: t("转换") };
  const conversionPrefix = "batch-convert";
  const operation = () => modes[mode];
  const resultKey = item => {
    const settings = [mode, encoding.value];
    if (mode === "test") return JSON.stringify(settings);
    settings.push(parent ?? dirname(item.source));
    if (mode === "extract") {
      settings.push(extractLayout.value, extractPlacement.value);
      if (merging()) settings.push(mergeConflict.value);
      return JSON.stringify(settings);
    }
    const format = $("batch-convert-format").value;
    const level = format === "tar" ? "5" : $("batch-convert-compression").value;
    const protection = $("batch-convert-protection").value;
    const encryptNames = format === "seven_zip" && protection === "password" && $("batch-convert-encrypt-names").checked;
    return JSON.stringify([...settings, format, level, protection, encryptNames]);
  };
  const resultOf = item => item.results[resultKey(item)];
  const isComplete = item => {
    const result = resultOf(item);
    return result?.status === "completed" || (result?.status === "merged" && !result.error) ||
      (result?.status === "verified" && result.skipped === 0);
  };
  const canExport = () => items.length > 0 && items.every(resultOf);
  const phaseOf = result => {
    if (result?.status === "merged") return result.error ? "partial" : "completed";
    return result?.status === "verified" && result.skipped ? "partial" : result?.status;
  };
  const settled = result => Boolean(result && result.status !== "running");

  function error(text = "") {
    $("batch-error").textContent = text;
    $("batch-error").hidden = !text;
  }

  function describe(result) {
    switch (result?.status) {
      case "running": return result.detail || t("正在") + operation();
      case "verified":
        return (result.skipped ? t("部分校验") : t("校验通过")) + " · " +
          result.files.toLocaleString(unizipLocale) + t(" 个文件 · ") + size(result.bytes) +
          (result.skipped ? t(" · 跳过 ") + result.skipped.toLocaleString(unizipLocale) + t(" 项") : "");
      case "completed":
        return t("完成 · ") + visibleText(basename(result.path)) + " · " + result.files.toLocaleString(unizipLocale) + t(" 个文件") +
          (result.skipped ? t(" · 拦截 ") + result.skipped.toLocaleString(unizipLocale) + t(" 项") : "") + downloadMarkNote(result);
      case "merged": return describeMerge(result);
      case "skipped": return t("已跳过 · ") + message(result.error);
      case "failed": return t("失败 · ") + message(result.error);
      case "cancelled": return t("已取消");
      default: return t("等待");
    }
  }

  function updateCell(item) {
    const result = resultOf(item);
    item.cell.className = "batch-result " + (phaseOf(result) ?? "");
    item.cell.textContent = describe(result);
    item.cell.title = result?.path ? visibleText(result.path) : item.cell.textContent;
    item.cell.disabled = !settled(result);
  }

  function summary(showPosition = Boolean(active)) {
    const counts = { completed: 0, verified: 0, partial: 0, skipped: 0, failed: 0, cancelled: 0 };
    for (const item of items) {
      const result = resultOf(item);
      const phase = phaseOf(result);
      if (Object.hasOwn(counts, phase)) counts[phase]++;
    }
    const parts = [];
    if (showPosition) {
      const complete = Object.values(counts).reduce((total, count) => total + count, 0);
      parts.push(complete + "/" + items.length);
    }
    if (counts.completed) parts.push(t("完成 ") + counts.completed);
    if (counts.verified) parts.push(t("通过 ") + counts.verified);
    if (counts.partial) parts.push((mode === "test" ? t("部分校验 ") : t("部分写入 ")) + counts.partial);
    if (counts.skipped) parts.push(t("跳过 ") + counts.skipped);
    if (counts.failed) parts.push(t("失败 ") + counts.failed);
    if (counts.cancelled) parts.push(t("取消 ") + counts.cancelled);
    return parts.join(" · ");
  }

  function currentFilter() {
    return active || items.some(item => settled(resultOf(item))) ? filters[mode] : "all";
  }

  function matchesFilter(item, filter) {
    if (filter === "complete") return isComplete(item);
    if (filter === "open") return !isComplete(item);
    if (filter === "failed") {
      const result = resultOf(item);
      return result?.status === "failed" || (result?.status === "merged" && result.error);
    }
    return true;
  }

  function runnableItems() {
    const filter = currentFilter();
    return items.filter(item => matchesFilter(item, filter) && !isComplete(item));
  }

  function syncResults() {
    const hasResults = items.some(item => settled(resultOf(item)));
    const filter = currentFilter();
    let visible = 0;
    for (const item of items) {
      const retrying = filter === "failed" && active?.includes(item) && !settled(resultOf(item));
      item.row.hidden = !matchesFilter(item, filter) && !retrying;
      if (!item.row.hidden) visible++;
    }
    const result = detail && resultOf(detail);
    if (detail && (detail.row.hidden || !settled(result) || !items.includes(detail))) detail = null;
    for (const item of items) item.cell.setAttribute("aria-expanded", String(item === detail));
    $("batch-filters").hidden = !hasResults && filter === "all";
    for (const button of filterButtons) {
      button.setAttribute("aria-pressed", String(button.dataset.batchFilter === filter));
    }
    $("batch-count").textContent = (filter === "all" ? items.length : visible + "/" + items.length) + t(" 个归档");
    $("batch-empty").hidden = visible > 0;
    $("batch-empty").textContent = items.length ? t("当前筛选下没有归档。") : t("添加归档，或将多个文件拖到这里。");
    $("batch-summary").textContent = readingFolder ? t("正在添加文件夹中的归档…") : summary();
    $("batch-detail").hidden = !detail;
    if (detail) {
      $("batch-detail-name").textContent = visibleText(basename(detail.source));
      $("batch-detail-source").textContent = visibleText(detail.source);
      $("batch-detail-result").textContent = describe(result);
      $("batch-detail-output-line").hidden = !result.path;
      $("batch-detail-output").textContent = result.path ? visibleText(result.path) : "";
      $("batch-retry-item").hidden = isComplete(detail);
      $("batch-retry-item").disabled = Boolean(active) || exporting || readingFolder;
    }
  }

  function syncControls() {
    const busy = active !== null || exporting || readingFolder;
    const converting = mode === "convert";
    syncConversionFields(conversionPrefix, converting);
    const queue = runnableItems();
    const filter = currentFilter();
    $("batch-title").textContent = t("批量") + operation();
    $("batch-output").hidden = mode === "test";
    $("batch-extract-settings").hidden = mode !== "extract";
    const settings = $("batch-destination-summary");
    settings.hidden = mode !== "extract";
    const conflictLabel = merging() ? mergeConflict.selectedOptions[0].textContent
      : $("batch-conflict").checked ? t("同名保留两份") : t("遇到同名时停止");
    settings.textContent = [extractPlacement.selectedOptions[0].textContent, extractLayout.selectedOptions[0].textContent,
      conflictLabel].join(" · ");
    $("batch-extract-layout-fields").hidden = mode !== "extract";
    syncExtractionLayout("batch-extract");
    syncExtractionPlacement("batch-extract");
    $("batch-conflict-option").hidden = mode === "test" || merging();
    $("batch-extract-merge-option").hidden = !merging();
    if (!merging()) $("batch-extract-merge-note").hidden = true;
    $("batch-test-hint").hidden = mode !== "test";
    $("batch-convert-options").hidden = !converting;
    $("batch-password-caption").textContent = converting ? t("原包密码（可选）") : t("本批密码（可选）");
    for (const option of Object.keys(modes)) {
      const button = $("batch-mode-" + option);
      button.setAttribute("aria-pressed", String(mode === option));
      button.disabled = busy;
    }
    const clear = $("batch-clear");
    clear.hidden = !items.some(item => matchesFilter(item, filter));
    clear.textContent = { all: t("清空"), complete: t("移除已完成项"), open: t("移除未完成项"), failed: t("移除失败项") }[filter];
    const current = $("batch-add-current");
    current.hidden = !state.listing || state.nested.length > 0 || Boolean(state.listing.embedded_target);
    current.disabled = busy || items.some(item => item.source === state.path) || items.length >= 64;
    current.title = current.hidden ? "" : visibleText(state.path);
    for (const id of ["batch-add", "batch-add-folder", "batch-clear", "batch-options", "batch-output"]) $(id).disabled = busy;
    $("batch-close").disabled = $("batch-dismiss").disabled = active !== null || exporting;
    $("batch-cancel").hidden = !active;
    $("batch-cancel").disabled = cancelling;
    $("batch-start").hidden = Boolean(active) || (items.length > 0 && !queue.length);
    $("batch-start").disabled = busy || !queue.length;
    $("batch-start").textContent = filter === "failed" ? t("重试失败项（") + queue.length + "）" :
      canExport() ? t("重试未完成项（") + queue.length + "）" : t("开始") + operation();
    $("batch-report").hidden = Boolean(active) || !canExport();
    $("batch-report").disabled = exporting || readingFolder;
    const destination = parent ? visibleText(parent) : t("各归档所在文件夹");
    $("batch-destination").textContent = destination;
    $("batch-destination").title = destination;
    $("batch-reset-destination").hidden = !parent;
    recentDestinationOptions("batch-recent-destination", parent);
    syncResults();
  }

  function render() {
    $("batch-rows").replaceChildren(...items.map((item) => {
      const row = element("tr");
      item.row = row;
      const name = element("td");
      const displayName = visibleText(basename(item.source));
      const display = element("span", "batch-file", displayName);
      display.title = visibleText(item.source);
      name.append(display);
      item.cell = button("", "batch-result", () => {
        detail = detail === item ? null : item;
        syncResults();
      });
      item.cell.setAttribute("aria-controls", "batch-detail");
      const result = element("td");
      result.append(item.cell);
      const actions = element("td");
      const label = t("移除 ") + displayName;
      const remove = button("", "button icon-only", () => {
        items = items.filter(entry => entry !== item);
        error();
        render();
      });
      remove.append(icon("close"));
      remove.setAttribute("aria-label", label);
      remove.title = label;
      remove.disabled = active !== null || exporting;
      actions.append(remove);
      row.append(name, result, actions);
      updateCell(item);
      return row;
    }));
    syncControls();
  }

  function add(paths) {
    if (active || exporting) return;
    const known = new Set(items.map(item => item.source));
    const added = [...new Set(paths)].filter(path => !known.has(path));
    if (items.length + added.length > 64) {
      render();
      error(t("一次最多加入 64 个归档。请分批选择。"));
      return;
    }
    error();
    if (added.length) filters[mode] = "all";
    items.push(...added.map(source => ({ source, results: {} })));
    render();
  }

  function reset() {
    items = [];
    detail = null;
    filters = { extract: "all", test: "all", convert: "all" };
    parent = null;
    credentialLoad = null;
    form.reset();
    extractLayout.value = defaultExtractionLayout();
    extractPlacement.value = defaultExtractionPlacement();
    encoding.value = $("encoding").options[0].value;
    $("batch-vault").hidden = true;
    $("batch-vault-note").hidden = true;
    $("batch-credentials").replaceChildren();
    form.querySelector(".batch-advanced").open = false;
  }

  function open(paths = [], initialMode = null) {
    if (dialog.open) return;
    mode = initialMode ?? mode;
    add(paths);
    dialog.showModal();
  }

  async function pickForBatch(kind) {
    if (state.picking) return;
    readingFolder = kind === "archive_folder";
    syncControls();
    try {
      const paths = await pick(kind, parent || archiveDirectory());
      if (!dialog.open || !paths.length) return;
      if (kind !== "destination") add(paths);
      else setDestination(paths[0]);
    } catch (problem) {
      if (dialog.open) error(message(problem));
    } finally {
      readingFolder = false;
      syncControls();
      drainPending();
    }
  }

  async function loadCredentials() {
    if (credentialLoad || !form.querySelector(".batch-advanced").open) return;
    const load = native("vault_list");
    credentialLoad = load;
    try {
      const credentials = await load;
      if (credentialLoad !== load) return;
      $("batch-credentials").replaceChildren(...credentials.map(({ id, label }) => {
        const field = element("label", "", visibleText(label));
        const check = element("input");
        check.type = "checkbox";
        check.value = id;
        field.prepend(check);
        return field;
      }));
      $("batch-vault-note").hidden = true;
      $("batch-vault").hidden = credentials.length === 0;
    } catch (problem) {
      if (credentialLoad !== load) return;
      credentialLoad = null;
      $("batch-vault-note").textContent = message(problem);
      $("batch-vault-note").hidden = false;
    }
  }

  function update({ index, phase, progress, result }) {
    const item = active?.[index];
    if (!item) return;
    const key = activeKeys[index];
    if (phase === "finished") item.results[key] = result;
    else if (phase === "started") item.results[key] = { status: "running" };
    else if (phase === "progress") {
      const detail = progress.files === 0 && progress.bytes === 0 ? t("正在") + operation()
        : operation() + t("中 · ") + progress.files.toLocaleString(unizipLocale) + t(" 个文件 · ") + size(progress.bytes);
      item.results[key] = { status: "running", detail };
    }
    updateCell(item);
    syncResults();
  }

  async function run(queue) {
    if (active || state.picking || exporting || readingFolder || !queue.length) return;
    const converting = mode === "convert";
    if (converting && (!$("batch-convert-protection").reportValidity() || !$("batch-convert-password").reportValidity())) return;
    const conversion = converting ? conversionSettings(conversionPrefix) : null;
    if (converting && !conversion) return error(t("请选择输出保护方式。"));
    const keys = queue.map(resultKey);
    const previous = queue.map(resultOf);
    filters[mode] = currentFilter();
    for (const [index, item] of queue.entries()) delete item.results[keys[index]];
    active = queue;
    activeKeys = keys;
    if (queue.includes(detail)) detail = null;
    cancelling = false;
    error();
    render();
    const password = $("batch-password").value;
    $("batch-password").value = "";
    $("batch-convert-password").value = "";
    const credentials = [...$("batch-credentials").querySelectorAll("input:checked")].map(input => input.value);
    try {
      const result = await perform({
        mode: "batch_" + mode,
        sources: queue.map(item => item.source),
        ...(mode !== "test" ? { parent, keep_both: !merging() && $("batch-conflict").checked } : {}),
        ...(mode === "extract" ? { layout: extractLayout.value, placement: extractPlacement.value } : {}),
        ...(merging() ? { merge_conflict: mergeConflict.value } : {}),
        ...(conversion ? { conversion } : {}),
        encoding: encoding.value,
      }, password, credentials);
      for (const [index, item] of result.items.entries()) queue[index].results[keys[index]] = item.result;
      const output = result.items.findLast(item => Boolean(item.result.path))?.result;
      if (output) rememberDestination(output.status === "merged" ? output.path : dirname(output.path));
      const hasUnmarked = result.items.some(item => item.result.source_mark_unavailable);
      status(t("批量") + operation() + " · " + summary(false) + downloadMarkNote({ source_mark_unavailable: hasUnmarked }), false, Boolean(output));
    } catch (problem) {
      for (const [index, item] of queue.entries()) {
        const key = keys[index];
        if (item.results[key]?.status === "running") item.results[key] = { status: "failed", error: problem };
        if (!item.results[key]) item.results[key] = previous[index];
      }
      error(message(problem));
    } finally {
      active = null;
      activeKeys = [];
      cancelling = false;
      render();
      drainPending();
    }
  }

  form.addEventListener("submit", (event) => {
    event.preventDefault();
    void run(runnableItems());
  });
  for (const button of filterButtons) {
    button.addEventListener("click", () => {
      filters[mode] = button.dataset.batchFilter;
      syncControls();
    });
  }
  $("batch-detail-close").addEventListener("click", () => {
    const cell = detail?.cell;
    detail = null;
    syncResults();
    cell?.focus();
  });
  $("batch-retry-item").addEventListener("click", () => {
    if (detail && !isComplete(detail)) void run([detail]);
  });

  function refreshResults() {
    syncConversionFields(conversionPrefix, mode === "convert");
    detail = null;
    error();
    for (const item of items) updateCell(item);
    syncControls();
  }

  for (const option of Object.keys(modes)) {
    $("batch-mode-" + option).addEventListener("click", () => {
      mode = option;
      refreshResults();
    });
  }
  encoding.addEventListener("change", refreshResults);
  extractLayout.addEventListener("change", refreshResults);
  extractPlacement.addEventListener("change", refreshResults);
  mergeConflict.addEventListener("change", refreshResults);
  $("batch-conflict").addEventListener("change", syncControls);
  for (const field of ["format", "compression", "protection", "encrypt-names"]) {
    $(conversionPrefix + "-" + field).addEventListener("change", refreshResults);
  }
  $("batch-report").addEventListener("click", async () => {
    if (!canExport() || active || exporting || state.picking) return;
    exporting = true;
    error();
    render();
    let exported = false;
    try {
      const output = await native("export_batch_report", {
        operation: mode,
        items: items.map(item => ({ source: item.source, result: resultOf(item) })),
      });
      exported = Boolean(output);
    } catch (problem) {
      error(message(problem));
    } finally {
      exporting = false;
      render();
      if (exported) $("batch-summary").append(t(" · 报告已导出"));
      $("batch-report").focus();
      drainPending();
    }
  });
  $("batch-add").addEventListener("click", () => pickForBatch("archive_batch"));
  $("batch-add-current").addEventListener("click", () => add([state.path]));
  $("batch-add-folder").addEventListener("click", () => pickForBatch("archive_folder"));
  $("batch-clear").addEventListener("click", () => {
    const filter = currentFilter();
    const remaining = items.filter(item => !matchesFilter(item, filter));
    if (remaining.length) {
      items = remaining;
      filters[mode] = "all";
      detail = null;
    } else {
      reset();
    }
    error();
    render();
    $("batch-add").focus();
  });
  function setDestination(path) {
    parent = path;
    refreshResults();
  }

  $("batch-pick-destination").addEventListener("click", () => pickForBatch("destination"));
  $("batch-recent-destination").addEventListener("change", event => {
    if (!event.target.value) return;
    setDestination(event.target.value);
  });
  $("batch-reset-destination").addEventListener("click", () => {
    setDestination(null);
  });
  form.querySelector(".batch-advanced").addEventListener("toggle", loadCredentials);
  $("batch-cancel").addEventListener("click", async () => {
    cancelling = true;
    syncControls();
    try { await native("cancel"); }
    catch (problem) {
      cancelling = false;
      syncControls();
      error(message(problem));
    }
  });
  for (const id of ["batch-close", "batch-dismiss"]) {
    $(id).addEventListener("click", () => { if (!active && !exporting) dialog.close(); });
  }
  dialog.addEventListener("cancel", (event) => { if (active || exporting) event.preventDefault(); });
  dialog.addEventListener("close", () => {
    $("batch-password").value = "";
    $("batch-convert-password").value = "";
    for (const check of $("batch-credentials").querySelectorAll("input:checked")) check.checked = false;
    drainPending();
  });

  function updateExtractionDefault() {
    if (items.length || dialog.open) return;
    extractLayout.value = defaultExtractionLayout();
    extractPlacement.value = defaultExtractionPlacement();
    syncExtractionLayout("batch-extract");
    syncExtractionPlacement("batch-extract");
  }

  return { updateExtractionDefault, open, add, update, isRunning: () => active !== null || exporting || readingFolder };
}
