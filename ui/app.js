"use strict";

const $ = (id) => document.getElementById(id);
const tauri = window.__TAURI__;
const quickCreateWindow = window.__UNIZIP_QUICK_CREATE__ === true;
if (quickCreateWindow) document.documentElement.dataset.window = "quick-create";
const glyphs = {
  settings: '<path d="M4 7h16M4 17h16"/><circle cx="9" cy="7" r="2" fill="var(--sidebar)"/><circle cx="15" cy="17" r="2" fill="var(--sidebar)"/>',
  more: '<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>',
  convert: '<path d="M4 7h15m-4-4 4 4-4 4M20 17H5m4-4-4 4 4 4"/>',
  layers: '<path d="m12 3 9 5-9 5-9-5 9-5Zm-9 9 9 5 9-5M3 16l9 5 9-5"/>',
  key: '<circle cx="8" cy="14" r="4"/><path d="m11 11 8-8m-4 4 3 3m-1-5 3 3"/>',
  shield: '<path d="m12 3 8 3v5c0 5-3 8-8 10-5-2-8-5-8-10V6l8-3Z"/><path d="m9 12 2 2 4-4"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  "folder-open": '<path d="M3 18V6a2 2 0 0 1 2-2h5l2 2h6a2 2 0 0 1 2 2v2M3 18l3-7h16l-3 7H3Z"/>',
  folder: '<path d="M3 6a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6Z"/>',
  file: '<path d="M6 3h8l4 4v14H6V3Z"/><path d="M14 3v5h4M9 13h6m-6 4h6"/>',
  archive: '<path d="M5 7h14v13H5zM3 3h18v4H3zM10 11h4"/>',
  download: '<path d="M12 3v12m-4-4 4 4 4-4M4 15v5h16v-5"/>',
  "stack-download": '<path d="M4 7h4m-4 5h4m-4 5h4m7-13v13m-5-5 5 5 5-5"/>',
  down: '<path d="m6 9 6 6 6-6"/>',
  left: '<path d="m15 6-6 6 6 6"/>',
  right: '<path d="m9 6 6 6-6 6"/>',
  up: '<path d="M12 19V5m-6 6 6-6 6 6"/>',
  close: '<path d="m6 6 12 12M18 6 6 18"/>',
  "check-circle": '<circle cx="12" cy="12" r="9"/><path d="m8 12 3 3 5-6"/>',
  search: '<circle cx="10" cy="10" r="6"/><path d="m14 14 5 5"/>',
  refresh: '<path d="M20 10a8 8 0 1 0-2 8m2-12v5h-5"/>',
  language: '<path d="M3 6h11m-5-3v3m3 0c-1 5-4 8-8 10m2-7c1 2 3 4 6 6m2 5 4-10 4 10m-6-4h4"/>',
  alert: '<path d="M12 3 2 20h20L12 3Zm0 6v4m0 3v1"/>',
  edit: '<path d="m14 6 4 4M3 21l4-1 13-13-3-3L4 17l-1 4Z"/>',
  eye: '<path d="M2 12s4-6 10-6 10 6 10 6-4 6-10 6-10-6-10-6Z"/><circle cx="12" cy="12" r="2.5"/>',
  lock: '<rect x="6" y="10" width="12" height="10" rx="2"/><path d="M8 10V7a4 4 0 0 1 8 0v3m-4 4v2"/>',
};

function element(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

function icon(name) {
  const span = element("span", `icon ${name}`);
  span.setAttribute("aria-hidden", "true");
  span.innerHTML = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">${glyphs[name]}</svg>`;
  return span;
}

for (const node of document.querySelectorAll("[data-icon]")) node.prepend(icon(node.dataset.icon));

function button(label, style, action) {
  const node = element("button", style, label);
  node.type = "button";
  node.addEventListener("click", action);
  return node;
}

function native(command, args) {
  if (!tauri) return Promise.reject({ message: t("请从 UniZip 桌面应用运行此操作。") });
  return tauri.core.invoke(command, args);
}

const state = {
  view: "work", path: null, listing: null, folders: new Map(), folder: "", blocked: 0,
  selected: new Map(), page: 0, visible: [], sort: "name", descending: false,
  work: false, opening: false, picking: false, pending: null,
  pendingBatch: [], pendingCreate: [], pendingExtraction: [], nested: [],
  credentials: [], recent: loadRecent(), operation: null, newArchivePath: null, embeddedChoices: null,
  folderViews: new Map(), searchOrigin: null, panelScroll: {}, vaultLoading: false, vaultError: null, vaultSaving: false,
};

const modeNames = { list: t("读取压缩包"), extract: t("解压"), batch_extract: t("批量解压"), batch_test: t("批量校验"), batch_convert: t("批量转换"), test: t("校验归档"), convert: t("转换归档"), create: t("正在压缩"), create_embedded: t("创建内嵌 ZIP"), preview: t("读取预览"), save_entry: t("另存文件"), open_nested: t("读取内层归档"), open_entry: t("正在打开文件"), revise: t("写入并校验 ZIP 副本"), scan_embedded: t("查找内嵌压缩包"), save_embedded: t("另存内嵌 ZIP"), inspect: t("读取归档属性"), rewrite_comment: t("保存 ZIP 注释副本") };
const pageSize = 150;
const sourcePageSize = 50;
const collator = new Intl.Collator(unizipLocale, { numeric: true, sensitivity: "base" });
const dateFormat = new Intl.DateTimeFormat(unizipLocale, { year: "numeric", month: "2-digit", day: "2-digit" });
const integerSize = new Intl.NumberFormat(unizipLocale, { maximumFractionDigits: 0 });
const decimalSize = new Intl.NumberFormat(unizipLocale, { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const archiveExtensions = /\.(?:tar\.(?:gz|bz2|xz|zst|lz4|lzma|lz)|(?:zipx?|7z)(?:\.001)?|rar|tar|tgz|gz|bz2|xz|zst|lz4|lz|lzma|z|cpio|ar|deb|rpm|cab|lha|lzh|xar|pkg|iso|warc|jar|epub|apk)$/i;

function extractionName(path) {
  const name = basename(path);
  const stem = name.replace(archiveExtensions, "");
  if (stem !== name) return stem || t("已解压");
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) : t("{0}-解压", name);
}
const suffixes = { zip: ".zip", seven_zip: ".7z", tar: ".tar", tar_gz: ".tar.gz" };

function loadRecent() {
  try {
    const recent = JSON.parse(localStorage.getItem("unizip-recent") || "[]");
    return Array.isArray(recent) ? recent.filter((x) => typeof x === "string").slice(0, 8) : [];
  } catch { return []; }
}

function saveRecent() {
  try { localStorage.setItem("unizip-recent", JSON.stringify(state.recent)); } catch { /* storage is optional */ }
}

function basename(path) {
  return path.split(/[\\/]/).pop() || path;
}

function dirname(path) {
  const index = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
  if (index < 0) return null;
  return path.slice(0, index + Number(index === 0 || path[index - 1] === ":"));
}

function size(bytes) {
  if (bytes === null || bytes === undefined) return "—";
  if (bytes < 1024) return `${integerSize.format(bytes)} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let unit = 0;
  bytes /= 1024;
  while (bytes >= 1024 && unit < units.length - 1) { bytes /= 1024; unit++; }
  return `${(bytes < 10 ? decimalSize : integerSize).format(bytes)} ${units[unit]}`;
}

const suspiciousFileSuffix = /^(?:app|appimage|bat|chm|cmd|com|cpl|command|desktop|dll|exe|hta|jar|js|jse|lnk|msi|msix|msp|pif|ps1|reg|scf|scr|sh|url|vbe|vbs|webloc|wsf)$/i;

function fileSuffix(path) {
  const name = basename(path);
  const dot = name.lastIndexOf(".");
  if (dot < 0) return "";
  const suffix = name.slice(dot + 1);
  return /^[a-z0-9][a-z0-9_+-]{0,15}$/i.test(suffix) ? suffix : "";
}

function visibleText(text, multiline = false) {
  return text.replace(/[\u0000-\u001f\u007f-\u009f\u00a0\u00ad\u034f\u061c\u1680\u180e\u2000-\u200f\u2028-\u202f\u205f-\u206f\u3000\ufeff]/gu,
    (character) => multiline && ["\n", "\r", "\t"].includes(character)
      ? character : "\\u" + character.codePointAt(0).toString(16).padStart(4, "0"));
}

function message(error, multiline = false) {
  const detail = error?.message || (typeof error === "string" ? error : null);
  return visibleText(detail ? translateNative(detail) : t("操作未能完成。"), multiline);
}

function zipCommentProblem(text) {
  return new TextEncoder().encode(text).length > 65535 ? t("ZIP 注释最多 65,535 字节。") : "";
}

function status(text, isError = false, reveal = false, openPath = null, openLabel = t("打开新归档")) {
  $("status-label").textContent = text;
  $("status-label").title = text;
  $("status-label").parentElement.classList.toggle("error", isError);
  $("reveal").hidden = !reveal;
  state.newArchivePath = openPath;
  $("open-result-label").textContent = openLabel;
  $("open-result").hidden = !openPath;
}

function recentFolderLabel(path) {
  const peers = state.recent.filter(other => other !== path && basename(other) === basename(path));
  if (!peers.length) return "";
  const parent = dirname(path);
  if (!parent) return ".";
  const separator = parent.includes("/") ? "/" : "\\";
  const folders = parent.split(separator);
  const otherFolders = peers.map(other => dirname(other) ?? ".");
  for (let depth = 1; depth < folders.length; depth++) {
    const suffix = folders.slice(-depth).join(separator);
    if (suffix && !otherFolders.some(other => other === suffix || other.endsWith(separator + suffix))) return suffix;
  }
  return parent;
}

function removeRecent(path) {
  const index = state.recent.indexOf(path);
  if (index < 0) return;
  state.recent.splice(index, 1);
  saveRecent();
  recents();
  const entries = $("recents").querySelectorAll(".recent");
  (entries[Math.min(index, entries.length - 1)] ?? $("nav-work")).focus();
}

function recents() {
  $("clear-recent").hidden = state.recent.length === 0;
  $("recents").replaceChildren();
  for (const path of state.recent) {
    const recent = button("", "recent", () => {
      if (path === state.path && !state.nested.length && !state.opening && !state.work) show("work");
      else openArchive(path);
    });
    recent.prepend(icon("archive"));
    const name = basename(path);
    const file = element("span", "recent-file");
    file.append(element("span", "", visibleText(name)));
    const folder = recentFolderLabel(path);
    if (folder) file.append(element("small", "recent-folder", visibleText(folder)));
    recent.append(file);
    if (path === rootArchivePath()) recent.setAttribute("aria-current", "true");
    recent.title = visibleText(path);
    const remove = button("", "quiet recent-remove", () => removeRecent(path));
    remove.append(icon("close"));
    remove.title = t("从最近打开移除");
    remove.setAttribute("aria-label", remove.title + " · " + visibleText(path));
    const row = element("div", "recent-row");
    row.append(recent, remove);
    $("recents").append(row);
  }
  if (!state.recent.length) $("recents").append(element("p", "no-recents", t("暂无记录")));
}

function show(view) {
  const scrollContainers = { work: "file-list", vault: "vault", info: "info", settings: "settings" };
  const changed = view !== state.view;
  if (changed) entryMenu.close();
  if (changed) state.panelScroll[state.view] = $(scrollContainers[state.view]).scrollTop;
  state.view = view;
  $("workspace").hidden = view !== "work";
  $("vault").hidden = view !== "vault";
  $("info").hidden = view !== "info";
  $("settings").hidden = view !== "settings";
  for (const name of ["work", "vault", "info", "settings"]) {
    const selected = name === view;
    $("nav-" + name).classList.toggle("active", selected);
    if (selected) $("nav-" + name).setAttribute("aria-current", "page");
    else $("nav-" + name).removeAttribute("aria-current");
  }
  $("toolbar-filter").hidden = view !== "work";
  if (view === "settings") void loadIntegration();
  if (changed) $(scrollContainers[view]).scrollTop = state.panelScroll[view] ?? 0;
  updateArchiveActions();
  if (view === "vault") refreshVault();
}

async function pick(kind, directory, fileName = null) {
  if (state.picking) return [];
  state.picking = true;
  try { return await native("choose", { kind, directory, fileName }); }
  finally { state.picking = false; }
}

async function chooseArchive() {
  if (state.work || state.opening) return;
  try {
    const [path] = await pick("archive", archiveDirectory());
    if (path) await openArchive(path);
  } catch (error) { status(message(error), true); }
  finally { drainPending(); }
}

function canPreview(entry) {
  return entry?.kind === "file" && (entry.size === null || entry.size <= 256 * 1024);
}

function selectedFile() {
  if (state.selected.size !== 1) return null;
  const entry = state.selected.values().next().value;
  return entry.kind === "file" ? entry : null;
}

function updateArchiveActions() {
  const available = !state.work && !state.opening && state.view === "work" && Boolean(state.listing);
  if (!available) entryMenu.close();
  for (const id of ["extract", "test", "convert", "reload", "encoding", "scan-embedded", "embedded-select", "save-embedded", "search"]) {
    $(id).disabled = !available;
  }
  $("outer-archive").disabled = !available;
  $("extract-more").disabled = !available;
  $("selection-tools").disabled = !available;
  $("clear-selection").disabled = !available;
  $("clear-selection").hidden = !state.selected.size || !state.listing;
  for (const sort of document.querySelectorAll("[data-sort]")) sort.disabled = !available;
  let testLabel = t("校验");
  for (const entry of state.selected.values()) {
    if (entry.kind === "file") {
      testLabel = t("校验所选");
      break;
    }
  }
  $("test").lastChild.textContent = testLabel;
  $("parent-folder").disabled = !available || (!state.folder && !$("search").value.trim());
  $("preview").disabled = !available || !canPreview(selectedFile());
  $("revise").hidden = state.view !== "work" || !state.listing?.editable_zip;
  $("revise").disabled = !available;
  $("properties").disabled = !available;
}

function modalOpen() {
  return Boolean(document.querySelector("dialog[open]"));
}

async function perform(request, password = null, credentials = []) {
  if (state.work) throw { message: t("当前已有任务正在进行。") };
  state.work = true;
  $("open").disabled = $("new").disabled = $("new-more").disabled = $("batch").disabled = true;
  updateArchiveActions();
  $("activity-title").textContent = request.mode === "test" && request.selection ? t("校验所选文件") : modeNames[request.mode];
  $("activity-detail").textContent = t("正在准备");
  $("cancel").disabled = false;
  $("cancel").hidden = false;
  $("status-label").hidden = true;
  $("activity").hidden = false;
  if (quickCreateWindow) {
    $("quick-create-archive-name").textContent = visibleText(request.name);
    $("activity-title").hidden = false;
    $("activity-title").textContent = t("正在扫描压缩来源…");
    $("activity-detail").textContent = "";
    $("quick-create-current").textContent = "";
    $("quick-create-percent").textContent = "";
    $("quick-create-progress").removeAttribute("value");
    $("cancel").focus();
  }
  try {
    if (quickCreateWindow) {
      await native("set_create_window_compact", { compact: true }).catch(() => {});
      syncQuickCreateProgress();
    }
    const expectedInput = request.mode !== "list" && request.source === state.path
      ? state.listing?.input_identity ?? null : null;
    return await native("perform", { request, password, credentials, expectedInput });
  } finally {
    state.work = false;
    $("open").disabled = $("new").disabled = $("new-more").disabled = $("batch").disabled = false;
    updateArchiveActions();
    $("activity").hidden = true;
    $("cancel").hidden = true;
    $("status-label").hidden = false;
    if (quickCreateWindow) {
      $("quick-create-percent").textContent = "";
      syncQuickCreateProgress();
    }
    if (!state.opening && !quickCreateWindow) queueMicrotask(drainPending);
  }
}

function rootArchivePath() {
  return state.nested[0]?.parent.path ?? state.path;
}

function archiveDirectory() {
  const path = rootArchivePath();
  return path ? dirname(path) : null;
}

function archivePathLabel() {
  return [rootArchivePath(), ...state.nested.map(frame => frame.member)].join(" › ");
}

function archiveSnapshot() {
  return {
    path: state.path, archiveEncoding: state.archiveEncoding, listing: state.listing,
    embeddedChoices: state.embeddedChoices, folder: state.folder, page: state.page,
    selected: state.selected, folderViews: state.folderViews, searchOrigin: state.searchOrigin,
    sort: state.sort, descending: state.descending,
    query: $("search").value, scroll: $("file-list").scrollTop,
  };
}

function renderArchiveDocument(scroll) {
  const { path, listing } = state;
  const ancestor = state.nested.at(-1);
  $("outer-archive").hidden = !ancestor;
  $("outer-archive").title = ancestor ? t("返回 ") + visibleText(basename(ancestor.parent.path)) : "";
  $("encoding").value = state.archiveEncoding;
  indexFolders();
  if (!state.folders.has(state.folder)) state.folder = "";
  $("archive-name").textContent = visibleText(basename(path));
  $("archive-name").title = visibleText(archivePathLabel());
  const zip = listing.embedded_zip;
  const format = zip ? (zip.zip64 ? t("内嵌 ZIP64") : t("内嵌 ZIP")) : listing.format;
  $("archive-meta").textContent = t("{0}  ·  {1} 项  ·  {2}", format, listing.entries.length.toLocaleString(unizipLocale), size(listing.archive_bytes));
  renderEmbeddedChoices();
  $("engine-label").textContent = listing.engine;
  $("welcome").hidden = true;
  recents();
  renderArchive();
  $("file-list").scrollTop = scroll;
}

async function returnToOuter() {
  if (state.work || state.opening || state.picking || modalOpen()) return;
  const frame = state.nested.at(-1);
  if (!frame) return;
  state.opening = true;
  updateArchiveActions();
  try {
    await native("close_nested", { path: frame.path, restore: true });
    state.nested.pop();
    const { query, scroll, ...parent } = frame.parent;
    Object.assign(state, parent);
    $("search").value = query;
    renderArchiveDocument(scroll);
    status(t("已返回 · ") + visibleText(basename(state.path)));
  } catch (error) {
    status(message(error), true);
  } finally {
    state.opening = false;
    updateArchiveActions();
    drainPending();
  }
}

async function openArchive(path, encoding = "auto", password = null, credentials = [], embedded = null, nested = null) {
  if (state.work || state.opening || modalOpen()) {
    if (nested) {
      try {
        await native("close_nested", { path: nested.path, restore: true });
        status(t("请关闭当前对话框后再打开内层归档。"));
      } catch (problem) { status(message(problem), true); }
    } else {
      state.pending = { path, encoding, embedded };
    }
    return;
  }
  state.opening = true;
  const oldEncoding = state.archiveEncoding || "auto";
  show("work");
  const previous = { folder: state.folder, page: state.page, query: $("search").value, scroll: $("file-list").scrollTop };
  try {
    const result = await perform({ mode: "list", source: path, encoding, embedded }, password, credentials);
    const firstVolume = result.listing.first_volume;
    path = firstVolume || path;
    const sameArchive = path === state.path && result.listing.embedded_target?.footer === state.listing?.embedded_target?.footer;
    if (nested) {
      state.nested.push(nested);
    } else if (state.nested.length && path !== state.path) {
      await native("close_nested", { path: state.nested[0].path, restore: false });
      state.nested = [];
    }
    if (path !== state.path || !embedded) state.embeddedChoices = null;
    state.path = path;
    state.archiveEncoding = encoding;
    const selection = new Map();
    if (sameArchive && oldEncoding === encoding && state.selected.size && result.listing.input_identity &&
        JSON.stringify(result.listing.input_identity) === JSON.stringify(state.listing.input_identity)) {
      for (const entry of result.listing.entries) {
        const old = state.selected.get(entry.id);
        if (old?.path === entry.path && old.kind === entry.kind && entry.kind !== "blocked") selection.set(entry.id, entry);
      }
    }
    state.listing = result.listing;
    state.selected = selection;
    if (!sameArchive) {
      state.folderViews = new Map();
      state.searchOrigin = null;
    }
    state.folder = sameArchive ? previous.folder : "";
    state.page = sameArchive ? previous.page : 0;
    $("search").value = sameArchive ? previous.query : "";
    if (!state.nested.length) {
      state.recent = [path, ...state.recent.filter((item) => item !== path)].slice(0, 8);
      saveRecent();
    }
    renderArchiveDocument(sameArchive ? previous.scroll : 0);
    status(nested ? t("已打开内层归档") : firstVolume
      ? t("已从首卷打开 · ") + visibleText(basename(path)) : t("已读取压缩包"));
  } catch (error) {
    $("encoding").value = oldEncoding;
    const cancelled = error?.code === "cancelled";
    status(cancelled ? message(error) : t("打开「{0}」失败 · {1}", visibleText(basename(nested?.member ?? path)), message(error)), !cancelled);
    if (error?.code === "password") {
      showOperation("unlock", { path, encoding, embedded, nested });
      if (password || credentials.length) dialogError(message(error));
      else status(t("等待输入归档密码"));
    } else if (nested) {
      try { await native("close_nested", { path: nested.path, restore: true }); }
      catch (problem) { status(message(problem), true); }
    }
    return error?.code;
  } finally {
    $("embedded-select").value = state.listing?.embedded_target?.footer ?? "";
    state.opening = false;
    updateArchiveActions();
    drainPending();
  }
}

function drainPending() {
  if (state.work || state.opening || state.picking) return;
  if (quickCreateWindow) {
    if (!state.pendingCreate.length) return;
    const sources = state.pendingCreate.splice(0);
    if ($("operation").open) includeSources(sources);
    else {
      void native("set_create_window_compact", { compact: false }).catch(() => {});
      showOperation("create", sources);
    }
    return;
  }
  if (state.pendingBatch.length && $("batch-dialog").open && !batch.isRunning()) {
    batch.add(state.pendingBatch.splice(0));
    return;
  }
  if (modalOpen()) return;
  if (state.pendingExtraction.length) {
    quickExtract.open(state.pendingExtraction.shift());
    return;
  }
  if (state.pendingBatch.length) {
    batch.open(state.pendingBatch.splice(0), "extract");
    return;
  }
  if (!state.pending) return;
  const { path, encoding, embedded = null } = state.pending;
  state.pending = null;
  if (path !== state.path || encoding !== state.archiveEncoding ||
      embedded?.footer !== state.listing?.embedded_target?.footer) {
    openArchive(path, encoding, null, [], embedded);
  }
}

function renderEmbeddedChoices() {
  const active = state.listing?.embedded_target;
  const choices = state.embeddedChoices;
  $("embedded-actions").hidden = !active;
  $("scan-embedded").hidden = choices !== null;
  $("embedded-choice").hidden = !choices || choices.length < 2;
  const canSave = state.listing?.embedded_zip?.standalone;
  $("save-embedded").hidden = !canSave;
  $("embedded-save-note").hidden = !active || canSave;
  const select = $("embedded-select");
  select.replaceChildren(...(choices ?? []).map(({ zip, entries, target }, index) => {
    const format = zip.zip64 ? "ZIP64" : "ZIP";
    const option = element("option", "", t("{0}. {1} · {2} 项 · {3} · 偏移 {4}", index + 1, format, entries.toLocaleString(unizipLocale), size(zip.end - zip.offset), zip.offset.toLocaleString(unizipLocale)));
    option.value = target.footer;
    return option;
  }));
  select.value = active?.footer ?? "";
}

async function saveEmbedded() {
  const { path: source, listing } = state;
  const embedded = listing?.embedded_target;
  if (!embedded || !listing.embedded_zip?.standalone || state.work || state.opening) return;
  const index = state.embeddedChoices?.findIndex(item => item.target.footer === embedded.footer) ?? -1;
  const suggestion = extractionName(source) + t("-内嵌") + (index > 0 ? `-${index + 1}` : "") + ".zip";
  try {
    const [path] = await pick("save_zip", archiveDirectory(), suggestion);
    if (!path) return;
    let name = basename(path);
    if (!name.toLowerCase().endsWith(".zip")) name += ".zip";
    const result = await perform({ mode: "save_embedded", source, embedded, parent: dirname(path), name });
    status(t("已原样保存 ZIP · ") + size(result.bytes), false, true, result.path);
  } catch (error) {
    status(message(error), error?.code !== "cancelled");
  }
}

async function scanEmbedded() {
  const listing = state.listing;
  if (!listing?.embedded_target || state.work || state.opening) return;
  try {
    const result = await perform({ mode: "scan_embedded", source: state.path, embedded: listing.embedded_target });
    if (state.listing !== listing || state.opening) return;
    state.embeddedChoices = result.candidates;
    renderEmbeddedChoices();
    status(result.more ? t("显示最近的 {0} 个内嵌压缩包", result.candidates.length)
      : t("找到 {0} 个内嵌压缩包", result.candidates.length));
  } catch (error) {
    status(message(error), error?.code !== "cancelled");
  }
}

function indexFolders() {
  state.folders = new Map([["", new Map()]]);
  state.blocked = 0;
  for (const entry of state.listing.entries) {
    if (entry.kind === "blocked") {
      state.blocked++;
      state.folders.get("").set(`blocked:${entry.id}`, entry);
      continue;
    }
    const parts = entry.path.split("/");
    let parent = "";
    for (let i = 0; i < parts.length; i++) {
      const part = parts[i];
      const path = parent ? parent + "/" + part : part;
      const leaf = i === parts.length - 1;
      const folder = !leaf || entry.kind === "directory";
      const children = state.folders.get(parent);
      if (folder) {
        const key = "dir:" + part;
        if (leaf || !children.has(key)) children.set(key, leaf ? entry : { path, kind: "directory", size: null, modified: null });
        if (!state.folders.has(path)) state.folders.set(path, new Map());
      } else {
        children.set(`file:${entry.id}`, entry);
      }
      parent = path;
    }
  }
}

function goTo(folder, locate = null) {
  const scroll = $("file-list");
  const hadListFocus = scroll.contains(document.activeElement);
  if (folder !== state.folder) {
    state.folderViews.set(state.folder, {
      page: state.page, query: $("search").value, scroll: scroll.scrollTop, searchOrigin: state.searchOrigin,
    });
  }
  const previous = folder === state.folder || locate ? null : state.folderViews.get(folder);
  state.folder = folder;
  $("search").value = previous?.query ?? "";
  state.page = previous?.page ?? 0;
  state.searchOrigin = previous?.searchOrigin ?? null;
  renderArchive(locate);
  if (!locate) {
    scroll.scrollTop = previous?.scroll ?? 0;
    if (hadListFocus) scroll.focus({ preventScroll: true });
  }
}

function goUp() {
  if ($("search").value.trim()) {
    $("search").value = "";
    updateSearch();
  }
  else if (state.folder) goTo(state.folder.slice(0, Math.max(0, state.folder.lastIndexOf("/"))));
}

function breadcrumbs() {
  const node = $("crumbs");
  if (!state.listing) {
    node.replaceChildren(element("span", "", t("根目录")));
    return;
  }
  const search = $("search").value.trim();
  function crumb(name, path) {
    if (search || path !== state.folder) return button(name, "quiet", () => goTo(path));
    const current = element("span", "", name);
    current.setAttribute("aria-current", "location");
    return current;
  }
  node.replaceChildren(crumb(t("根目录"), ""));
  if (search) { node.append(icon("right"), element("span", "", t("搜索结果"))); return; }
  let path = "";
  for (const name of state.folder ? state.folder.split("/") : []) {
    path = path ? path + "/" + name : name;
    const destination = path;
    const part = crumb(visibleText(name), destination);
    part.title = visibleText(name);
    node.append(icon("right"), part);
  }
  node.scrollLeft = node.scrollWidth;
}

function compare(a, b) {
  if (a.kind === "directory" && b.kind !== "directory") return -1;
  if (b.kind === "directory" && a.kind !== "directory") return 1;
  let order = 0;
  if (state.sort !== "name") order = (a[state.sort] ?? -1) - (b[state.sort] ?? -1);
  if (!order) order = collator.compare(a.path, b.path);
  return state.descending ? -order : order;
}

function selectableTargets(row) {
  if (row.kind === "blocked") return [];
  if (row.kind !== "directory") return [row];
  const targets = [];
  if (row.id !== undefined) targets.push(row);
  const queue = [row.path];
  while (queue.length) {
    const items = state.folders.get(queue.pop());
    for (const item of items?.values() || []) {
      if (item.kind === "blocked") continue;
      if (item.id !== undefined) targets.push(item);
      if (item.kind === "directory") queue.push(item.path);
    }
  }
  return targets;
}

function setSelected(targets, yes) {
  for (const item of targets) {
    if (yes) state.selected.set(item.id, item);
    else state.selected.delete(item.id);
  }
}

function canOpenNested(entry) {
  return entry?.kind === "file" && (entry.size === null || entry.size <= 256 * 1024 * 1024);
}

async function openNested(entry, password = null, credentials = []) {
  if (!canOpenNested(entry) || state.work || state.opening || state.picking || modalOpen()) return;
  const parent = archiveSnapshot();
  state.opening = true;
  let result;
  try {
    result = await perform({
      mode: "open_nested", source: parent.path, entry, encoding: parent.archiveEncoding,
      embedded: parent.listing.embedded_target ?? null,
    }, password, credentials);
  } catch (error) {
    status(message(error), error?.code !== "cancelled");
    if (error?.code === "password" || error?.code === "vault") {
      showOperation("open_nested", entry);
      dialogError(message(error));
    }
  } finally {
    state.opening = false;
    updateArchiveActions();
  }
  if (result) {
    await openArchive(result.path, "auto", null, [], null, { path: result.path, parent, member: entry.path });
  } else {
    drainPending();
  }
}

function requestOpenEntry(entry) {
  if (entry.kind !== "file" || state.work || state.opening || state.picking || modalOpen()) return;
  if (suspiciousFileSuffix.test(fileSuffix(entry.path)) &&
      !window.confirm(t("打开「{0}」可能会运行程序或脚本。仅在信任这个文件时继续。", visibleText(basename(entry.path))))) return;
  void openEntry(entry);
}

async function openEntry(entry, password = null, credentials = []) {
  if (!state.listing || state.work || state.opening || state.picking || modalOpen()) return;
  const listing = state.listing;
  try {
    await perform({
      mode: "open_entry", source: state.path, encoding: state.archiveEncoding, entry,
      embedded: listing.embedded_target ?? null,
    }, password, credentials);
    if (state.listing === listing) status(t("已交给系统打开 · {0}", visibleText(basename(entry.path))));
  } catch (error) {
    if (state.listing !== listing || state.opening || modalOpen()) return;
    status(message(error), error?.code !== "cancelled");
    if (error?.code === "password" || error?.code === "vault") {
      showOperation("open_entry", entry);
      dialogError(message(error));
    }
  }
}

function cancelNestedUnlock() {
  const nested = state.operation?.mode === "unlock" && state.operation.source.nested;
  if (!nested) return;
  state.opening = true;
  void native("close_nested", { path: nested.path, restore: true })
    .catch(problem => status(message(problem), true))
    .finally(() => {
      state.opening = false;
      updateArchiveActions();
      drainPending();
    });
}

function openEntryActions(row, targets, anchor, point) {
  if (state.work || state.view !== "work" || modalOpen()) return;
  const useSelection = targets.every(item => state.selected.has(item.id));
  const scope = useSelection ? state.selected.values() : targets;
  const actions = [];
  if ($("search").value.trim()) {
    actions.push({ label: t("定位到所在目录"), glyph: "folder-open", run: () =>
      goTo(row.path.slice(0, Math.max(0, row.path.lastIndexOf("/"))), row) });
  }
  if (row.kind === "directory") {
    actions.push({ label: t("打开文件夹"), glyph: "folder-open", run: () => goTo(row.path) });
  } else {
    actions.push({ label: t("用默认应用打开"), glyph: "folder-open", run: () => requestOpenEntry(row) });
    if (canPreview(row)) actions.push({ label: t("预览此文件"), glyph: "eye", run: () => previewEntry(row) });
    actions.push({ label: t("另存此文件…"), glyph: "download", run: () => showOperation("save_entry", row) });
    if (canOpenNested(row)) actions.push({ label: t("作为压缩包打开"), glyph: "archive", run: () => openNested(row) });
  }
  const extractLabel = useSelection ? t("解压所选…") : row.kind === "directory" ? t("解压此文件夹…") : t("解压此文件…");
  actions.push({ label: extractLabel, glyph: "download", run: () => showOperation("extract", null, "add", scope) });
  if (state.listing?.editable_zip) {
    actions.push({ label: t("重命名…"), glyph: "edit", run: () => showOperation("revise", row, "rename", scope) });
    actions.push({ label: t("移动到目录…"), glyph: "folder", run: () => showOperation("revise", row, "move", scope) });
    if (row.kind === "file") {
      actions.push({ label: t("替换文件内容…"), glyph: "edit", run: () => showOperation("revise", row, "replace", scope) });
    }
  }
  entryMenu.open(anchor, actions, point);
}

// Hand the gesture to the OS while the pointer is still down.
let explorerDragging = false;
let dragStagingParent = null;
if (navigator.platform.startsWith("Win") && !quickCreateWindow) {
  const key = "unizip-drag-staging-parent";
  const choose = $("drag-staging-choose");
  const reset = $("drag-staging-reset");
  const error = $("drag-staging-error");
  function renderLocation() {
    const path = $("drag-staging-path");
    path.textContent = dragStagingParent ? visibleText(dragStagingParent) : t("系统临时文件夹");
    path.title = path.textContent;
    reset.hidden = !dragStagingParent;
  }
  function saveLocation(path) {
    try {
      if (path) localStorage.setItem(key, path);
      else localStorage.removeItem(key);
      dragStagingParent = path;
      error.hidden = true;
      renderLocation();
    } catch {
      error.textContent = t("无法保存暂存设置，请检查应用的本地存储。");
      error.hidden = false;
    }
  }
  try { dragStagingParent = localStorage.getItem(key) || null; } catch { /* use system temp */ }
  renderLocation();
  $("drag-staging-settings").hidden = false;
  choose.addEventListener("click", async () => {
    error.hidden = true;
    choose.disabled = reset.disabled = true;
    try {
      const [path] = await pick("drag_staging", dragStagingParent);
      if (path) saveLocation(path);
    } catch (problem) {
      error.textContent = message(problem);
      error.hidden = false;
    } finally { choose.disabled = reset.disabled = false; }
  });
  reset.addEventListener("click", () => saveLocation(null));
}
function enableArchiveDrag(node, row, targets) {
  let start = null;
  let dragged = false;
  node.addEventListener("pointerdown", event => {
    dragged = false;
    if (event.button !== 0 || event.shiftKey || event.ctrlKey || event.metaKey || state.work || state.opening || !state.listing?.input_identity) return;
    start = { x: event.clientX, y: event.clientY };
    node.setPointerCapture(event.pointerId);
  });
  node.addEventListener("lostpointercapture", () => { start = null; });
  node.addEventListener("pointermove", event => {
    if (!start || !(event.buttons & 1) || Math.hypot(event.clientX - start.x, event.clientY - start.y) < 4) return;
    start = null;
    dragged = true;
    const multiple = targets.every(entry => state.selected.has(entry.id));
    const selection = multiple ? [...state.selected.values()] : targets;
    const candidates = new Set([row.path, ...selection.map(entry => entry.path)]);
    if (multiple) {
      for (const { fullySelected, folderPath } of selectionRows) {
        if (fullySelected && folderPath) candidates.add(folderPath);
      }
    }
    const roots = [...candidates].filter(path => {
      for (let i = path.indexOf("/"); i >= 0; i = path.indexOf("/", i + 1)) {
        if (candidates.has(path.slice(0, i))) return false;
      }
      return true;
    });
    explorerDragging = navigator.platform.startsWith("Win");
    const listing = state.listing;
    const items = { source: state.path, encoding: state.archiveEncoding, embedded: listing.embedded_target,
      identity: listing.input_identity, selection, roots };
    native("begin_archive_drag", explorerDragging ? { items, stagingParent: dragStagingParent } : { items })
      .catch(error => {
        if (error.code === "cancelled") return;
        if (explorerDragging && error.code === "disk_space" && state.listing === listing &&
            !state.opening && !state.work && !state.picking && !modalOpen()) {
          showOperation("extract", null, "popover", selection);
          dialogError(message(error));
        } else status(message(error), true);
      })
      .finally(() => { explorerDragging = false; });
  });
  node.addEventListener("click", event => {
    if (dragged) { event.preventDefault(); event.stopImmediatePropagation(); }
  }, true);
  node.addEventListener("dragstart", event => event.preventDefault());
}

function renderRow(row, fullPath, index) {
  const tr = element("tr");
  const targets = selectableTargets(row);
  if (targets.length) {
    selectionRows.push({ index, targets, tr, folderPath: row.kind === "directory" ? row.path : null });
    tr.tabIndex = 0;
    tr.addEventListener("click", event => {
      if (!event.target.closest(".row-more")) selectRow(index, event);
    });
    tr.addEventListener("keydown", event => {
      if (event.target !== tr || state.work || state.opening || event.isComposing ||
          event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === " " || event.key === "Insert") {
        event.preventDefault();
        selectRow(index, { ctrlKey: true });
        if (event.key === "Insert") moveRowFocus(index, "ArrowDown", false, true);
      } else if (["ArrowUp", "ArrowDown", "Home", "End"].includes(event.key)) {
        event.preventDefault();
        moveRowFocus(index, event.key, event.shiftKey);
      } else if (event.key === "Enter") {
        event.preventDefault();
        openRow();
      } else if (event.key === "F2" && state.listing?.editable_zip) {
        event.preventDefault();
        showOperation("revise", row, "rename", targets);
      }
    });
  }
  const name = visibleText(fullPath || row.kind === "blocked" ? row.path : basename(row.path));
  const nameNode = element("div", `row-name ${row.kind === "directory" ? "folder" : row.kind}`);
  const nestedArchive = canOpenNested(row) && archiveExtensions.test(row.path);
  const glyph = row.kind === "directory" ? "folder" : row.kind === "blocked" ? "alert" :
    row.encrypted ? "lock" : nestedArchive ? "archive" : "file";
  function openRow() {
    if (state.work || state.opening) return;
    if (row.kind === "directory") goTo(row.path);
    else if (nestedArchive) openNested(row);
    else if (row.kind === "file") requestOpenEntry(row);
  }
  tr.addEventListener("dblclick", event => {
    if (!event.target.closest("button") && !event.shiftKey && !event.metaKey && !event.ctrlKey) openRow();
  });
  nameNode.title = row.blocked ? `${name} · ${row.blocked}` : name;
  if (tauri && /^(Mac|Win)/.test(navigator.platform) && targets.length) {
    nameNode.dataset.archiveDrag = "";
    enableArchiveDrag(nameNode, row, targets);
    nameNode.title += t(" · 可拖到文件夹或桌面");
  }
  const suffix = row.kind === "directory" ? "" : fileSuffix(row.path);
  const filename = suffix ? name.slice(0, -(suffix.length + 1)) : name;
  nameNode.append(icon(glyph));
  if (filename || !suffix) nameNode.append(element("span", "row-filename", filename || t("无效名称")));
  if (suffix) {
    const risky = suspiciousFileSuffix.test(suffix);
    const extension = element("span", risky ? "row-suffix risky" : "row-suffix", "." + suffix);
    if (risky) extension.title = t("可执行文件、脚本、安装包或快捷方式");
    nameNode.append(extension);
  }
  const nameCell = element("td");
  if (targets.length) {
    const slot = element("div", "row-name-slot");
    const more = button("", "quiet row-more", () => openEntryActions(row, targets, more));
    more.setAttribute("aria-label", t("更多操作 · ") + visibleText(basename(row.path)));
    more.setAttribute("aria-haspopup", "menu");
    more.setAttribute("aria-controls", "entry-menu");
    more.setAttribute("aria-expanded", "false");
    more.append(icon("more"));
    slot.append(nameNode, more);
    nameCell.append(slot);
    tr.addEventListener("contextmenu", event => {
      event.preventDefault();
      const point = event.clientX || event.clientY ? { x: event.clientX, y: event.clientY } : null;
      openEntryActions(row, targets, more, point);
    });
    tr.addEventListener("keydown", event => {
      if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
        event.preventDefault();
        openEntryActions(row, targets, more);
      }
    });
  } else {
    nameCell.append(nameNode);
  }
  const when = row.modified == null ? null : new Date(row.modified * 1000);
  tr.append(nameCell, element("td", "archive-size", row.kind === "directory" ? "—" : size(row.size)),
    element("td", "archive-modified", when && Number.isFinite(+when) ? dateFormat.format(when) : "—"));
  return tr;
}

let selectionRows = [];
let selectionAnchor = null;

function selectRow(index, event) {
  if (state.work || state.opening) return;
  const additive = event.metaKey || event.ctrlKey;
  const targets = selectableTargets(state.visible[index]);
  const wasSelected = targets.every(entry => state.selected.has(entry.id));
  if (!additive) state.selected.clear();
  if (event.shiftKey && selectionAnchor !== null) {
    const first = Math.min(selectionAnchor, index);
    const last = Math.max(selectionAnchor, index);
    for (const row of state.visible.slice(first, last + 1)) setSelected(selectableTargets(row), true);
  } else {
    setSelected(targets, !additive || !wasSelected);
    selectionAnchor = index;
  }
  refreshSelection();
}

function moveRowFocus(index, key, extend, focusOnly = false) {
  const step = key === "ArrowUp" || key === "End" ? -1 : 1;
  let next = key === "Home" ? 0 : key === "End" ? state.visible.length - 1 : index + step;
  while (next >= 0 && next < state.visible.length && !selectableTargets(state.visible[next]).length) next += step;
  if (next < 0 || next >= state.visible.length) return;
  const anchor = selectionAnchor ?? index;
  const page = Math.floor(next / pageSize);
  if (page !== state.page) {
    state.page = page;
    renderArchive();
  }
  selectionAnchor = anchor;
  if (!focusOnly) selectRow(next, { shiftKey: extend });
  const tr = $("rows").children[next % pageSize];
  tr.focus({ preventScroll: true });
  tr.scrollIntoView({ block: "nearest" });
}

function refreshSelection() {
  for (const row of selectionRows) {
    const count = row.targets.reduce((sum, entry) => sum + Number(state.selected.has(entry.id)), 0);
    row.fullySelected = count === row.targets.length;
    row.tr.classList.toggle("selected", count > 0);
    row.tr.classList.toggle("partial-selection", count > 0 && !row.fullySelected);
    row.tr.setAttribute("aria-selected", String(count > 0));
  }
  $("table-count").textContent = t("{0} 项{1}", state.visible.length.toLocaleString(unizipLocale), state.selected.size ? t(" · 已选 {0} 项", state.selected.size.toLocaleString(unizipLocale)) : "");
  $("extract").lastChild.textContent = state.selected.size ? t("解压所选") : t("解压");
  updateArchiveActions();
}

function renderArchive(locate = null) {
  entryMenu.close();
  const query = $("search").value.trim().normalize("NFC").toLowerCase();
  const rows = query ? state.listing.entries.filter((row) => row.path.normalize("NFC").toLowerCase().includes(query))
    : Array.from(state.folders.get(state.folder)?.values() || []);
  rows.sort(compare);
  state.visible = rows;
  const pages = Math.max(1, Math.ceil(rows.length / pageSize));
  const found = locate ? rows.indexOf(locate) : -1;
  if (found >= 0) state.page = Math.floor(found / pageSize);
  state.page = Math.min(state.page, pages - 1);
  const slice = rows.slice(state.page * pageSize, (state.page + 1) * pageSize);
  cancelMarquee();
  selectionRows = [];
  selectionAnchor = null;
  $("rows").replaceChildren(...slice.map((item, i) => renderRow(item, Boolean(query), state.page * pageSize + i)));
  $("prev").disabled = state.page === 0;
  $("next").disabled = state.page >= pages - 1;
  $("page-number").textContent = `${state.page + 1} / ${pages}`;
  $("paging").hidden = pages < 2;
  $("table-empty").hidden = rows.length > 0;
  $("table-empty").textContent = query ? t("没有匹配的条目") : t("此文件夹为空");
  $("blocked-banner").hidden = state.blocked === 0;
  $("blocked-banner").textContent = t("{0} 个条目将被跳过。将鼠标停在标记的文件名上查看原因。如果提示解码有误，可尝试切换编码。", state.blocked);
  breadcrumbs();
  refreshSelection();
  if (found >= 0) {
    const row = $("rows").children[found % pageSize];
    row.focus({ preventScroll: true });
    row.scrollIntoView({ block: "center" });
  }
}

for (const sort of document.querySelectorAll("[data-sort]")) {
  sort.addEventListener("click", () => {
    state.descending = sort.dataset.sort === state.sort ? !state.descending : false;
    state.sort = sort.dataset.sort;
    state.page = 0;
    for (const item of document.querySelectorAll("[data-sort]")) {
      item.classList.toggle("active", item === sort);
      item.classList.toggle("desc", item === sort && state.descending);
      item.parentElement.removeAttribute("aria-sort");
    }
    sort.parentElement.setAttribute("aria-sort", state.descending ? "descending" : "ascending");
    renderArchive();
  });
}

let recentDestinations = (() => {
  try {
    const saved = JSON.parse(localStorage.getItem("unizip-destinations") || "[]");
    return Array.isArray(saved) ? [...new Set(saved.filter(path =>
      typeof path === "string" && path.length > 0 && path.length <= 4096))].slice(0, 6) : [];
  } catch { return []; }
})();

function saveDestinationHistory() {
  try { localStorage.setItem("unizip-destinations", JSON.stringify(recentDestinations)); }
  catch { /* storage is optional */ }
  $("clear-destinations").disabled = recentDestinations.length === 0;
}

function rememberDestination(path) {
  if (!path || path.length > 4096) return;
  recentDestinations = [path, ...recentDestinations.filter(item => item !== path)].slice(0, 6);
  saveDestinationHistory();
}

function recentDestinationOptions(id, current) {
  const control = $(id);
  const choices = recentDestinations.filter(path => path !== current);
  control.hidden = !choices.length;
  if (control.options.length === choices.length + 1 &&
    choices.every((path, index) => control.options[index + 1].value === path)) return;
  control.replaceChildren(new Option(t("最近保存位置…"), ""), ...choices.map(path => new Option(visibleText(path), path)));
}

$("clear-destinations").disabled = !recentDestinations.length;
$("clear-destinations").addEventListener("click", () => {
  recentDestinations = [];
  saveDestinationHistory();
  status(t("已清空最近保存位置"));
});

const extractDefault = $("default-extract-layout");
extractDefault.replaceChildren(...Array.from($("extract-layout").options, option => option.cloneNode(true)));
try {
  const saved = localStorage.getItem("unizip-extract-layout");
  if (Array.from(extractDefault.options).some(option => option.value === saved)) extractDefault.value = saved;
} catch { /* storage is optional */ }
extractDefault.addEventListener("change", () => {
  try { localStorage.setItem("unizip-extract-layout", extractDefault.value); }
  catch { /* storage is optional */ }
  batch.updateExtractionDefault();
});

function defaultExtractionLayout() {
  return extractDefault.value;
}

const placementDefault = $("default-extract-placement");
placementDefault.replaceChildren(...Array.from($("extract-placement").options)
  .filter(option => option.value !== "merge").map(option => option.cloneNode(true)));
try {
  if (localStorage.getItem("unizip-extract-placement") === "smart") placementDefault.value = "smart";
} catch { /* storage is optional */ }
placementDefault.addEventListener("change", () => {
  try { localStorage.setItem("unizip-extract-placement", placementDefault.value); }
  catch { /* storage is optional */ }
  batch.updateExtractionDefault();
});

function defaultExtractionPlacement() {
  return placementDefault.value;
}

function syncExtractionPlacement(prefix) {
  const placement = $(prefix + "-placement").value;
  const merge = placement === "merge";
  const hint = $(prefix + "-placement-hint");
  hint.textContent = {
    smart: t("按目录结构整理后，只有一个顶层条目时按原名输出，其余新建文件夹。"),
    merge: t("内容直接写入所选目录。同名文件夹会合并。"),
  }[placement] ?? "";
  hint.hidden = !hint.textContent;
  $(prefix + "-merge-option").hidden = !merge;
  const policy = $(prefix + "-merge-conflict").value;
  const note = $(prefix + "-merge-note");
  note.textContent = policy === "keep_both"
    ? t("同名普通文件按「文件名 (2).扩展名」编号。链接和类型冲突会使本次合并停止。")
    : t("覆盖会替换已有普通文件。链接和类型冲突会使本次合并停止。");
  note.hidden = !merge || !["overwrite", "keep_both"].includes(policy);
  if (prefix === "extract") {
    $("output-name-option").hidden = merge;
    $("extract-conflict-option").hidden = merge || $("extract-options-grid").hidden;
    $("output-name-label").textContent = placement === "smart" ? t("需要新建时的文件夹名") : t("输出名称");
    renderExtractionSummary();
  }
}

function downloadMarkNote(result) {
  return result.source_mark_unavailable ? t(" · 目标卷无法保存下载来源标记") : "";
}

function describeMerge(result) {
  const label = result.error ? t("合并中断") : t("合并完成");
  const skipped = result.skipped ? t(" · 跳过 ") + result.skipped.toLocaleString(unizipLocale) + t(" 项") : "";
  const overwritten = result.overwritten ? t(" · 覆盖 ") + result.overwritten.toLocaleString(unizipLocale) + t(" 个") : "";
  const renamed = result.renamed ? t(" · 自动改名 ") + result.renamed.toLocaleString(unizipLocale) + t(" 个") : "";
  const error = result.error ? " · " + message(result.error) : "";
  return label + t(" · 写入 ") + result.files.toLocaleString(unizipLocale) + t(" 个文件") + overwritten + renamed + skipped + error + downloadMarkNote(result);
}

function syncExtractionLayout(prefix) {
  const hint = $(prefix + "-layout-hint");
  const layout = $(prefix + "-layout").value;
  hint.textContent = {
    strip_outer: t("输出只有一个外层文件夹时，展开这一层。"),
    flat: t("文件放到同一级，空文件夹会省略。文件重名时，该归档不会生成输出。"),
  }[layout] ?? "";
  hint.hidden = !hint.textContent;
}

function renderExtractionSummary() {
  const placement = $("extract-placement");
  const conflict = $("extract-merge-conflict");
  const fields = [placement, $("extract-layout")];
  if (placement.value === "merge") fields.push(conflict);
  const labels = fields.map(field => field.selectedOptions[0].textContent);
  if (placement.value !== "merge" && $("extract-conflict").checked) labels.push(t("同名保留两份"));
  $("extract-summary").textContent = labels.join(" · ");
}

function showOperationDialog() {
  const dialog = $("operation");
  const compact = state.operation.compact;
  dialog.toggleAttribute("data-anchored", Boolean(compact));
  if (compact) {
    positionOperationDialog();
    $("extract").setAttribute("aria-expanded", "true");
  }
  dialog.showModal();
}

function positionOperationDialog() {
  if (!state.operation?.compact) return;
  const rect = $("extract").getBoundingClientRect();
  const width = Math.min(386, innerWidth - 24);
  const center = rect.left + rect.width / 2;
  const left = Math.min(Math.max(center - 82, 12), innerWidth - width - 12);
  const top = document.querySelector(".toolbar").getBoundingClientRect().bottom + 8;
  const dialog = $("operation");
  dialog.style.setProperty("--sheet-left", left + "px");
  dialog.style.setProperty("--sheet-top", top + "px");
  dialog.style.setProperty("--sheet-tip", Math.min(Math.max(center - left, 15), width - 15) + "px");
}

window.addEventListener("resize", () => {
  if ($("operation").open) positionOperationDialog();
});

function showOperation(mode, source = null, initialAction = "add", scope = state.selected.values()) {
  if (state.work || state.picking || modalOpen()) return;
  const create = mode === "create";
  const createEmbedded = mode === "create_embedded";
  const folder = create ? source?.[0] : null;
  const extract = mode === "extract";
  const compact = extract && initialAction === "popover";
  const quick = extract && (initialAction === "folder" || initialAction === "smart");
  if (quick && state.opening) return;
  const revise = mode === "revise";
  const convert = mode === "convert";
  const saveEntry = mode === "save_entry";
  if (saveEntry && (!state.listing || source?.kind !== "file")) return;
  entryMenu.close();
  if (convert && !state.listing) return;
  if (revise && !state.listing?.editable_zip) return;
  const selection = [...scope].filter(entry => mode !== "test" || entry.kind === "file");
  const scopeOption = $("operation-scope-option");
  if (extract) $("close-dialog").before(scopeOption);
  else $("destination-options").before(scopeOption);
  const chooseScope = (extract || mode === "test") && selection.length > 0;
  $("operation-scope-option").hidden = !chooseScope;
  $("operation-scope-label").textContent = extract ? t("解压范围") : t("校验范围");
  $("operation-scope").value = chooseScope ? "selected" : "all";
  if (chooseScope) {
    const label = selection.length === 1 ? t("仅此项 · ") + visibleText(selection[0].path)
      : t("所选 ") + selection.length.toLocaleString(unizipLocale) + t(" 项");
    $("operation-scope").options[1].textContent = label;
  }
  state.operation = {
    mode, source, sources: create && source ? [...source] : [], selection: selection.length ? selection : null,
    sourcePage: 0,
    stamp: revise ? state.listing.editable_zip : null,
    folder: state.folder, revisionTarget: revise ? source || selectedFile() : null,
    replacement: null, quick,
    carrier: null, archive: null,
    compact: compact ? { current: archiveDirectory(), custom: null, location: "here" } : null,
    parent: folder ? dirname(folder) :
      extract || revise || convert || saveEntry ? archiveDirectory() : null,
    embedded: state.listing?.embedded_target ?? null,
  };
  $("operation-title").textContent = { extract: t("解压文件"), test: t("校验归档"), create: t("新建压缩包"), create_embedded: t("创建内嵌 ZIP"), unlock: t("解锁归档"), open_nested: t("解锁内层归档条目"), open_entry: t("打开加密文件"), preview: t("解锁文件预览"), save_entry: t("另存文件"), revise: t("另存 ZIP 副本"), convert: t("转换归档") }[mode];
  if (compact) $("operation-title").textContent = t("解压到…");
  $("start").textContent = { extract: t("开始解压"), test: t("开始校验"), create: t("创建压缩包"), create_embedded: t("创建副本"), unlock: t("解锁"), open_nested: t("读取条目"), open_entry: t("打开文件"), preview: t("读取预览"), save_entry: t("保存文件"), revise: t("保存副本"), convert: t("开始转换") }[mode];
  $("start").disabled = false;
  $("create-options").hidden = !create;
  $("embedded-create-options").hidden = !createEmbedded;
  $("source-options").hidden = !create;
  $("revise-options").hidden = !revise;
  $("convert-options").hidden = !convert;
  $("destination-options").hidden = !extract && !create && !createEmbedded && !revise && !convert && !saveEntry;
  $("extract-options-grid").hidden = $("extract-summary").hidden = $("extract-advanced").hidden = !extract || compact;
  $("compact-extract-mode").hidden = !compact;
  $("compact-destination-control").hidden = !compact;
  $("destination").hidden = compact;
  $("close-dialog").hidden = compact;
  $("extract-advanced").open = initialAction === "merge";
  $("extract-placement").value = !extract ? "folder" : compact || initialAction === "merge" ? "merge" :
    quick ? initialAction : defaultExtractionPlacement();
  $("extract-merge-conflict").value = compact ? "skip" : "stop";
  $("extract-layout").value = compact ? "preserve" : defaultExtractionLayout();
  $("extract-conflict").checked = false;
  syncExtractionPlacement("extract");
  syncExtractionLayout("extract");
  $("selection-note").hidden = mode !== "unlock" && (compact || chooseScope || (!extract && !["preview", "open_nested", "open_entry"].includes(mode) && !saveEntry));
  $("selection-note").textContent = mode === "unlock" ? visibleText(source.nested?.member ?? basename(source.path))
    : ["preview", "open_nested", "open_entry"].includes(mode) || saveEntry ? visibleText(source.path)
    : selection.length ? t("解压所选 {0} 项", selection.length) : t("解压全部可写入的条目");
  let base = state.listing?.volume_stem ?? (state.path ? extractionName(state.path) : "");
  const candidate = state.embeddedChoices?.findIndex(choice => choice.target.footer === state.operation.embedded?.footer);
  if (extract && candidate > 0) base += `-${candidate + 1}`;
  $("output-name").value = extract ? base || t("已解压") : revise ? (base || t("归档")) + t("-修改.zip")
    : convert ? (base || t("归档")) + t("-转换") : saveEntry ? basename(source.path)
      : folder ? basename(folder) : "";
  clearOperationError();
  $("password").value = "";
  $("password").disabled = false;
  const encrypted = compact && (selection.length ? selection : state.listing?.entries ?? []).some(entry => entry.encrypted);
  $("password-options").hidden = revise || createEmbedded || (compact && !encrypted);
  $("operation-password-summary").hidden = !extract;
  $("operation-password-details").open = !extract;
  $("password-label").hidden = false;
  $("password-caption").textContent = ["unlock", "open_entry"].includes(mode) ? t("归档密码") : mode === "open_nested" ? t("外层归档密码") : convert ? t("原包密码（可选）") : t("密码（可选）");
  $("encrypt-names").checked = true;
  $("encrypt-names-option").hidden = true;
  $("create-credential").replaceChildren(new Option(t("不选用"), ""));
  $("create-credential-option").hidden = true;
  $("vault-options").open = false;
  $("vault-options").hidden = true;
  $("vault-choices").replaceChildren();
  $("create-format").value = "zip";
  $("compression").value = "5";
  $("compression").disabled = false;
  $("volume-size").value = "";
  $("zip-comment").value = "";
  $("create-zip-comment").open = false;
  $("volume-size").disabled = !create;
  $("convert-format").value = "zip";
  $("convert-compression").value = "5";
  $("convert-protection").value = "";
  $("convert-password").value = "";
  $("convert-encrypt-names").checked = true;
  updateConvertOptions();
  if (create) {
    updateCreateOptions();
    compressionPresets.reset();
  }
  if (revise) {
    const target = state.operation.revisionTarget;
    const choice = $("edit-operation");
    for (const option of choice.options) {
      if (option.value === "rename" || option.value === "move") option.disabled = !target;
      else if (option.value === "remove") option.disabled = !selection.length;
      else if (option.value === "replace") option.disabled = target?.kind !== "file";
    }
    $("rename").value = target ? basename(target.path) : "";
    $("move-directory").value = "";
    $("new-folder-name").value = "";
    $("replacement-path").textContent = t("未选替换文件");
    $("replacement-path").title = "";
    choice.value = initialAction;
    updateEdit();
  }
  renderSources();
  renderDestination();
  if (quickCreateWindow) $("quick-create-advanced").open = false;
  if (createEmbedded) renderEmbeddedInputs();
  if (create || createEmbedded || revise || convert) state.operation.initial = operationDraft();
  if (quick) {
    $("operation-form").requestSubmit();
    return;
  }
  showOperationDialog();
  if (compact) $("start").focus({ preventScroll: true });
  if (["unlock", "open_nested", "open_entry", "preview"].includes(mode)) $("password").focus();
  if (quickCreateWindow) $("output-name").focus();
  if (createEmbedded) $("choose-embedded-carrier").focus();
  if (revise && initialAction === "rename") {
    $("rename").focus();
    const name = $("rename").value;
    const dot = name.lastIndexOf(".");
    $("rename").setSelectionRange(0, state.operation.revisionTarget?.kind === "file" && dot > 0 ? dot : name.length);
  }
  if (revise && initialAction === "move") $("move-directory").focus();
  if (!$("password-options").hidden) loadChoices();
}

function operationDraft() {
  const operation = state.operation;
  const fields = operation.mode === "create"
    ? ["output-name", "create-format", "compression", "volume-size", "zip-comment"]
    : operation.mode === "create_embedded" ? ["output-name"]
    : operation.mode === "convert" ? ["output-name", "convert-format", "convert-compression", "convert-protection"]
    : ["output-name", "edit-operation", "rename", "move-directory", "new-folder-name"];
  const encryptNames = operation.mode === "create" && $("create-format").value === "seven_zip" && $("encrypt-names").checked
    || operation.mode === "convert" && !$("convert-encrypt-names-option").hidden && $("convert-encrypt-names").checked;
  return JSON.stringify([operation.parent, operation.sources, operation.replacement, operation.carrier, operation.archive,
    encryptNames, operation.mode === "create" && compressionPresets.sourceDelivery, ...fields.map(id => $(id).value)]);
}

function canDismissOperation() {
  if (!["create", "create_embedded", "revise", "convert"].includes(state.operation?.mode)) return true;
  const create = state.operation.mode === "create";
  const changed = operationDraft() !== state.operation.initial || $("password").value !== "" || $("convert-password").value !== "" ||
    (create && ($("create-credential").value || compressionPresets.hasDraft()));
  return !changed || window.confirm(create ? t("放弃这次新建压缩包的草稿？") : t("放弃这次尚未保存的设置？"));
}

function updateEdit() {
  const operation = state.operation;
  const edit = $("edit-operation").value;
  const target = operation.revisionTarget;
  const path = target ? visibleText(target.path) : "";
  $("source-options").hidden = edit !== "add";
  $("rename-option").hidden = edit !== "rename";
  $("rename-label").textContent = target?.kind === "directory" ? t("新的目录名") : t("新的文件名");
  $("new-folder-option").hidden = edit !== "create_folder";
  $("move-option").hidden = $("move-hint").hidden = edit !== "move";
  $("replacement-option").hidden = edit !== "replace";
  if (edit === "move") updateMoveSuggestions();
  $("edit-detail").textContent = {
    add: t("添加到 {0}", visibleText(operation.folder || t("归档根目录"))),
    rename: path,
    remove: t("从副本移除所选 {0} 项", operation.selection?.length || 0),
    move: path,
    create_folder: t("新建到 {0}", visibleText(operation.folder || t("归档根目录"))),
    replace: path,
  }[edit];
}

function updateMoveSuggestions() {
  const target = state.operation.revisionTarget;
  const typed = $("move-directory").value.normalize("NFC").toLowerCase();
  const suggestions = [];
  for (const path of state.folders.keys()) {
    if (!path || !path.normalize("NFC").toLowerCase().includes(typed)) continue;
    if (target?.kind === "directory" && (path === target.path || path.startsWith(target.path + "/"))) continue;
    suggestions.push(new Option(visibleText(path), path));
    if (suggestions.length === 60) break;
  }
  $("move-suggestions").replaceChildren(...suggestions);
}

async function chooseReplacement() {
  const operation = state.operation;
  try {
    const [path] = await pick("replacement", operation.parent);
    if (!path || state.operation !== operation || !$("operation").open) return;
    operation.replacement = path;
    $("replacement-path").textContent = visibleText(basename(path));
    $("replacement-path").title = visibleText(path);
    clearOperationError();
  } catch (error) { dialogError(message(error)); }
}

let previewedEntry = null;

function showPreview(result, entry) {
  previewedEntry = entry;
  $("preview-title").textContent = visibleText(basename(result.path));
  $("preview-title").title = visibleText(result.path);
  $("preview-encoding").textContent = result.encoding;
  $("preview-text").textContent = visibleText(result.text, true) || t("空文件");
  $("preview-dialog").showModal();
  $("preview-text").scrollTop = 0;
  status(t("已读取文本预览"));
}

async function previewEntry(entry) {
  if (!canPreview(entry) || state.work || state.opening || modalOpen()) return;
  const source = state.path;
  const listing = state.listing;
  try {
    const result = await perform({ mode: "preview", source, encoding: state.archiveEncoding, embedded: listing.embedded_target ?? null, entry });
    if (state.listing === listing && !state.opening && !modalOpen()) showPreview(result, entry);
  } catch (error) {
    if (state.listing !== listing || state.opening || modalOpen()) return;
    status(message(error), error?.code !== "cancelled");
    if (error?.code === "password") {
      showOperation("preview", entry);
      dialogError(message(error));
    }
  }
}

function renderDestination() {
  const { parent: path, compact } = state.operation;
  if (compact) {
    const control = $("compact-destination");
    const choices = [...new Set([path, compact.current, ...recentDestinations].filter(Boolean))];
    control.replaceChildren(...(path ? [] : [new Option(t("请选择文件夹"), "")]),
      ...choices.map(choice => new Option(visibleText(choice), choice)));
    control.value = path || "";
    control.title = path ? visibleText(path) : "";
    $("compact-path-text").textContent = control.title || t("请选择文件夹");
    $("recent-destination").hidden = true;
    $("extract-location-here").checked = compact.location === "here";
    $("extract-location-custom").checked = compact.location === "custom";
    const here = compact.location === "here";
    $("extract-placement").value = here ? "folder" : "merge";
    $("extract-conflict").checked = here;
    $("compact-placement-note").textContent = here
      ? t("新建「") + visibleText($("output-name").value) + t("」文件夹，同名时自动编号。")
      : t("保留原目录，跳过同名项。");
    $("start").disabled = !path;
    return;
  }
  $("destination").textContent = path ? visibleText(path) : t("请选择文件夹");
  $("destination").title = path || "";
  recentDestinationOptions("recent-destination", path);
}

function updateSourceDefaults() {
  const operation = state.operation;
  if (operation.mode !== "create") return;
  const first = operation.sources[0];
  if (!operation.parentChosen) operation.parent = first ? dirname(first) : null;
  if (operation.nameEdited) return;
  const original = first ? basename(first) : "";
  let name = original.replace(archiveExtensions, "") || original;
  const extension = suffixes[$("create-format").value];
  const output = name.toLowerCase().endsWith(extension) ? name : name + extension;
  if (first && operation.parent === dirname(first) && output.toLowerCase() === original.toLowerCase()) name += t("-打包");
  $("output-name").value = name;
}

$("output-name").addEventListener("input", () => {
  if (state.operation?.mode === "create") state.operation.nameEdited = true;
  if ($("dialog-error").hasAttribute("data-name-conflict")) clearOperationError();
});

function renderSources() {
  const operation = state.operation;
  const count = operation.sources.length;
  const pages = Math.max(1, Math.ceil(count / sourcePageSize));
  operation.sourcePage = Math.min(operation.sourcePage, pages - 1);
  const offset = operation.sourcePage * sourcePageSize;
  $("source-paging").hidden = pages === 1;
  $("source-prev").disabled = operation.sourcePage === 0;
  $("source-next").disabled = operation.sourcePage === pages - 1;
  $("source-range").textContent = t("{0}–{1} / {2} 项", offset + 1, Math.min(offset + sourcePageSize, count), count.toLocaleString(unizipLocale));
  $("sources").replaceChildren();
  if (quickCreateWindow) {
    $("source-drop-hint").hidden = count > 0;
    $("quick-create-source-count").textContent = t("{0} 项", count.toLocaleString(unizipLocale));
  }
  for (const [index, path] of operation.sources.slice(offset, offset + sourcePageSize).entries()) {
    const label = element("span", "", visibleText(basename(path)));
    label.title = visibleText(path);
    const remove = button(t("移除"), "quiet", () => {
      operation.sources.splice(offset + index, 1);
      updateSourceDefaults();
      renderSources();
      renderDestination();
      const remaining = $("sources").querySelectorAll("button");
      const nextIndex = offset + index - operation.sourcePage * sourcePageSize;
      (remaining[Math.min(nextIndex, remaining.length - 1)] ?? $("add-files")).focus();
    });
    const item = element("li");
    remove.setAttribute("aria-label", t("移除 ") + label.title);
    if (quickCreateWindow) {
      item.append(icon("file"));
      remove.textContent = "";
      remove.append(icon("close"));
      remove.title = remove.getAttribute("aria-label");
    }
    item.append(label, remove);
    $("sources").append(item);
  }
}

for (const [id, step] of [["source-prev", -1], ["source-next", 1]]) {
  $(id).addEventListener("click", () => {
    state.operation.sourcePage += step;
    renderSources();
    $("sources").scrollTop = 0;
    if ($(id).disabled) $(step < 0 ? "source-next" : "source-prev").focus();
  });
}

function includeSources(paths) {
  const operation = state.operation;
  const known = new Set(operation.sources);
  const added = [...new Set(paths)].filter(path => !known.has(path));
  if (!added.length) return;
  if (known.size + added.length > 100000) return dialogError(t("一次最多添加 100,000 个压缩来源。"));
  operation.sources = [...operation.sources, ...added];
  operation.sourcePage = Math.floor((operation.sources.length - 1) / sourcePageSize);
  updateSourceDefaults();
  clearOperationError();
  renderSources();
  renderDestination();
}

async function addSources(kind) {
  const operation = state.operation;
  try {
    const paths = await pick(kind, operation.parent);
    if ($("operation").open && state.operation === operation) includeSources(paths);
  } catch (error) { dialogError(message(error)); }
}

async function chooseDestination() {
  const operation = state.operation;
  try {
    const [parent] = await pick("destination", operation.parent || operation.compact?.current);
    if (parent && state.operation === operation && $("operation").open) selectDestination(parent);
  } catch (error) { dialogError(message(error)); }
}

function embeddedOutputName(path) {
  if (!path) return "";
  const name = basename(path);
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(0, dot) + t("-内嵌") + name.slice(dot) : name + t("-内嵌");
}

function renderEmbeddedInputs() {
  const { carrier, archive } = state.operation;
  for (const [kind, path] of Object.entries({ carrier, archive })) {
    const field = $("embedded-" + kind + "-path");
    field.textContent = path ? visibleText(basename(path)) : t("未选择");
    field.title = path ? visibleText(path) : "";
  }
  $("start").disabled = !carrier || !archive;
}

async function chooseEmbeddedInput(kind) {
  const operation = state.operation;
  try {
    const [path] = await pick("embedded_" + kind, operation[kind] ? dirname(operation[kind]) : operation.parent || archiveDirectory());
    if (!path || state.operation !== operation || !$("operation").open) return;
    if (kind === "carrier") {
      const name = $("output-name");
      if (!name.value || name.value === embeddedOutputName(operation.carrier)) name.value = embeddedOutputName(path);
      operation.parent ||= dirname(path);
      renderDestination();
    }
    operation[kind] = path;
    clearOperationError();
    renderEmbeddedInputs();
  } catch (error) {
    if (state.operation === operation && $("operation").open) dialogError(message(error));
  }
}

function compressionOptions() {
  const format = $("create-format").value;
  const volume = $("volume-size");
  return {
    format,
    level: $("compression").disabled ? 5 : Number($("compression").value),
    source_delivery: compressionPresets.sourceDelivery,
    volume_mib: volume.disabled || !volume.value ? null : volume.valueAsNumber,
    encrypt_names: format === "seven_zip" && $("encrypt-names").checked,
  };
}

function clearOperationError() {
  const error = $("dialog-error");
  error.hidden = true;
  if (error.hasAttribute("data-name-conflict")) {
    error.removeAttribute("data-name-conflict");
    if (state.operation?.mode === "extract") $("start").textContent = t("开始解压");
  }
}

function dialogError(text, field = null) {
  clearOperationError();
  $("dialog-error").textContent = text;
  $("dialog-error").hidden = false;
  if (field) $(field).focus();
}

$("operation-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const operation = state.operation;
  const mode = operation.mode;
  const format = $(mode === "convert" ? "convert-format" : "create-format").value;
  let name = $("output-name").value;
  const extension = ["create", "convert"].includes(mode) ? suffixes[format] : mode === "revise" ? ".zip" : null;
  if (extension && name.trim() && !name.toLowerCase().endsWith(extension)) name += extension;
  if (state.picking || state.work || (mode === "create" && !$("preset-editor").hidden)) return;
  if (mode === "create" && !operation.sources.length) return dialogError(t("请添加要压缩的文件或文件夹。"), "add-files");
  if (mode === "create_embedded" && (!operation.carrier || !operation.archive)) return dialogError(t("请选择载体文件和 ZIP。"));
  const mergeExtraction = mode === "extract" && $("extract-placement").value === "merge";
  if (["create", "create_embedded", "extract", "revise", "convert", "save_entry"].includes(mode)) {
    if (!operation.parent) return dialogError(t("请选择输出位置。"), "choose-destination");
    if (!mergeExtraction && !name.trim()) return dialogError(t("请填写输出名称。"), "output-name");
  }
  const savedPassword = mode === "create" && !$("create-credential-option").hidden ? $("create-credential").value : "";
  const password = $("password-options").hidden || $("password-label").hidden || savedPassword ? null : $("password").value;
  let request = { mode, source: state.path, encoding: state.archiveEncoding, embedded: operation.embedded };
  if (mode === "create") {
    const zipComment = format === "zip" ? $("zip-comment").value : "";
    const problem = zipCommentProblem(zipComment);
    if (problem) return dialogError(problem);
    request = {
      mode, sources: operation.sources, parent: operation.parent, name, ...compressionOptions(),
      encrypt_names: format === "seven_zip" && Boolean(password || savedPassword) && $("encrypt-names").checked,
      zip_comment: zipComment || null,
    };
  } else if (mode === "create_embedded") {
    request = { mode, carrier: operation.carrier, archive: operation.archive, parent: operation.parent, name };
  } else if (mode === "convert") {
    const conversion = conversionSettings("convert");
    if (!conversion) return dialogError(t("请选择输出保护方式。"));
    Object.assign(request, { parent: operation.parent, name, conversion });
  } else if (mode === "extract") {
    if ($("dialog-error").hasAttribute("data-name-conflict")) {
      $("extract-conflict").checked = true;
      renderExtractionSummary();
    }
    Object.assign(request, {
      parent: operation.parent, name, selection: $("operation-scope").value === "selected" ? operation.selection : null,
      layout: $("extract-layout").value, placement: $("extract-placement").value,
      keep_both: !mergeExtraction && $("extract-conflict").checked,
      ...(mergeExtraction ? { merge_conflict: $("extract-merge-conflict").value } : {}),
    });
  } else if (mode === "test" && $("operation-scope").value === "selected") {
    request.selection = operation.selection;
  } else if (mode === "save_entry") {
    Object.assign(request, { parent: operation.parent, name, entry: operation.source });
  } else if (mode === "preview") {
    request.entry = operation.source;
  } else if (mode === "revise") {
    const action = $("edit-operation").value;
    let edit = { operation: action };
    if (action === "add") {
      if (!operation.sources.length) return dialogError(t("请添加文件或文件夹。"));
      Object.assign(edit, { sources: operation.sources, directory: operation.folder });
    } else if (action === "rename") {
      const target = operation.revisionTarget;
      const newName = $("rename").value;
      if (!target || !newName.trim()) return dialogError(t("请输入新名称。"));
      edit = target.kind === "directory"
        ? { operation: "rename_folder", directory: target.path, name: newName }
        : { operation: "rename", entry: target, name: newName };
    } else if (action === "move") {
      const target = operation.revisionTarget;
      if (!target) return dialogError(t("请选择一个文件或目录。"));
      const typed = $("move-directory").value.replaceAll("\\", "/").replace(/\/+$/, "");
      const normalized = typed.normalize("NFC");
      const directory = state.folders.has(typed) ? typed : [...state.folders.keys()]
        .find(path => path.normalize("NFC") === normalized);
      if (directory === undefined) return dialogError(t("请选择归档内已有的目录。"));
      Object.assign(edit, {
        directory,
        target: target.kind === "directory" ? { kind: "directory", path: target.path } : { kind: "file", entry: target },
      });
    } else if (action === "create_folder") {
      const folder = $("new-folder-name").value;
      if (!folder.trim()) return dialogError(t("请输入目录名称。"));
      Object.assign(edit, { directory: operation.folder, name: folder });
    } else if (action === "replace") {
      if (!operation.replacement) return dialogError(t("请选择替换文件。"));
      Object.assign(edit, { entry: operation.revisionTarget, source: operation.replacement });
    } else if (action === "remove") {
      if (!operation.selection?.length) return dialogError(t("请选择要移除的条目。"));
      edit.entries = operation.selection;
    }
    Object.assign(request, { parent: operation.parent, name, stamp: operation.stamp, edit });
  }
  $("password").value = "";
  $("convert-password").value = "";
  const credentials = savedPassword ? [savedPassword] : $("password-options").hidden ? []
    : [...$("vault-choices").querySelectorAll("input:checked")].map((item) => item.value);
  $("operation").close();
  if (mode === "unlock") {
    const { path, encoding, embedded, nested } = operation.source;
    await openArchive(path, encoding, password, credentials, embedded, nested);
    return;
  }
  if (mode === "open_nested") {
    await openNested(operation.source, password, credentials);
    return;
  }
  if (mode === "open_entry") {
    await openEntry(operation.source, password, credentials);
    return;
  }
  try {
    const result = await perform(request, password, credentials);
    if (result.type === "merged") {
      if (!result.error || result.files) rememberDestination(result.path);
      status(describeMerge(result), Boolean(result.error), true);
      return;
    }
    if (result.path && operation.parent) rememberDestination(dirname(result.path) || operation.parent);
    if (mode === "create") {
      const split = result.type === "split_archive";
      if (quickCreateWindow) $("quick-create-archive-name").textContent = visibleText(basename(result.path));
      const volumes = split ? t(" · {0} 卷", result.volumes) : "";
      const sizes = t("原始 {0} → 归档 {1}", size(result.bytes), size(result.archive_bytes));
      status(t("压缩完成 · {0} 个文件{1} · {2}{3}{4}", result.files.toLocaleString(unizipLocale), volumes, sizes, archiveSizeChange(result.archive_bytes, result.bytes), downloadMarkNote(result)),
        false, true, split ? result.first_volume : result.path, split ? t("打开首卷") : t("打开压缩包"));
      return;
    }
    if (mode === "preview") {
      if (state.path === request.source && !state.opening && !modalOpen()) showPreview(result, request.entry);
      return;
    }
    if (mode === "create_embedded") {
      status(t("内嵌 ZIP 已创建 · {0} · {1}{2}", visibleText(basename(result.path)), size(result.bytes), downloadMarkNote(result)),
        false, true, result.path, t("打开内嵌 ZIP"));
      return;
    }
    const label = { create: t("压缩完成"), extract: t("解压完成"), test: request.selection ? t("所选文件校验完成") : t("校验完成"), save_entry: t("文件已保存"), revise: t("ZIP 副本已保存"), convert: t("转换完成") }[mode];
    const output = ["extract", "save_entry"].includes(mode) && result.path ? " · " + visibleText(basename(result.path)) : "";
    status(t("{0}{1} · {2} 个文件 · {3}{4}{5}", label, output, result.files.toLocaleString(unizipLocale), size(result.bytes), result.skipped ? t(" · 跳过 ") + result.skipped + t(" 项") : "", downloadMarkNote(result)),
      false, Boolean(result.path), ["create", "revise", "convert"].includes(mode) ? result.path : null);
  } catch (error) {
    status(message(error), error?.code !== "cancelled");
    if (quickCreateWindow || ["password", "vault", "exists", "collision", "options", "unsafe_path", "disk_space"].includes(error?.code) ||
        ((mode === "revise" || mode === "extract") && error?.code === "io") ||
        (mode === "create_embedded" && ["io", "changed", "limit"].includes(error?.code))) {
      if (state.operation !== operation || state.work || state.opening || modalOpen()) return;
      if (quickCreateWindow) await native("set_create_window_compact", { compact: false }).catch(() => {});
      if (mode === "create") updateCreateOptions();
      const needsPassword = mode === "extract" && error.code === "password";
      const revealPassword = needsPassword && $("password-options").hidden;
      if (needsPassword) {
        $("password-options").hidden = false;
        $("operation-password-details").open = true;
      }
      const nameConflict = mode === "extract" && error.code === "exists" && !mergeExtraction && !request.keep_both;
      if (mode === "extract" && !operation.compact && !nameConflict && ["exists", "collision", "options"].includes(error.code)) $("extract-advanced").open = true;
      showOperationDialog();
      if (needsPassword) $("password").focus();
      dialogError(message(error));
      if (nameConflict) {
        const note = $("dialog-error");
        note.setAttribute("data-name-conflict", "");
        const subject = request.placement === "folder" ? "「" + visibleText(name) + "」" : t("同名项目");
        note.replaceChildren(icon("alert"), element("span", "", subject + t("已存在，保留两份会自动编号。")));
        $("start").textContent = t("保留两份并解压");
        $("start").focus();
      }
      if (operation.quick || revealPassword) {
        operation.quick = false;
        if (error.code !== "vault") void loadChoices();
      }
      if (error.code === "vault") {
        if (mode === "create") {
          $("create-credential").value = "";
          updateCreateOptions();
        } else {
          $("vault-choices").replaceChildren();
          $("vault-options").hidden = true;
        }
        void loadChoices();
      }
    }
  } finally {
    if (quickCreateWindow) drainPending();
  }
});

$("operation").addEventListener("click", event => {
  if (event.target === event.currentTarget && state.operation?.compact && !state.picking) {
    event.currentTarget.close();
  }
});
$("operation").addEventListener("close", () => {
  $("extract").setAttribute("aria-expanded", "false");
  $("password").value = "";
  $("convert-password").value = "";
  $("source-options").classList.remove("dragging");
  drainPending();
});
function conversionSettings(prefix) {
  const format = $(prefix + "-format").value;
  const mode = $(prefix + "-protection").value;
  if (!mode) return null;
  const protection = mode === "password" ? {
    mode,
    password: $(prefix + "-password").value,
    encrypt_names: format === "seven_zip" && $(prefix + "-encrypt-names").checked,
  } : { mode };
  return { format, level: format === "tar" ? 5 : Number($(prefix + "-compression").value), protection };
}

function syncConversionFields(prefix, visible) {
  const format = $(prefix + "-format").value;
  const protection = $(prefix + "-protection");
  const supportsPassword = format === "zip" || format === "seven_zip";
  protection.disabled = !visible;
  protection.options[2].disabled = !supportsPassword;
  if (!supportsPassword && protection.value === "password") protection.value = "";
  const encrypted = visible && protection.value === "password";
  const password = $(prefix + "-password");
  $(prefix + "-password-option").hidden = password.disabled = !encrypted;
  $(prefix + "-compression").disabled = format === "tar";
  if (!encrypted) password.value = "";
  $(prefix + "-encrypt-names-option").hidden = !encrypted || format !== "seven_zip";
}

function updateConvertOptions() {
  syncConversionFields("convert", state.operation?.mode === "convert");
}

$("operation-scope").addEventListener("change", () => {
  clearOperationError();
  const operation = state.operation;
  if (!operation.compact) return;
  const entries = $("operation-scope").value === "selected" ? operation.selection : state.listing.entries;
  const encrypted = entries.some(entry => entry.encrypted);
  $("password-options").hidden = !encrypted;
  if (encrypted && !$("vault-choices").childElementCount) void loadChoices();
});
$("extract-layout").addEventListener("change", () => {
  syncExtractionLayout("extract");
  renderExtractionSummary();
  clearOperationError();
});
$("extract-placement").addEventListener("change", () => {
  syncExtractionPlacement("extract");
  clearOperationError();
});
$("extract-conflict").addEventListener("change", () => {
  clearOperationError();
  renderExtractionSummary();
});
$("extract-merge-conflict").addEventListener("change", () => {
  syncExtractionPlacement("extract");
  clearOperationError();
});
$("compact-extract-mode").addEventListener("change", event => {
  const operation = state.operation;
  const compact = operation?.compact;
  if (!compact) return;
  compact.location = event.target.value;
  operation.parent = compact.location === "here" ? compact.current : compact.custom;
  clearOperationError();
  renderDestination();
  if (compact.location === "custom" && !operation.parent) void chooseDestination();
});
function selectDestination(parent) {
  const operation = state.operation;
  if (!operation || !parent) return;
  if (operation.compact) {
    if (parent !== operation.compact.current) operation.compact.location = "custom";
    if (operation.compact.location === "custom") operation.compact.custom = parent;
  }
  operation.parent = parent;
  if (operation.mode === "create") {
    operation.parentChosen = true;
    updateSourceDefaults();
  }
  clearOperationError();
  renderDestination();
}
for (const id of ["compact-destination", "recent-destination"]) {
  $(id).addEventListener("change", event => selectDestination(event.target.value));
}
$("convert-format").addEventListener("change", updateConvertOptions);
$("convert-protection").addEventListener("change", updateConvertOptions);

function updateCreateOptions() {
  if (state.operation?.mode !== "create") return;
  updateSourceDefaults();
  const format = $("create-format").value;
  const supportsVolumes = format === "zip" || format === "seven_zip";
  $("password-label").hidden = !supportsVolumes;
  $("volume-option").hidden = $("volume-size").disabled = !supportsVolumes;
  $("volume-note").hidden = !supportsVolumes || !$("volume-size").value;
  $("compression").disabled = format === "tar";
  $("create-zip-comment").hidden = format !== "zip";
  const saved = $("create-credential");
  $("create-credential-option").hidden = !supportsVolumes || saved.options.length < 2;
  if (!supportsVolumes) {
    $("password").value = "";
    saved.value = "";
  }
  $("password").disabled = Boolean(saved.value);
  $("encrypt-names-option").hidden = format !== "seven_zip" || !($("password").value || saved.value);
  compressionPresets.refresh();
}

$("create-format").addEventListener("change", updateCreateOptions);
$("volume-size").addEventListener("input", updateCreateOptions);
$("compression").addEventListener("change", () => compressionPresets.refresh());
$("encrypt-names").addEventListener("change", () => compressionPresets.refresh());
$("password").addEventListener("input", updateCreateOptions);
$("create-credential").addEventListener("change", () => {
  if ($("create-credential").value) $("password").value = "";
  updateCreateOptions();
});

async function loadChoices() {
  const operation = state.operation;
  if (operation.loadingChoices) return;
  operation.loadingChoices = true;
  try {
    const credentials = await native("vault_list");
    if (!$("operation").open || state.operation !== operation) return;
    if (operation.mode === "create") {
      const select = $("create-credential");
      select.replaceChildren(new Option(t("不选用"), ""), ...credentials.map(({ id, label }) => new Option(visibleText(label), id)));
      updateCreateOptions();
      return;
    }
    if ($("vault-choices").childElementCount) return;
    for (const credential of credentials) {
      const label = element("label", "", credential.label);
      const check = element("input");
      check.type = "checkbox";
      check.value = credential.id;
      label.prepend(check);
      $("vault-choices").append(label);
    }
    $("vault-options").hidden = !credentials.length;
  } catch (error) { if (state.operation === operation && $("operation").open) dialogError(message(error)); }
  finally { operation.loadingChoices = false; }
}

function renderVault() {
  $("vault-list").replaceChildren();
  const notice = $("vault-state");
  notice.hidden = !state.vaultLoading && !state.vaultError && state.credentials.length > 0;
  notice.classList.toggle("error", Boolean(state.vaultError));
  notice.textContent = state.vaultLoading ? t("正在读取密码字典…") : state.vaultError || t("暂无保存的密码");
  $("vault-retry").hidden = !state.vaultError || state.vaultLoading;
  $("vault-add").disabled = state.vaultLoading || Boolean(state.vaultError);
  for (const credential of state.credentials) {
    const remove = button(t("删除"), "quiet", async () => {
      if (!window.confirm(t("从密码字典删除“{0}”？", credential.label))) return;
      remove.disabled = true;
      try { state.credentials = await native("vault_remove", { id: credential.id }); renderVault(); }
      catch (error) { status(message(error), true); }
      finally { remove.disabled = false; }
    });
    const row = element("div", "vault-entry");
    row.append(icon("key"), element("span", "", visibleText(credential.label)), remove);
    $("vault-list").append(row);
  }
}

async function refreshVault() {
  if (state.vaultLoading || state.vaultSaving) return;
  state.vaultLoading = true;
  state.vaultError = null;
  renderVault();
  try { state.credentials = await native("vault_list"); }
  catch (error) { state.vaultError = message(error); }
  finally {
    state.vaultLoading = false;
    renderVault();
  }
}

$("vault-add").addEventListener("click", () => {
  $("vault-form").reset();
  $("vault-error").hidden = true;
  $("vault-dialog").showModal();
});
$("vault-retry").addEventListener("click", refreshVault);

function canDismissVault() {
  if (state.vaultSaving) return false;
  const changed = $("vault-label").value !== "" || $("vault-password").value !== "";
  return !changed || window.confirm(t("放弃尚未保存的密码条目？"));
}

for (const id of ["close-vault", "dismiss-vault"]) {
  $(id).addEventListener("click", () => { if (canDismissVault()) $("vault-dialog").close(); });
}
$("vault-dialog").addEventListener("cancel", (event) => {
  if (!canDismissVault()) event.preventDefault();
});
$("vault-dialog").addEventListener("close", () => {
  $("vault-form").reset();
  drainPending();
});

$("vault-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (state.vaultSaving) return;
  state.vaultSaving = true;
  const password = $("vault-password").value;
  $("vault-password").value = "";
  $("save-vault").disabled = $("vault-label").disabled = $("vault-password").disabled = true;
  $("vault-error").hidden = true;
  try {
    state.credentials = await native("vault_add", { label: $("vault-label").value, password });
    $("vault-dialog").close();
    renderVault();
    status(t("密码已保存到系统钥匙串"));
  } catch (error) {
    $("vault-error").textContent = message(error);
    $("vault-error").hidden = false;
  } finally {
    state.vaultSaving = false;
    $("save-vault").disabled = $("vault-label").disabled = $("vault-password").disabled = false;
  }
});

for (const view of ["work", "vault", "info", "settings"]) $("nav-" + view).addEventListener("click", () => show(view));
$("open").addEventListener("click", chooseArchive);
$("new").addEventListener("click", () => showOperation("create"));
$("new-more").addEventListener("click", () => {
  if (state.picking || modalOpen()) return;
  entryMenu.open($("new-more"), [
    { label: t("创建内嵌 ZIP…"), glyph: "layers", run: () => showOperation("create_embedded") },
  ]);
});
$("choose-embedded-carrier").addEventListener("click", () => chooseEmbeddedInput("carrier"));
$("choose-embedded-archive").addEventListener("click", () => chooseEmbeddedInput("archive"));
$("batch").addEventListener("click", () => batch.open());
$("parent-folder").addEventListener("click", goUp);
$("file-list").addEventListener("keydown", event => {
  const parent = (event.key === "ArrowUp" && (event.altKey || event.metaKey) && !event.ctrlKey) ||
    (event.key === "Backspace" && !event.altKey && !event.metaKey && !event.ctrlKey) ||
    (event.key === "PageUp" && event.ctrlKey && !event.altKey && !event.metaKey);
  if (!parent || event.shiftKey ||
      event.isComposing || modalOpen() || $("parent-folder").disabled) return;
  event.preventDefault();
  goUp();
  $("file-list").focus({ preventScroll: true });
});
$("outer-archive").addEventListener("click", returnToOuter);
$("extract").addEventListener("click", () => showOperation("extract", null, "popover"));
$("extract-more").addEventListener("click", () => {
  if (state.picking || modalOpen()) return;
  const scope = state.selected.size ? t("所选") : "";
  entryMenu.open($("extract-more"), [
    { label: t("解压设置…"), glyph: "settings", run: () => showOperation("extract") },
    { label: t("立即解压{0}到当前文件夹", scope), glyph: "folder", run: () => showOperation("extract", null, "folder") },
    { label: t("立即智能解压{0}", scope), glyph: "download", run: () => showOperation("extract", null, "smart") },
    { label: t("合并{0}到已有目录…", scope), glyph: "folder-open", run: () => showOperation("extract", null, "merge") },
  ]);
});
$("test").addEventListener("click", () => showOperation("test"));
$("properties").addEventListener("click", () => properties.open());
$("preview").addEventListener("click", () => previewEntry(selectedFile()));
$("close-preview").addEventListener("click", () => $("preview-dialog").close());
$("preview-save").addEventListener("click", () => {
  const entry = previewedEntry;
  $("preview-dialog").close();
  showOperation("save_entry", entry);
});
$("preview-dialog").addEventListener("close", () => {
  previewedEntry = null;
  $("preview-text").textContent = "";
  drainPending();
});
$("revise").addEventListener("click", () => showOperation("revise"));
$("convert").addEventListener("click", () => showOperation("convert"));
$("edit-operation").addEventListener("change", () => {
  clearOperationError();
  updateEdit();
});
$("move-directory").addEventListener("input", () => {
  clearOperationError();
  updateMoveSuggestions();
});
$("choose-replacement").addEventListener("click", chooseReplacement);
$("open-result").addEventListener("click", async () => {
  if (!state.newArchivePath) return;
  if (!quickCreateWindow) {
    void openArchive(state.newArchivePath);
    return;
  }
  try { await native("open_created_archive", { path: state.newArchivePath }); }
  catch (error) { status(message(error), true); }
});
$("reload").addEventListener("click", async () => {
  const { path, archiveEncoding, listing } = state;
  const error = await openArchive(path, archiveEncoding, null, [], listing?.embedded_target);
  if (error === "changed" && state.listing === listing && !state.opening) openArchive(path, archiveEncoding);
});
$("encoding").addEventListener("change", () => openArchive(state.path, $("encoding").value, null, [], state.listing?.embedded_target));
$("scan-embedded").addEventListener("click", scanEmbedded);
$("save-embedded").addEventListener("click", saveEmbedded);
$("embedded-select").addEventListener("change", () => {
  const choice = state.embeddedChoices?.find(item => item.target.footer === $("embedded-select").value);
  if (choice) openArchive(state.path, state.archiveEncoding, null, [], choice.target);
});
function updateSearch() {
  if (!state.listing) return;
  const scroll = $("file-list");
  const searching = Boolean($("search").value.trim());
  if (searching) state.searchOrigin ??= { page: state.page, scroll: scroll.scrollTop };
  const restore = searching ? null : state.searchOrigin;
  if (!searching && !restore) return;
  state.page = restore?.page ?? 0;
  renderArchive();
  scroll.scrollTop = restore?.scroll ?? 0;
  if (!searching) state.searchOrigin = null;
}
$("search").addEventListener("input", updateSearch);
$("search").addEventListener("keydown", event => {
  if (event.key !== "Escape" || event.isComposing || !$("search").value) return;
  event.preventDefault();
  $("search").value = "";
  updateSearch();
});
$("prev").addEventListener("click", () => { state.page--; renderArchive(); $("file-list").scrollTop = 0; });
$("next").addEventListener("click", () => { state.page++; renderArchive(); $("file-list").scrollTop = 0; });
$("clear-recent").addEventListener("click", () => {
  state.recent = [];
  saveRecent();
  recents();
  $("nav-work").focus();
});
$("add-files").addEventListener("click", () => addSources("files"));
$("add-folders").addEventListener("click", () => addSources("folders"));
$("choose-destination").addEventListener("click", chooseDestination);
for (const id of ["dismiss", "close-dialog"]) {
  $(id).addEventListener("click", () => {
    if (quickCreateWindow) return dismissQuickCreate();
    if (!canDismissOperation()) return;
    cancelNestedUnlock();
    $("operation").close();
  });
}
$("operation").addEventListener("cancel", (event) => {
  if (quickCreateWindow) {
    event.preventDefault();
    void dismissQuickCreate();
    return;
  }
  if (!canDismissOperation()) event.preventDefault();
  else cancelNestedUnlock();
});
$("cancel").addEventListener("click", async () => {
  $("cancel").disabled = true;
  try { await native("cancel"); } catch (error) { status(message(error), true); }
});
$("reveal").addEventListener("click", async () => {
  try { await native("reveal_output"); } catch (error) { status(message(error), true); }
});

let integration = null;
let integrationBusy = false;
let integrationConsentFromSettings = false;
const integrationDialog = $("integration-dialog");
const integrationGuide = $("integration-guide");

function canGuideIntegration() {
  return integration?.platform === "macos" && integration.enabled && !integration.partial;
}

function showIntegrationGuide() {
  if (!canGuideIntegration() || modalOpen()) return;
  $("integration-guide-error").hidden = true;
  integrationGuide.showModal();
}
const integrationDescriptions = {
  macos: t("在访达的「快速操作」或「服务」中，为文件夹添加「用 UniZip 压缩」，为压缩包添加「用 UniZip 打开」「用 UniZip 解压到当前文件夹」和「用 UniZip 解压到…」。解压到当前文件夹时，进度面板会在完成后自动关闭。"),
  windows: t("Windows 11 中可选中文件或文件夹，右键选择「UniZip → 压缩到…」。选中归档时还可打开或解压。「解压到当前文件夹」会在每个压缩包旁新建目录。双击打开方式可在 Windows 默认应用中选择。"),
  linux: t("在文件管理器的「打开方式」中添加「用 UniZip 解压」。"),
};

function renderIntegration() {
  const label = $("integration-state");
  label.textContent = integrationBusy ? t("正在更新…") : !integration ? t("无法读取注册状态")
    : integration.classic_only && integration.enabled ? t("已启用传统右键菜单")
    : integration.partial ? t("部分已注册") : integration.enabled ? (integration.platform === "macos" ? t("已添加到系统") : t("已注册")) : t("未注册");
  const description = integration?.classic_only ? t("此构建仅提供「显示更多选项」中的 UniZip 命令。一级菜单需要已签名的扩展。") : integrationDescriptions[integration?.platform];
  if (description) $("integration-description").textContent = description;
  const toggle = $("integration-toggle");
  toggle.hidden = !integration;
  toggle.disabled = integrationBusy;
  toggle.textContent = integration?.partial ? t("启用全部") : integration?.enabled ? t("关闭") : t("开启");
  $("integration-disable").hidden = !integration?.partial;
  $("integration-disable").disabled = integrationBusy;
  $("integration-retry").hidden = Boolean(integration) || integrationBusy;
  $("integration-guide-open").hidden = !canGuideIntegration();
  $("integration-guide-open").disabled = integrationBusy;
  $("archive-defaults").hidden = integration?.platform !== "windows" || !(integration.enabled || integration.partial);
  $("archive-defaults").disabled = integrationBusy;
  if (integration?.platform === "windows" && integration.supported_formats) {
    $("archive-defaults").textContent = t("默认应用（{0}/{1}）…", integration.default_formats, integration.supported_formats);
  }
  for (const id of ["menu-certificate", "dialog-menu-certificate"]) {
    $(id).hidden = !integration?.has_menu_certificate;
    $(id).disabled = integrationBusy;
  }
  for (const id of ["integration-signature", "integration-dialog-signature"]) {
    $(id).hidden = integration?.platform !== "windows" || !integration.partial;
    $(id).disabled = integrationBusy;
  }
  $("integration-enable").disabled = $("integration-later").disabled = integrationBusy;
}

function integrationError(text = "") {
  for (const id of ["integration-error", "integration-dialog-error"]) {
    $(id).textContent = text;
    $(id).hidden = !text;
  }
}

function showIntegrationConsent(fromSettings = false) {
  if (modalOpen()) return;
  integrationConsentFromSettings = fromSettings;
  $("integration-consent").textContent = $("integration-description").textContent;
  $("integration-title").textContent = integration.partial ? t("启用全部右键操作？") : t("启用右键菜单？");
  $("integration-later").textContent = fromSettings ? t("取消") : integration.partial ? t("保留已有操作") : t("暂不启用");
  $("integration-enable").textContent = integration.partial ? t("启用全部") : t("启用");
  integrationDialog.showModal();
}

function dismissIntegrationConsent() {
  if (integrationBusy) return;
  if (integrationConsentFromSettings) integrationDialog.close();
  else void changeIntegration(integration?.partial ? null : false);
}

async function loadIntegration(prompt = false) {
  if (integrationBusy) return;
  integrationBusy = true;
  renderIntegration();
  integrationError();
  try {
    integration = await native("integration_status");
    if (prompt && integration && !integration.decided) showIntegrationConsent();
  } catch (problem) {
    integrationError(message(problem, true));
  } finally {
    integrationBusy = false;
    renderIntegration();
  }
}

async function changeIntegration(enabled) {
  if (integrationBusy) return;
  integrationBusy = true;
  renderIntegration();
  integrationError();
  try {
    integration = await native("set_integration", { enabled });
    if (integrationDialog.open) integrationDialog.close();
    if (enabled === true) showIntegrationGuide();
  } catch (problem) {
    integrationError(message(problem, true));
    try { integration = await native("integration_status"); } catch { integration = null; }
  } finally {
    integrationBusy = false;
    renderIntegration();
  }
}

$("integration-toggle").addEventListener("click", () => {
  if (!integration) return;
  if (["windows", "macos"].includes(integration.platform) && (integration.partial || !integration.enabled)) {
    showIntegrationConsent(true);
  } else {
    void changeIntegration(integration.partial || !integration.enabled);
  }
});
$("integration-disable").addEventListener("click", () => changeIntegration(false));
$("integration-retry").addEventListener("click", () => loadIntegration());
$("integration-later").addEventListener("click", dismissIntegrationConsent);
$("integration-enable").addEventListener("click", () => changeIntegration(true));
integrationDialog.addEventListener("cancel", event => {
  event.preventDefault();
  dismissIntegrationConsent();
});
integrationDialog.addEventListener("close", drainPending);

$("integration-guide-open").addEventListener("click", showIntegrationGuide);
for (const id of ["menu-certificate", "dialog-menu-certificate"]) {
  $(id).addEventListener("click", async () => {
    if (!window.confirm(t("仅在信任此测试版时安装。请在证书窗口点「安装证书」，选择「本地计算机 → 将所有的证书都放入下列存储 → 受信任人」。这会影响这台电脑的所有用户。完成后回到 UniZip 启用菜单。"))) return;
    $(id).disabled = true;
    try { await native("open_menu_certificate"); }
    catch (problem) { integrationError(message(problem, true)); }
    finally { $(id).disabled = false; }
  });
}
$("archive-defaults").addEventListener("click", async () => {
  try {
    await native("open_archive_defaults");
    window.addEventListener("focus", refreshArchiveDefaults, { once: true });
  }
  catch (problem) { integrationError(message(problem)); }
});
function refreshArchiveDefaults() {
  if (state.view === "settings") void loadIntegration();
}
for (const id of ["integration-signature", "integration-dialog-signature"]) {
  $(id).addEventListener("click", async () => {
    $(id).disabled = true;
    try { await native("show_menu_package_properties"); }
    catch (problem) { integrationError(message(problem, true)); }
    finally { $(id).disabled = false; }
  });
}
$("integration-guide-close").addEventListener("click", () => integrationGuide.close());
integrationGuide.addEventListener("close", drainPending);
async function openFinderSettings(quickActions) {
  const quick = $("integration-guide-settings");
  const services = $("integration-guide-services");
  const error = $("integration-guide-error");
  quick.disabled = services.disabled = true;
  error.hidden = true;
  try {
    await native("open_finder_service_settings", { quickActions });
  } catch (problem) {
    if (!integrationGuide.open) return;
    error.textContent = message(problem);
    error.hidden = false;
  } finally {
    quick.disabled = services.disabled = false;
  }
}
$("integration-guide-settings").addEventListener("click", () => openFinderSettings(true));
$("integration-guide-services").addEventListener("click", () => openFinderSettings(false));

function runCommand(command) {
  if (modalOpen() || state.picking) return;
  if (["open", "new", "properties"].includes(command)) $(command).click();
  else if (command === "create-embedded") showOperation("create_embedded");
  else if (command === "select-entries" && state.view === "work") $("selection-tools").click();
  else if (command === "save-entry" && state.view === "work") {
    const entry = selectedFile();
    if (entry) showOperation("save_entry", entry);
  }
  else if (command === "batch" && !state.work) batch.open([], "extract");
  else if (command === "batch-test" && !state.work) batch.open([], "test");
  else if (["work", "vault", "info", "settings"].includes(command)) show(command);
  else if (command === "search" && state.listing && !state.work) {
    show("work");
    $("search").focus();
    $("search").select();
  }
}

$("language").addEventListener("change", async () => {
  const control = $("language");
  const error = $("language-error");
  const selected = control.value;
  error.hidden = true;
  if (state.work || state.opening || state.picking || modalOpen() || integrationBusy || state.vaultSaving) {
    control.value = languagePreference;
    error.textContent = t("请稍候，当前任务完成后再切换语言。");
    error.hidden = false;
    return;
  }
  control.disabled = true;
  try {
    if (tauri) await native("set_interface_language", { language: selected });
    else localStorage.setItem(LANGUAGE_KEY, selected);
    try {
      if (tauri) sessionStorage.setItem(LANGUAGE_KEY, selected);
      sessionStorage.setItem("unizip-return-to-settings", "1");
    }
    catch { /* storage is optional */ }
    location.reload();
  } catch (problem) {
    control.value = languagePreference;
    error.textContent = message(problem);
    error.hidden = false;
    control.disabled = false;
  }
});

function restoreInitialView() {
  try {
    if (sessionStorage.getItem("unizip-return-to-settings") === "1") {
      sessionStorage.removeItem("unizip-return-to-settings");
      return "settings";
    }
  } catch { /* storage is optional */ }
  return "work";
}

const systemAppearance = matchMedia("(prefers-color-scheme: dark)");
function updateAppearance() {
  const mode = $("appearance").value;
  document.documentElement.dataset.theme = mode === "system" ? (systemAppearance.matches ? "dark" : "light") : mode;
}

try {
  const saved = localStorage.getItem("unizip-appearance");
  if (["light", "dark", "system", "pine"].includes(saved)) $("appearance").value = saved;
} catch { /* storage is optional */ }
updateAppearance();
systemAppearance.addEventListener("change", updateAppearance);

function syncWindowAppearance() {
  if (!tauri) return;
  const appearance = $("appearance").value;
  native("set_appearance", { mode: appearance === "pine" ? "light" : appearance }).catch(() => {});
}

$("appearance").addEventListener("change", () => {
  try { localStorage.setItem("unizip-appearance", $("appearance").value); }
  catch { /* storage is optional */ }
  updateAppearance();
  syncWindowAppearance();
});
if ($("appearance").value !== "system") syncWindowAppearance();

document.addEventListener("keydown", (event) => {
  if (quickCreateWindow || !(event.metaKey || event.ctrlKey) || event.altKey || modalOpen()) return;
  const key = event.key.toLowerCase();
  const command = event.shiftKey ? { e: "batch", s: "save-entry", f: "select-entries" }[key] : { o: "open", n: "new", f: "search", i: "properties" }[key];
  if (command) { event.preventDefault(); runCommand(command); }
});
document.addEventListener("dragover", (event) => event.preventDefault());
document.addEventListener("drop", (event) => event.preventDefault());

async function receiveExternal() {
  try {
    if (quickCreateWindow) {
      const folders = await native("take_create_sources");
      state.pendingCreate = [...new Set([...state.pendingCreate, ...folders])].slice(0, 100000);
      drainPending();
      return;
    }
    const { paths, queue, open_archive, extractions = [] } = await native("take_external");
    state.pendingExtraction = [...state.pendingExtraction, ...extractions.filter(item => item.paths.length)].slice(0, 16);
    if (paths.length && (queue || $("batch-dialog").open)) {
      state.pendingBatch = [...new Set([...state.pendingBatch, ...paths])].slice(0, 65);
    } else if (paths.length) {
      state.pending = { path: paths[0], encoding: "auto" };
    }
    if (open_archive) state.pending = { path: open_archive, encoding: "auto" };
    drainPending();
  } catch (error) {
    status(message(error), true);
  }
}

function acceptsSourceDrop() {
  return $("operation").open && !$("source-options").hidden;
}

function canDropIntoZip(position) {
  if (!position || quickCreateWindow || state.work || state.opening || state.picking || modalOpen() ||
      state.view !== "work" || !state.listing?.editable_zip) return false;
  const target = document.elementFromPoint(position.x / devicePixelRatio, position.y / devicePixelRatio);
  return Boolean(target?.closest("#file-list"));
}

function showDropTarget(position) {
  if (explorerDragging) return;
  const adding = canDropIntoZip(position);
  $("file-list").classList.toggle("drop-to-zip", adding);
  const target = acceptsSourceDrop() ? "source-options" : $("batch-dialog").open ? "batch-dialog" : "workspace";
  $(target).classList.toggle("dragging", !adding);
}

function clearDropHighlight() {
  $("file-list").classList.remove("drop-to-zip");
  for (const id of ["workspace", "batch-dialog", "source-options"]) $(id).classList.remove("dragging");
}

async function dismissQuickCreate() {
  if (state.picking) return;
  if (state.work) {
    $("cancel").focus();
    return;
  }
  if ($("operation").open && !canDismissOperation()) return;
  try { await native("close_create_window"); }
  catch (error) {
    if ($("operation").open) dialogError(message(error));
    else status(message(error), true);
  }
}

function setupQuickCreate() {
  const summary = element("summary", "", t("高级选项"));
  const detail = element("details", "quick-create-advanced");
  detail.id = "quick-create-advanced";
  const fields = element("div", "quick-create-fields");
  fields.append($("volume-option"),
    $("volume-note"), $("create-zip-comment"), $("password-options"));
  detail.append(summary, fields);

  const sources = $("source-options");
  const caption = sources.querySelector(".field-caption");
  caption.id = "quick-create-source-title";
  sources.setAttribute("aria-labelledby", caption.id);
  const sourceHeader = element("div", "quick-create-source-header");
  const sourceCount = element("span", "selection-note");
  sourceCount.id = "quick-create-source-count";
  const sourceList = element("div", "quick-create-source-list");
  $("source-drop-hint").textContent = t("拖放文件或文件夹");
  const sourceButtons = sources.querySelector(".input-buttons");
  sourceHeader.append(caption, sourceCount);
  sourceList.append($("source-drop-hint"), $("sources"), $("source-paging"));
  sources.replaceChildren(sourceHeader, sourceList, sourceButtons);

  const layout = element("div", "quick-create-layout");
  const settings = element("div", "quick-create-settings");
  const settingsFields = element("div", "quick-create-settings-fields");
  const destination = $("destination-options");
  destination.prepend($("output-name-option"));
  $("choose-destination").textContent = t("更改…");
  $("choose-destination").setAttribute("aria-label", t("选择保存文件夹"));
  settingsFields.append($("create-options"), destination, detail);
  settings.append(settingsFields, $("dialog-error"));
  layout.append(sources, settings);
  $("operation-form").querySelector(".dialog-body").prepend(layout);

  const statusBar = document.querySelector(".status");
  const archiveName = element("h2", "quick-create-archive-name");
  archiveName.id = "quick-create-archive-name";
  const title = element("div", "quick-create-task-title");
  const percent = element("span", "");
  percent.id = "quick-create-percent";
  title.append(archiveName, percent);
  statusBar.querySelector(".status-content").prepend(title);
  const progress = element("progress", "");
  progress.id = "quick-create-progress";
  progress.max = 1;
  progress.setAttribute("aria-label", t("压缩进度"));
  const current = element("p", "selection-note");
  current.id = "quick-create-current";
  const detailRow = element("div", "quick-create-task-detail");
  detailRow.append($("activity-title"), $("activity-detail"), current);
  $("activity").replaceChildren(progress, detailRow);
  $("quick-create-result").append(statusBar);
  statusBar.querySelector(".status-actions").append(button(t("关闭"), "button secondary quick-create-close", dismissQuickCreate));
  new ResizeObserver(syncQuickCreateProgress).observe(progress);
}

let quickProgressSync = Promise.resolve();
function syncQuickCreateProgress() {
  quickProgressSync = quickProgressSync.then(async () => {
    const progress = $("quick-create-progress");
    const { x, y, width, height } = progress.getBoundingClientRect();
    const frame = state.work && width > 0 && height > 0
      ? { x, y, width, height, viewport_height: window.innerHeight }
      : null;
    const fraction = progress.hasAttribute("value") ? progress.value : null;
    const shown = await native("set_create_progress", { frame, fraction }).catch(() => false);
    progress.toggleAttribute("data-native", Boolean(shown));
  });
}

function updateQuickCreateProgress({ files, bytes, total_bytes, path }) {
  if (!state.work) return;
  const progress = $("quick-create-progress");
  const knownTotal = total_bytes > 0;
  const ratio = knownTotal ? Math.min(1, bytes / total_bytes) : null;
  if (ratio === null) progress.removeAttribute("value");
  else progress.value = ratio;
  $("quick-create-percent").textContent = ratio === null ? "" : `${Math.floor(ratio * 100)}%`;
  $("activity-title").textContent = ratio === 1 ? t("正在完成…") :
    total_bytes === undefined && path ? visibleText(path) : t("正在压缩…");
  $("activity-title").hidden = knownTotal && ratio < 1;
  $("activity-detail").textContent = knownTotal && ratio < 1
    ? t("{0} 项 · {1} / {2}", files.toLocaleString(unizipLocale), size(bytes), size(total_bytes))
    : "";
  $("quick-create-current").textContent = knownTotal && ratio < 1 && path ? " · " + visibleText(path) : "";
  $("quick-create-current").title = $("quick-create-current").textContent;
  syncQuickCreateProgress();
}

async function connect() {
  if (!tauri) return;
  let external = Promise.resolve();
  const receiveInOrder = () => { external = external.then(receiveExternal); return external; };
  await tauri.event.listen(quickCreateWindow ? "unizip-create" : "unizip-open", receiveInOrder);
  if (quickCreateWindow) await tauri.event.listen("unizip-close-create", dismissQuickCreate);
  else await tauri.event.listen("unizip-command", ({ payload }) => runCommand(payload));
  await tauri.event.listen("unizip-batch-progress", ({ payload }) => {
    batch.update(payload);
    quickExtract.update(payload);
  });
  await tauri.event.listen("unizip-progress", ({ payload }) => {
    if (quickCreateWindow) {
      updateQuickCreateProgress(payload);
      return;
    }
    properties.update(payload);
    $("activity-detail").textContent = t("{0} 项 · {1} · {2}", payload.files.toLocaleString(unizipLocale), size(payload.bytes), visibleText(payload.path));
  });
  await tauri.event.listen("unizip-drag-error", ({ payload }) => status(translateNative(payload), true));
  await tauri.event.listen("tauri://drag-drop", ({ payload }) => {
    clearDropHighlight();
    if (explorerDragging) return;
    if (acceptsSourceDrop()) includeSources(payload.paths);
    else if (payload.paths.length && canDropIntoZip(payload.position)) {
      showOperation("revise", null, "add", []);
      includeSources(payload.paths);
    } else if (!quickCreateWindow) native("queue_dropped_archives", { paths: payload.paths }).catch(error => status(message(error), true));
  });
  for (const event of ["tauri://drag-enter", "tauri://drag-over"]) {
    await tauri.event.listen(event, ({ payload }) => showDropTarget(payload.position));
  }
  await tauri.event.listen("tauri://drag-leave", clearDropHighlight);
  if (!quickCreateWindow) {
    native("decoder_isolation").then(text => { $("decoder-isolation").textContent = translateNative(text); },
      () => { $("decoder-isolation").textContent = t("无法读取解码进程隔离状态。"); });
    await loadIntegration(true);
  }
  await receiveInOrder();
}

const batch = createBatchDialog();
const quickExtract = createQuickExtractDialog();
const cancelMarquee = installMarqueeSelection();
createSelectionTools();
const properties = createPropertiesDialog();
const compressionPresets = createCompressionPresets();
const entryMenu = createEntryMenu();
if (quickCreateWindow) setupQuickCreate();
else {
  recents();
  breadcrumbs();
  show(restoreInitialView());
  initializeVersionDisplay();
}
connect().catch((error) => status(message(error), true));
