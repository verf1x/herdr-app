// Runs only in the isolated preview world. No callback is exported into
// the document's JavaScript environment. The Rust side checks gestures.
(() => {
  if (top !== self || location.protocol !== "https:") return;
  const post = globalThis.herdrPreviewEvent;
  delete globalThis.herdrPreviewEvent;
  const emit = payload => post(JSON.stringify(payload));
  addEventListener("DOMContentLoaded", () => {
    const title = () => emit({title: document.title.slice(0, 2048)});
    title();
    new MutationObserver(title).observe(document.head ?? document, {subtree:true, childList:true, characterData:true});
    requestAnimationFrame(() => requestAnimationFrame(() => emit({painted:true})));
  }, {once:true});
  addEventListener("loadedmetadata", ({target}) => {
    if (target instanceof HTMLVideoElement) emit({movie:[target.videoWidth, target.videoHeight]});
  }, true);
  addEventListener("error", ({target}) => {
    if (target instanceof HTMLVideoElement) emit({failed:true});
  }, true);
  // Links to anchors on this document still scroll with browser semantics.
  addEventListener("click", e => {
    if (e.button || e.defaultPrevented || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const a = e.composedPath().find(n => n instanceof HTMLAnchorElement && n.href);
    if (!a || !/^(?:https?|mailto|tel):$/.test(a.protocol)) return;
    if (a.hasAttribute("download") && a.origin === location.origin) {
      e.preventDefault();
      if (a.href.length < 32768) emit({download:a.href, suggested:a.download.slice(0,255)});
    } else if (a.href.split("#")[0] !== location.href.split("#")[0] || a.target === "_blank") {
      e.preventDefault();
      if (a.href.length < 32768) emit({link:a.href});
    }
  });
  const selected = () => {
    const el = document.activeElement;
    if (el instanceof HTMLInputElement && el.type === "password") return "";
    if ((el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement) && el.selectionStart != null) {
      return el.value.slice(el.selectionStart,el.selectionEnd);
    }
    return String(getSelection());
  };
  addEventListener("herdr-write-text", e => {
    if (navigator.userActivation.isActive && typeof e.detail === "string" && e.detail.length <= 1048576) {
      emit({copied:e.detail});
    }
  });
  const copied = e => {
    const text = selected().slice(0,1048576);
    queueMicrotask(() => {
      const own = e.clipboardData?.getData("text/plain");
      if (own || text) emit({copied:(own || text).slice(0,1048576)});
    });
  };
  for (const type of ["copy","cut"]) addEventListener(type, copied);
  let cursor = "";
  addEventListener("mousemove", e => {
    const el = e.composedPath()[0];
    if (!(el instanceof Element)) return;
    const css = getComputedStyle(el).cursor;
    const now = css !== "auto" ? css.split(",").pop().trim() :
      el.isContentEditable || el.matches("textarea,input:not([type]),input[type=text]") ? "text" : "default";
    if (cursor !== now) emit({cursor:cursor=now});
  }, {capture:true, passive:true});

  // Reuse the native context-menu adapter inside this isolated scope.
  const webkit = {messageHandlers:{filePress:{postMessage:value => {
    if (Array.isArray(value)) emit({menu:value});
  }}}};
  // CONTEXT_MENU
})();
