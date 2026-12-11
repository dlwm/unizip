"use strict";

function createSelectionTools() {
  const dialog = $("selection-dialog");
  const mask = $("selection-mask");
  const scope = $("selection-scope");

  function error(text = "") {
    $("selection-error").textContent = text;
    $("selection-error").hidden = !text;
  }

  function open() {
    if ($("selection-tools").disabled || modalOpen() || state.picking) return;
    entryMenu.close();
    error();
    dialog.showModal();
  }

  function normalized(text) {
    return text.normalize("NFC").toLowerCase();
  }

  function match(pattern, text) {
    let p = 0;
    let t = 0;
    let star = -1;
    let restart = 0;
    while (t < text.length) {
      const token = pattern[p];
      if (token === "*") {
        star = p++;
        restart = t;
      } else if (token === "?" || token === text[t]) {
        p++;
        t++;
      } else if (star >= 0) {
        p = star + 1;
        t = ++restart;
      } else {
        return false;
      }
    }
    while (pattern[p] === "*") p++;
    return p === pattern.length;
  }

  function changeByMask(event) {
    event.preventDefault();
    const lines = mask.value.split(/\r?\n/).map(line => line.trim()).filter(Boolean);
    if (!lines.length || lines.length > 8) return error(t("请填写 1 至 8 条匹配规则，每行一条。"));
    const patterns = lines.map(line => {
      const rule = normalized(line.replaceAll("\\", "/"));
      return { pattern: Array.from(rule), path: rule.includes("/") };
    });
    const rows = scope.checked ? state.listing.entries : state.visible;
    const selected = event.submitter?.value !== "remove";
    let found = 0;
    let changed = 0;
    for (const entry of rows) {
      if (entry.kind !== "file") continue;
      const path = normalized(entry.path);
      const name = path.slice(path.lastIndexOf("/") + 1);
      let pathChars, nameChars;
      if (!patterns.some(rule => match(rule.pattern, rule.path
        ? (pathChars ??= Array.from(path)) : (nameChars ??= Array.from(name))))) continue;
      found++;
      if (state.selected.has(entry.id) !== selected) {
        changed++;
        setSelected([entry], selected);
      }
    }
    if (!found) return error(t("没有匹配的文件。检查规则或切换到整个归档。"));
    refreshSelection();
    dialog.close();
    status((selected ? t("已选中 ") : t("已取消选择 ")) + changed.toLocaleString(unizipLocale) + t(" 个文件"));
  }

  function listTargets() {
    const pending = [...state.visible];
    const folders = new Set();
    const entries = new Map();
    while (pending.length) {
      const row = pending.pop();
      if (row.kind === "blocked") continue;
      if (row.id !== undefined) entries.set(row.id, row);
      if (row.kind !== "directory" || folders.has(row.path)) continue;
      folders.add(row.path);
      for (const child of state.folders.get(row.path)?.values() ?? []) pending.push(child);
    }
    return entries.values();
  }

  function selectList() {
    setSelected(listTargets(), true);
    refreshSelection();
  }

  $("selection-tools").addEventListener("click", open);
  $("selection-close").addEventListener("click", () => dialog.close());
  $("selection-form").addEventListener("submit", changeByMask);
  $("selection-page").addEventListener("click", () => {
    for (const row of selectionRows) setSelected(row.targets, true);
    refreshSelection();
    dialog.close();
  });
  $("selection-all").addEventListener("click", () => {
    selectList();
    dialog.close();
  });
  $("selection-invert").addEventListener("click", () => {
    for (const entry of listTargets()) setSelected([entry], !state.selected.has(entry.id));
    refreshSelection();
    dialog.close();
  });
  function clearSelection() {
    state.selected.clear();
    selectionAnchor = null;
    refreshSelection();
  }
  $("clear-selection").addEventListener("click", () => {
    clearSelection();
    $("selection-tools").focus();
  });
  $("selection-clear").addEventListener("click", () => {
    clearSelection();
    dialog.close();
  });
  mask.addEventListener("input", () => error());
  scope.addEventListener("change", () => {
    $("selection-scope-note").hidden = scope.checked;
    error();
  });
  dialog.addEventListener("close", drainPending);

  $("file-list").addEventListener("keydown", event => {
    if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey ||
        event.key.toLowerCase() !== "a" || $("selection-tools").disabled || modalOpen()) return;
    event.preventDefault();
    selectList();
  });
}

function installMarqueeSelection() {
  const list = $("file-list");
  const box = element("div", "selection-marquee");
  box.setAttribute("aria-hidden", "true");
  let gesture = null;
  let frame = 0;
  let suppressClick = false;

  function finish(restore = false) {
    if (!gesture) return;
    const { id, original, anchor, active } = gesture;
    gesture = null;
    cancelAnimationFrame(frame);
    frame = 0;
    box.remove();
    if (list.hasPointerCapture(id)) list.releasePointerCapture(id);
    if (active && restore) {
      state.selected = original;
      selectionAnchor = anchor;
      refreshSelection();
    }
  }

  function draw() {
    frame = 0;
    const g = gesture;
    if (!g?.active) return;
    if (state.work || state.opening || !state.listing) { finish(true); return; }
    const bounds = list.getBoundingClientRect();
    const header = list.querySelector("thead").getBoundingClientRect().height;
    const top = bounds.top + header;
    const bottom = bounds.top + list.clientHeight;
    const before = list.scrollTop;
    if (g.y < top + 16) list.scrollTop -= Math.min(18, top + 16 - g.y);
    else if (g.y > bottom - 16) list.scrollTop += Math.min(18, g.y - bottom + 16);
    const x = Math.max(0, Math.min(list.clientWidth, g.x - bounds.left)) + list.scrollLeft;
    const y = Math.max(top, Math.min(bottom, g.y)) - bounds.top + list.scrollTop;
    const left = Math.min(g.startX, x), right = Math.max(g.startX, x);
    const first = Math.min(g.startY, y), last = Math.max(g.startY, y);
    const visibleTop = Math.max(first, list.scrollTop + header);
    box.style.left = left + "px";
    box.style.top = visibleTop + "px";
    box.style.width = Math.max(1, right - left) + "px";
    box.style.height = Math.max(1, Math.min(last, list.scrollTop + list.clientHeight) - visibleTop) + "px";
    const hits = g.rows.filter(row => row.bottom >= first && row.top <= last &&
      row.right >= left && row.left <= right);
    if (hits.length !== g.previous?.length || hits.some((row, i) => row !== g.previous[i])) {
      state.selected = g.additive ? new Map(g.original) : new Map();
      for (const row of hits) setSelected(row.targets, true);
      g.previous = hits;
      selectionAnchor = hits.length ? hits[0].index : null;
      refreshSelection();
    }
    if (list.scrollTop !== before) frame = requestAnimationFrame(draw);
  }

  list.addEventListener("pointerdown", event => {
    suppressClick = false;
    if (gesture || !event.isPrimary || event.button !== 0 || event.pointerType === "touch" ||
        state.work || state.opening || !state.listing || event.target.closest("thead, button, input")) return;
    const additive = event.metaKey || event.ctrlKey || event.shiftKey;
    if (!additive && event.target.closest("[data-archive-drag]")) return;
    const rect = list.getBoundingClientRect();
    if (event.clientX >= rect.left + list.clientWidth) return;
    gesture = { id: event.pointerId, x: event.clientX, y: event.clientY,
      downX: event.clientX, downY: event.clientY, startX: event.clientX - rect.left + list.scrollLeft,
      startY: event.clientY - rect.top + list.scrollTop, additive };
  });

  window.addEventListener("pointermove", event => {
    const g = gesture;
    if (!g || event.pointerId !== g.id) return;
    if (!(event.buttons & 1)) { finish(true); return; }
    g.x = event.clientX;
    g.y = event.clientY;
    if (!g.active) {
      if (Math.hypot(g.x - g.downX, g.y - g.downY) < 4) return;
      g.active = true;
      g.original = new Map(state.selected);
      g.anchor = selectionAnchor;
      const rect = list.getBoundingClientRect();
      g.rows = selectionRows.map(({ tr, targets, index }) => {
        const row = tr.getBoundingClientRect();
        return { targets, index, top: row.top - rect.top + list.scrollTop,
          bottom: row.bottom - rect.top + list.scrollTop, left: row.left - rect.left + list.scrollLeft,
          right: row.right - rect.left + list.scrollLeft };
      });
      list.setPointerCapture(g.id);
      list.append(box);
      list.focus({ preventScroll: true });
      suppressClick = true;
    }
    if (!frame) frame = requestAnimationFrame(draw);
  });
  window.addEventListener("pointerup", event => {
    if (gesture?.id !== event.pointerId) return;
    if (gesture.active) {
      gesture.x = event.clientX;
      gesture.y = event.clientY;
      cancelAnimationFrame(frame);
      draw();
    }
    finish();
  });
  for (const type of ["pointercancel", "lostpointercapture"]) {
    list.addEventListener(type, event => {
      if (gesture?.id === event.pointerId && (type === "pointercancel" || event.target === list)) finish(true);
    });
  }
  window.addEventListener("blur", () => finish(true));
  list.addEventListener("keydown", event => {
    if (event.key === "Escape" && gesture?.active) { event.preventDefault(); finish(true); }
  });
  list.addEventListener("click", event => {
    if (suppressClick && event.detail) {
      event.stopImmediatePropagation();
      suppressClick = false;
    } else if (!event.target.closest("tr, button") && state.listing && !state.work && !state.opening &&
        !event.shiftKey && !event.ctrlKey && !event.metaKey) {
      state.selected.clear();
      selectionAnchor = null;
      refreshSelection();
    }
  }, true);
  return () => finish();
}
