"use strict";

function archiveSizeSummary(listing) {
  // An embedded ZIP occupies only part of its carrier. For a volume set count all input files.
  const volumes = listing.input_identity?.files;
  const packed = !listing.embedded_zip && volumes?.length > 1
    ? volumes.reduce((total, [, file]) => total + file.stamp.size, 0) : listing.archive_bytes;
  const complete = listing.entries.every(entry => entry.kind === "directory" ||
    (entry.kind === "file" && Number.isSafeInteger(entry.size)));
  const summary = size(packed) + t(" 归档 · ") + size(listing.bytes) + (complete ? t(" 解压后") : t(" 已知文件大小"));
  return summary + (complete ? archiveSizeChange(packed, listing.bytes) : "");
}

function archiveSizeChange(packed, original) {
  if (!original || !Number.isSafeInteger(packed)) return "";
  const difference = packed - original;
  if (!difference) return t(" · 与原始大小相同");
  const percent = Math.abs(difference) / original * 100;
  const change = percent < 0.1 ? t("不足 0.1%") : percent.toLocaleString(unizipLocale, { maximumFractionDigits: 1 }) + "%";
  return (difference > 0 ? t(" · 增大 ") : t(" · 节省 ")) + change;
}

function createPropertiesDialog() {
  const dialog = $("archive-properties");
  let context = null;
  let stamp = null;
  let busy = false;
  let digesting = false;
  let editing = false;
  let comment = "";
  let editable = false;
  const input = $("properties-comment-input");

  function error(text = "") {
    $("properties-error").textContent = text;
    $("properties-error").hidden = !text;
  }

  function compare() {
    const expected = $("properties-expected").value.trim().toLowerCase();
    const value = $("properties-value").value;
    const compatible = /^[a-f0-9]{64}$/.test(expected);
    const matches = compatible && expected === value;
    const result = $("properties-match");
    result.hidden = !expected || !value;
    result.dataset.mismatch = String(!matches);
    result.textContent = !compatible ? t("请输入 64 位十六进制校验值。") : matches ? t("SHA-256 一致") : t("SHA-256 不一致");
  }

  function showEditor(value) {
    editing = value;
    $("properties-comment-section").hidden = !editable && !comment;
    $("properties-comment").textContent = comment;
    $("properties-comment").hidden = editing || !comment;
    $("properties-edit-comment").hidden = editing || !editable;
    $("properties-edit-comment").textContent = comment ? t("编辑注释") : t("添加注释");
    $("properties-comment-editor").hidden = !editing;
    $("properties-sha-section").hidden = editing;
    $("properties-inventory").hidden = editing;
    if (editing) {
      input.value = comment;
      input.focus();
    }
    updateSave();
  }

  function updateSave() {
    $("properties-save-comment").disabled = busy || input.value === comment;
  }

  function setBusy(value) {
    busy = value;
    for (const id of ["properties-close", "properties-hash", "properties-edit-comment", "properties-export", "properties-comment-back", "properties-comment-input"]) {
      $(id).disabled = value;
    }
    updateSave();
  }

  function showProgress(detail, cancelLabel) {
    $("properties-progress").textContent = detail;
    $("properties-task").hidden = !detail;
    $("properties-cancel").textContent = cancelLabel;
    $("properties-cancel").hidden = !cancelLabel;
    $("properties-cancel").disabled = false;
  }

  async function load(digest) {
    if (!context || busy || state.work) return;
    setBusy(true);
    digesting = digest;
    error();
    if (digest) {
      $("properties-value").value = "";
      $("properties-digest").hidden = true;
    }
    showProgress(digest ? t("正在计算 SHA-256…") : t("正在读取属性…"), digest ? t("取消计算") : t("取消读取"));
    try {
      const result = await perform({
        mode: "inspect",
        source: context.source,
        embedded: context.embedded,
        stamp,
        comment: context.zip && !digest,
        digest,
      });
      stamp = result.stamp;
      $("properties-scope").textContent = context.scope + " · " + size(result.bytes);
      if (digest) {
        $("properties-value").value = result.sha256;
        $("properties-digest").hidden = false;
        compare();
      } else {
        comment = visibleText(result.zip_comment ?? "", true).replace(/\r\n?/g, "\n");
        editable = result.can_edit_comment;
        showEditor(false);
      }
    } catch (problem) {
      if (problem?.code !== "cancelled") error(message(problem));
    } finally {
      digesting = false;
      setBusy(false);
      showProgress("", "");
    }
  }

  async function saveComment() {
    if (!editing || !stamp || busy || state.work || state.picking) return;
    const text = input.value;
    const problem = zipCommentProblem(text);
    if (problem) return error(problem);
    error();
    setBusy(true);
    try {
      const suggested = extractionName(context.source) + t("-注释.zip");
      const [path] = await pick("save_zip_comment", context.directory, suggested);
      if (!path) return;
      let name = basename(path);
      if (!name.toLowerCase().endsWith(".zip")) name += ".zip";
      showProgress(t("正在保存 ZIP 注释副本…"), t("取消保存"));
      const result = await perform({
        mode: "rewrite_comment", source: context.source, stamp, comment: text,
        parent: dirname(path), name,
      });
      status(t("ZIP 注释副本已保存"), false, true, result.path);
      dialog.close();
    } catch (problem) {
      if (problem?.code !== "cancelled") error(message(problem));
    } finally {
      setBusy(false);
      showProgress("", "");
    }
  }

  async function exportInventory() {
    if (!context || busy || state.work || state.picking) return;
    error();
    setBusy(true);
    try {
      const path = await native("export_archive_report", {
        archive: archivePathLabel(), format: context.format,
        entries: context.entries, directory: context.directory,
      });
      if (path) {
        status(t("归档目录已导出 · ") + visibleText(basename(path)), false, true);
        dialog.close();
      }
    } catch (problem) {
      error(message(problem));
    } finally {
      setBusy(false);
    }
  }

  function canLeave() {
    return !busy && (!editing || input.value === comment || window.confirm(t("放弃尚未保存的 ZIP 注释？")));
  }

  function open() {
    const { path: source, listing } = state;
    if (!source || !listing || state.work || state.opening || modalOpen()) return;
    const embedded = listing.embedded_target ?? null;
    const format = listing.embedded_zip ? (listing.embedded_zip.zip64 ? t("内嵌 ZIP64") : t("内嵌 ZIP")) : listing.format;
    context = {
      source,
      directory: archiveDirectory(),
      entries: listing.entries,
      format,
      embedded,
      zip: Boolean(embedded) || /^zip\b/i.test(listing.format),
      scope: embedded ? t("内嵌范围 SHA-256") : t("当前文件 SHA-256"),
    };
    stamp = null;
    error();
    $("properties-name").textContent = visibleText(basename(source));
    $("properties-path").textContent = visibleText(archivePathLabel());
    $("properties-format").textContent = visibleText(format + " · " + listing.engine);
    $("properties-size").textContent = archiveSizeSummary(listing);
    const counts = { file: 0, directory: 0, blocked: 0, encrypted: 0 };
    for (const entry of listing.entries) {
      counts[entry.kind]++;
      if (entry.encrypted) counts.encrypted++;
    }
    const labels = { file: t("文件"), directory: t("显式文件夹"), blocked: t("拦截"), encrypted: t("加密") };
    $("properties-counts").textContent = Object.entries(labels)
      .filter(([key]) => key === "file" || counts[key] > 0)
      .map(([key, label]) => label + " " + counts[key].toLocaleString(unizipLocale))
      .join(" · ");
    comment = "";
    editable = false;
    showEditor(false);
    $("properties-digest").hidden = true;
    $("properties-value").value = $("properties-expected").value = "";
    $("properties-scope").textContent = context.scope;
    dialog.showModal();
    void load(false);
  }

  $("properties-hash").addEventListener("click", () => load(true));
  $("properties-edit-comment").addEventListener("click", () => {
    error();
    showEditor(true);
  });
  $("properties-comment-back").addEventListener("click", () => {
    if (!canLeave()) return;
    error();
    showEditor(false);
    $("properties-edit-comment").focus();
  });
  input.addEventListener("input", updateSave);
  $("properties-save-comment").addEventListener("click", saveComment);
  $("properties-export").addEventListener("click", exportInventory);
  $("properties-expected").addEventListener("input", compare);
  $("properties-cancel").addEventListener("click", async () => {
    $("properties-cancel").disabled = true;
    try { await native("cancel"); }
    catch (problem) {
      $("properties-cancel").disabled = false;
      error(message(problem));
    }
  });
  $("properties-close").addEventListener("click", () => { if (canLeave()) dialog.close(); });
  dialog.addEventListener("cancel", (event) => { if (!canLeave()) event.preventDefault(); });
  dialog.addEventListener("close", () => {
    context = null;
    drainPending();
  });

  return {
    open,
    update(progress) {
      if (digesting) $("properties-progress").textContent = t("正在计算 SHA-256 · ") + size(progress.bytes);
      else if (editing && busy) $("properties-progress").textContent = t("正在复制 ZIP · ") + size(progress.bytes);
    },
  };
}
