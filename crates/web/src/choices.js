// Select control adapted from KirillSachkov/herdr-kit
// ee91d78220cf5ca15662f83687308ade901e33b2, src/page.js (MIT, see licenses/herdr-kit-MIT.txt).
// Keep a single-select menu inside its panel. A headless browser has no
// system popup and an embedded view can be partly covered by other panels.
(() => {
  let list;
  const shut = () => {
    if (!list) return;
    const {host, el, expanded} = list;
    list = null;
    host.remove();
    if (expanded == null) el.removeAttribute("aria-expanded");
    else el.setAttribute("aria-expanded", expanded);
  };
  const drop = el => {
    if (!el.isConnected || el.matches(":disabled")) return;
    const host = document.createElement("div");
    const root = host.attachShadow({mode:"closed"});
    const box = el.getBoundingClientRect();
    host.style.cssText = "all:initial;position:fixed;inset:auto;margin:0;border:0;padding:0;background:none;overflow:visible;z-index:2147483647";
    root.innerHTML = `<style>div{box-sizing:border-box}.l{position:fixed;overflow:auto;padding:4px;border-radius:8px;border:1px solid #8884;background:Canvas;color:CanvasText;box-shadow:0 8px 28px #0004;font:13px system-ui}.o{padding:5px 10px;border-radius:5px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;cursor:default}.o.g{font-weight:600;opacity:.6}.o.x{opacity:.4}.o.n{background:#3b82f6;color:#fff}.i{padding-left:22px}</style>`;
    const l = document.createElement("div");
    l.className = "l";
    l.setAttribute("role", "listbox");
    const scheme = getComputedStyle(el).colorScheme;
    l.style.colorScheme = scheme === "normal" ? "light dark" : scheme;
    const rows = [];
    for (const option of el.querySelectorAll("optgroup,option")) {
      const group = option instanceof HTMLOptGroupElement;
      const parent = option.parentElement;
      if (option.hidden || parent.hidden || getComputedStyle(option).display === "none"
          || (parent !== el && getComputedStyle(parent).display === "none")) continue;
      const disabled = option.matches(":disabled");
      const row = document.createElement("div");
      row.className = "o" + (group ? " g" : disabled ? " x" : "") + (parent !== el ? " i" : "");
      row.textContent = option.label || option.text || " ";
      row.setAttribute("role", group ? "presentation" : "option");
      if (disabled) row.setAttribute("aria-disabled", "true");
      l.append(row);
      if (group || disabled) continue;
      const index = rows.length;
      rows.push({row, option});
      row.addEventListener("mousemove", () => mark(index, false));
      row.addEventListener("mouseup", e => {
        if (e.isTrusted && !e.button && list?.host === host) pick(option);
      });
    }
    root.append(l);
    document.documentElement.append(host);
    host.popover = "manual";
    host.showPopover?.();
    list = {host, el, rows, at:-1, expanded:el.getAttribute("aria-expanded")};
    el.setAttribute("aria-expanded", "true");
    const below = innerHeight - box.bottom - 8;
    const above = box.top - 8;
    const height = Math.min(l.offsetHeight, 420);
    const up = below < height && above > below;
    const width = Math.max(0, innerWidth - 8);
    l.style.minWidth = Math.min(box.width, width) + "px";
    l.style.maxWidth = width + "px";
    l.style.maxHeight = Math.max(0, Math.min(height, up ? above : below)) + "px";
    l.style.left = Math.max(4, Math.min(box.left, innerWidth - l.offsetWidth - 4)) + "px";
    if (up) l.style.bottom = (innerHeight - box.top + 4) + "px";
    else l.style.top = (box.bottom + 4) + "px";
    mark(rows.findIndex(item => item.option.selected), true);
  };
  const mark = (i, show) => {
    if (!list) return;
    const old = list.rows[list.at]?.row;
    old?.classList.remove("n");
    old?.setAttribute("aria-selected", "false");
    list.at = i;
    const row = list.rows[i]?.row;
    row?.classList.add("n");
    row?.setAttribute("aria-selected", "true");
    if (show) row?.scrollIntoView({block:"nearest"});
  };
  const pick = option => {
    const {el} = list;
    shut();
    if (option.selected || !el.isConnected || option.closest("select") !== el
        || option.matches(":disabled") || el.matches(":disabled")) return;
    option.selected = true;
    for (const type of ["input", "change"]) el.dispatchEvent(new Event(type, {bubbles:true}));
  };
  const single = e => {
    const el = e.composedPath()[0]?.closest?.("select");
    return el instanceof HTMLSelectElement && !el.multiple && el.size < 2 && !el.matches(":disabled") ? el : null;
  };
  addEventListener("mousedown", e => {
    if (!e.isTrusted || e.defaultPrevented) return;
    if (list && e.composedPath().includes(list.host)) return e.preventDefault();
    const el = single(e), was = list?.el;
    shut();
    if (!el || e.button) return;
    e.preventDefault();
    el.focus();
    if (el !== was) drop(el);
  }, true);
  addEventListener("keydown", e => {
    if (!e.isTrusted || e.defaultPrevented || e.metaKey || e.ctrlKey || e.isComposing) return;
    const el = single(e);
    if (list && list.el !== el) shut();
    if (!list) {
      if (el && [" ", "Enter", "ArrowDown", "ArrowUp"].includes(e.key)) {
        e.preventDefault();
        drop(el);
      }
      return;
    }
    const {rows, at} = list;
    const step = {ArrowDown:1, ArrowUp:-1}[e.key];
    if (step) mark(Math.max(0, Math.min(rows.length - 1, at + step)), true);
    else if (e.key === "Enter" || e.key === " ") rows[at] ? pick(rows[at].option) : shut();
    else if (e.key === "Escape" || e.key === "Tab") shut();
    else if (e.key.length === 1) {
      for (let n = 1; n <= rows.length; n++) {
        const i = (at + n) % rows.length;
        if (rows[i].row.textContent.trim().toLowerCase().startsWith(e.key.toLowerCase())) {
          mark(i, true);
          break;
        }
      }
    }
    if (e.key !== "Tab") {
      e.preventDefault();
      e.stopPropagation();
    }
  }, true);
  for (const type of ["resize", "blur", "pagehide"]) addEventListener(type, shut);
  addEventListener("focusout", e => { if (list && e.composedPath().includes(list.el)) shut(); }, true);
  addEventListener("scroll", e => { if (list && e.target !== list.host) shut(); }, {capture:true, passive:true});
})();
