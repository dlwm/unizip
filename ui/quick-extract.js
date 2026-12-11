"use strict";

function createQuickExtractDialog() {
  const dialog = $("quick-extract");
  const form = $("quick-extract-form");
  const advanced = $("quick-extract-advanced");
  const encoding = $("quick-extract-encoding");
  const newFolder = $("quick-extract-new-folder");
  const conflict = $("quick-extract-merge-conflict");
  conflict.replaceChildren(...Array.from($("extract-merge-conflict").options, option => option.cloneNode(true)));
  const password = $("quick-extract-password");
  const credential = $("quick-extract-credential");
  encoding.replaceChildren(...Array.from($("encoding").options, option => option.cloneNode(true)));

  let job = null;
  let running = false;
  let picking = false;
  let output = null;

  function feedback(text = "") {
    $("quick-extract-error").textContent = text;
    $("quick-extract-error").hidden = !text;
  }

  function isComplete(result) {
    return result?.status === "completed" || (result?.status === "merged" && !result.error);
  }

  function renderPolicy() {
    const merge = !newFolder.checked;
    $("quick-extract-merge-option").hidden = !merge;
    $("quick-extract-policy-note").textContent = merge
      ? [t("内容直接写入所选目录。同名文件夹会合并。"),
          extractionMergeWarning(conflict.value)].filter(Boolean).join(" ")
      : t("每个归档新建同名文件夹，同名时自动编号。");
  }

  function render() {
    const { parent, paths, remaining } = job;
    const first = paths[0];
    const folder = parent;
    $("quick-extract-name").textContent = paths.length === 1 ? visibleText(basename(first)) : paths.length + t(" 个压缩包");
    $("quick-extract-name").title = paths.map(visibleText).join("\n");
    $("quick-extract-folder").textContent = folder ? visibleText(folder) : t("请选择文件夹");
    $("quick-extract-folder").title = folder ? visibleText(folder) : "";
    $("quick-extract-pick").hidden = !remaining.length;
    $("quick-extract-pick").disabled = running || picking;
    $("quick-extract-options").disabled = running || picking;
    $("quick-extract-start").hidden = running || !remaining.length || paths.length > 64;
    $("quick-extract-start").disabled = picking || !parent;
    $("quick-extract-start").textContent = remaining.length < paths.length || job.attempted ? t("重试") : t("开始解压");
    $("quick-extract-cancel").hidden = !running;
    $("quick-extract-close").disabled = running || picking;
    $("quick-extract-reveal").hidden = running || !output;
    $("quick-extract-options").hidden = !remaining.length;
    renderPolicy();
  }

  async function chooseDestination() {
    if (picking || running) return;
    picking = true;
    feedback();
    render();
    try {
      const [folder] = await pick("destination", job.parent || dirname(job.paths[0]));
      if (folder) job.parent = folder;
    } catch (error) {
      feedback(message(error));
    } finally {
      picking = false;
      render();
      if (job.parent && !$("quick-extract-start").hidden) $("quick-extract-start").focus();
      else $("quick-extract-pick").focus();
    }
  }

  function update({ index, phase, progress }) {
    if (!running || phase === "finished") return;
    const prefix = job.remaining.length > 1 ? (index + 1) + "/" + job.remaining.length + " · " : "";
    $("quick-extract-progress").textContent = prefix + (progress
      ? t("正在解压 · ") + progress.files.toLocaleString(unizipLocale) + t(" 个文件 · ") + size(progress.bytes)
      : t("正在解压…"));
  }

  async function run() {
    if (running || picking || !job.remaining.length || job.paths.length > 64 ||
        !job.parent) return;
    entryMenu.close();
    feedback();
    running = true;
    job.attempted = true;
    $("quick-extract-cancel").disabled = false;
    $("quick-extract-progress").textContent = t("正在解压…");
    render();
    const entered = password.value;
    password.value = "";
    try {
      const result = await perform({
        mode: "batch_extract", sources: job.remaining, parent: job.parent,
        encoding: encoding.value, placement: newFolder.checked ? "folder" : "merge", layout: "preserve",
        merge_conflict: conflict.value, keep_both: newFolder.checked,
      }, entered, credential.value ? [credential.value] : []);
      for (const item of result.items) job.results.set(item.source, item.result);
      job.remaining = job.paths.filter(path => !isComplete(job.results.get(path)));
      const all = [...job.results.values()];
      const completed = all.filter(isComplete).length;
      const files = all.reduce((sum, item) => sum + (item.files || 0), 0);
      const skipped = all.reduce((sum, item) => sum + (item.skipped || 0), 0);
      const overwritten = all.reduce((sum, item) => sum + (item.overwritten || 0), 0);
      const renamed = all.reduce((sum, item) => sum + (item.renamed || 0), 0);
      output = all.findLast(item => item.path)?.path ?? null;
      if (output) rememberDestination(job.parent);
      const line = job.remaining.length === 0 ? t("解压完成") : completed ? t("部分完成") : t("解压未完成");
      const detail = files ? line + " · " + files.toLocaleString(unizipLocale) + t(" 个文件") : line;
      const resultText = detail + (skipped ? t(" · 跳过 ") + skipped.toLocaleString(unizipLocale) + t(" 项") : "")
        + (overwritten ? t(" · 覆盖 ") + overwritten.toLocaleString(unizipLocale) + t(" 个") : "")
        + (renamed ? t(" · 自动改名 ") + renamed.toLocaleString(unizipLocale) + t(" 个") : "")
        + downloadMarkNote({ source_mark_unavailable: all.some(item => item.source_mark_unavailable) });
      $("quick-extract-progress").textContent = resultText;
      status(resultText, job.remaining.length > 0, Boolean(output));
      if (job.remaining.length) {
        feedback(job.remaining.map(path => {
          const failed = job.results.get(path);
          const reason = failed?.status === "cancelled" ? t("已取消") : message(failed?.error);
          return job.paths.length === 1 ? reason : visibleText(basename(path)) + " · " + reason;
        }).join("\n"));
        if (job.remaining.some(path => job.results.get(path)?.error?.code === "password")) {
          advanced.open = true;
        }
      }
    } catch (error) {
      feedback(message(error));
      $("quick-extract-progress").textContent = t("解压未完成");
      status(message(error), true);
    } finally {
      running = false;
      render();
      if (advanced.open && job.remaining.length) password.focus();
      else $("quick-extract-close").focus();
    }
  }

  form.addEventListener("submit", event => {
    event.preventDefault();
    void run();
  });
  for (const control of [newFolder, conflict]) {
    control.addEventListener("change", renderPolicy);
  }
  $("quick-extract-pick").addEventListener("click", chooseDestination);
  $("quick-extract-close").addEventListener("click", () => dialog.close());
  $("quick-extract-reveal").addEventListener("click", () => $("reveal").click());
  $("quick-extract-cancel").addEventListener("click", async event => {
    const cancel = event.currentTarget;
    cancel.disabled = true;
    try { await native("cancel"); }
    catch (error) { feedback(message(error)); cancel.disabled = false; }
  });
  advanced.addEventListener("toggle", async () => {
    if (!dialog.open || !advanced.open || job.loadedCredentials) return;
    const current = job;
    current.loadedCredentials = true;
    try {
      const choices = await native("vault_list");
      if (!dialog.open || job !== current || !choices.length) return;
      credential.replaceChildren(new Option(t("不选用"), ""), ...choices.map(({ id, label }) => new Option(visibleText(label), id)));
      $("quick-extract-credential-label").hidden = false;
    } catch {
      current.loadedCredentials = false;
    }
  });
  dialog.addEventListener("cancel", event => { if (running || picking) event.preventDefault(); });
  dialog.addEventListener("close", () => {
    password.value = "";
    drainPending();
  });

  function open({ paths }) {
    if (!paths.length) return;
    job = { paths, parent: null, remaining: [...paths], results: new Map() };
    output = null;
    form.reset();
    advanced.open = false;
    encoding.value = "auto";
    conflict.value = "skip";
    credential.replaceChildren(new Option(t("不选用"), ""));
    $("quick-extract-credential-label").hidden = true;
    $("quick-extract-title").textContent = t("解压到…");
    $("quick-extract-progress").textContent = "";
    feedback(paths.length > 64 ? t("一次最多解压 64 个压缩包，请分批选择。") : "");
    render();
    dialog.showModal();
    if (paths.length > 64) return;
    void chooseDestination();
  }

  return { open, update };
}
