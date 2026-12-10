"use strict";

function createCompressionPresets() {
  const storageKey = "unizip-compression-presets";
  const limit = 24;
  const formats = ["zip", "seven_zip", "tar", "tar_gz"];
  const names = $("preset-choice");
  const editor = $("preset-editor");
  const edit = $("preset-manage");
  const title = $("preset-name");
  const remove = $("preset-remove");
  const copy = $("preset-copy");
  const key = name => name.normalize("NFC").toLowerCase();
  const builtIn = Symbol("source delivery");
  const deliveryOptions = { format: "zip", level: 5, volume_mib: null, encrypt_names: false, source_delivery: true };
  let active = "";
  let sourceDelivery = false;
  let copying = false;
  let data = load();

  function validName(name) {
    return typeof name === "string" && name.trim() === name && name.length > 0 && name.length <= 60;
  }

  function validOptions(options) {
    return options && formats.includes(options.format) && [1, 5, 9].includes(options.level) &&
      typeof options.encrypt_names === "boolean" &&
      (options.source_delivery === undefined || typeof options.source_delivery === "boolean") &&
      (options.volume_mib === null || (
        ["zip", "seven_zip"].includes(options.format) && Number.isInteger(options.volume_mib) &&
        options.volume_mib >= 1 && options.volume_mib <= 32768
      ));
  }

  function load() {
    try {
      const raw = JSON.parse(localStorage.getItem(storageKey) || "null");
      if (!Array.isArray(raw?.profiles)) return { profiles: [], defaultName: "" };
      const profiles = [];
      const seen = new Set();
      for (const row of raw.profiles) {
        if (!validName(row?.name) || !validOptions(row.options) || seen.has(key(row.name))) continue;
        const { format, level, volume_mib, encrypt_names } = row.options;
        profiles.push({ name: row.name, options: { format, level, volume_mib, encrypt_names, source_delivery: row.options.source_delivery === true } });
        seen.add(key(row.name));
        if (profiles.length === limit) break;
      }
      const defaultName = profiles.some(row => row.name === raw.defaultName) ? raw.defaultName : "";
      return { profiles, defaultName };
    } catch {
      return { profiles: [], defaultName: "" };
    }
  }

  function save(next) {
    try {
      localStorage.setItem(storageKey, JSON.stringify(next));
      data = next;
      return true;
    } catch {
      showError(t("无法保存压缩预设。请检查 UniZip 的本地数据存储后重试。"));
      return false;
    }
  }

  function showError(text = "") {
    $("preset-error").textContent = text;
    $("preset-error").hidden = !text;
  }

  function current() {
    return data.profiles.find(row => row.name === active);
  }

  function render() {
    names.replaceChildren(new Option(t("自定义"), ""), new Option(t("源码交付（内置）"), "delivery"), ...data.profiles.map(row => {
      const label = visibleText(row.name) + (row.name === data.defaultName ? t("（默认）") : "");
      return new Option(label, "user:" + row.name);
    }));
    names.value = active === builtIn ? "delivery" : active ? "user:" + active : "";
    refresh();
  }

  function refresh() {
    const options = current()?.options;
    if (!options) {
      edit.textContent = t("保存预设…");
      return;
    }
    const draft = compressionOptions();
    const changed = Object.keys(options).some(field => options[field] !== draft[field]);
    edit.textContent = changed ? t("保存修改…") : t("管理预设…");
  }

  function setSourceDelivery(enabled) {
    sourceDelivery = enabled;
    $("source-delivery-note").hidden = !enabled;
  }

  function apply(options) {
    const { format, level, volume_mib, encrypt_names } = options;
    setSourceDelivery(options.source_delivery === true);
    $("create-format").value = format;
    $("compression").value = String(level);
    $("volume-size").value = volume_mib ?? "";
    $("encrypt-names").checked = format === "seven_zip" ? encrypt_names : true;
    updateCreateOptions();
  }

  names.addEventListener("change", () => {
    active = names.value === "delivery" ? builtIn : names.value.slice(5);
    const options = active === builtIn ? deliveryOptions : current()?.options;
    if (options) apply(options);
    else setSourceDelivery(false);
    refresh();
  });

  function showEditor(open, focus = false) {
    editor.hidden = !open;
    if (!open) copying = false;
    names.disabled = edit.disabled = $("start").disabled = open;
    title.disabled = !open;
    edit.setAttribute("aria-expanded", String(open));
    if (focus) (open ? title : edit).focus();
  }

  edit.addEventListener("click", () => {
    if (!$("volume-size").reportValidity()) return;
    const selected = current();
    $("preset-editor-title").textContent = selected ? t("编辑压缩预设") : t("保存压缩预设");
    title.value = selected?.name ?? "";
    $("preset-default").checked = Boolean(selected && active === data.defaultName);
    remove.hidden = copy.hidden = !selected;
    showError();
    showEditor(true, true);
    title.select();
  });

  copy.addEventListener("click", () => {
    const selected = current();
    if (!selected) return;
    copying = true;
    $("preset-editor-title").textContent = t("另存压缩预设");
    title.value = selected.name.slice(0, 57) + t(" 副本");
    $("preset-default").checked = false;
    remove.hidden = copy.hidden = true;
    showError();
    title.select();
  });

  function saveEditor() {
    const name = title.value.trim();
    const previous = copying ? null : current();
    if (!validName(name)) return showError(t("请输入 1 到 60 个字符的预设名称。"));
    if (data.profiles.some(row => row !== previous && key(row.name) === key(name))) {
      return showError(t("已有同名预设。"));
    }
    if (!previous && data.profiles.length >= limit) return showError(t("最多可保存 24 个预设。"));
    const options = compressionOptions();
    if (!validOptions(options)) return showError(t("压缩选项无效，请返回检查分卷大小。"));
    const entry = { name, options };
    const profiles = previous
      ? data.profiles.map(row => row === previous ? entry : row)
      : [...data.profiles, entry];
    const defaultName = $("preset-default").checked ? name : previous?.name === data.defaultName ? "" : data.defaultName;
    if (!save({ profiles, defaultName })) return;
    active = name;
    render();
    showEditor(false, true);
  }

  remove.addEventListener("click", () => {
    if (!current() || !window.confirm(t("删除这个压缩预设？"))) return;
    const profiles = data.profiles.filter(row => row.name !== active);
    const defaultName = data.defaultName === active ? "" : data.defaultName;
    if (!save({ profiles, defaultName })) return;
    active = "";
    setSourceDelivery(false);
    render();
    showEditor(false, true);
  });

  $("preset-save").addEventListener("click", saveEditor);
  $("preset-dismiss").addEventListener("click", () => showEditor(false, true));
  editor.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      event.preventDefault();
      showEditor(false, true);
    } else if (event.key === "Enter" && event.target === title && !event.isComposing) {
      event.preventDefault();
      saveEditor();
    }
  });

  return {
    get sourceDelivery() { return sourceDelivery; },
    reset() {
      setSourceDelivery(false);
      showEditor(false);
      active = data.defaultName;
      const row = current();
      if (row) apply(row.options);
      render();
    },
    hasDraft() {
      if (editor.hidden) return false;
      const selected = current();
      return copying || title.value !== (selected?.name ?? "") ||
        $("preset-default").checked !== Boolean(selected && active === data.defaultName);
    },
    refresh,
  };
}
