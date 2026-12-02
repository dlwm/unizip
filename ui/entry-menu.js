"use strict";

function createEntryMenu() {
  const menu = $("entry-menu");
  let anchor = null;

  function close(restoreFocus = false) {
    if (menu.hidden) return;
    menu.hidden = true;
    anchor?.setAttribute("aria-expanded", "false");
    if (restoreFocus) anchor?.focus({ preventScroll: true });
    anchor = null;
  }

  function open(target, actions, point) {
    close();
    anchor = target;
    anchor.setAttribute("aria-expanded", "true");
    menu.replaceChildren(...actions.map(({ label, glyph, run }) => {
      const item = button(label, "entry-menu-item", () => {
        close(true);
        run();
      });
      item.setAttribute("role", "menuitem");
      item.tabIndex = -1;
      item.prepend(icon(glyph));
      return item;
    }));
    menu.hidden = false;
    const rect = anchor.getBoundingClientRect();
    const { width, height } = menu.getBoundingClientRect();
    const x = point?.x ?? rect.right - width;
    const y = point?.y ?? rect.bottom;
    menu.style.left = Math.max(6, Math.min(x, innerWidth - width - 6)) + "px";
    menu.style.top = Math.max(6, Math.min(y, innerHeight - height - 6)) + "px";
    menu.firstElementChild.focus({ preventScroll: true });
  }

  menu.addEventListener("keydown", event => {
    if (event.key === "Escape" || event.key === "Tab") {
      if (event.key === "Escape") event.preventDefault();
      close(true);
      return;
    }
    const entries = Array.from(menu.children);
    const index = entries.indexOf(document.activeElement);
    const target = {
      ArrowDown: (index + 1) % entries.length,
      ArrowUp: (index - 1 + entries.length) % entries.length,
      Home: 0,
      End: entries.length - 1,
    }[event.key];
    if (Number.isInteger(target)) {
      event.preventDefault();
      entries[target].focus({ preventScroll: true });
    }
  });
  document.addEventListener("pointerdown", event => {
    if (!menu.contains(event.target) && !anchor?.contains(event.target)) close();
  });
  $("file-list").addEventListener("scroll", () => close());
  window.addEventListener("resize", () => close());
  window.addEventListener("blur", () => close());
  return { open, close };
}
