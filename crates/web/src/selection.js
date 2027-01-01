// Input adapter for WKContentWorld.defaultClientWorld. The page has no
// message handler. Its own controls can consume a click before this listener.
// Local download semantics follow KirillSachkov/herdr-kit@0fe9b6676509f299e2064c234807dfd3fac2f44e
// (src/page.js, MIT, see licenses/herdr-kit-MIT.txt).
function linkPress(event) {
    if (!event.isTrusted || event.defaultPrevented) return;
    const link = event.composedPath().find(node => node instanceof HTMLAnchorElement && node.href);
    if (!link || /^(blob|data|about|javascript|view-source):/i.test(link.protocol)) return;
    if (event.button === 1 || (event.button === 0 && (event.ctrlKey || event.metaKey || event.shiftKey))) {
        event.preventDefault();
        if (link.href.length <= 32768) {
            webkit.messageHandlers.filePress.postMessage([
                String(event.clientX / innerWidth), String(event.clientY / innerHeight),
                "", link.href, "", "", "", ""
            ]);
        }
    } else if (event.button === 0 && link.hasAttribute("download") && link.protocol === "file:") {
        event.preventDefault();
        if (link.href.length + link.download.length < 32768) {
            webkit.messageHandlers.filePress.postMessage(link.href + "\n" + link.download);
        }
    }
}
addEventListener("click", linkPress);
addEventListener("auxclick", linkPress);

// Remember the image the compositor presented. A player can already be
// reporting a time between frames, or the end of the last one.
const shown = new WeakMap();
// A paused seek can still deliver a callback queued before the seek.
// The selected time wins until the compositor catches up or playback resumes.
const seeking = new WeakSet();
const tracking = new WeakSet();
addEventListener("seeking", ({target}) => {
    shown.delete(target);
    seeking.add(target);
}, true);
addEventListener("playing", ({target}) => seeking.delete(target), true);
addEventListener("loadedmetadata", ({target}) => {
    if (!(target instanceof HTMLVideoElement) || !target.requestVideoFrameCallback) return;
    shown.delete(target);
    if (tracking.has(target)) return;
    tracking.add(target);
    function remember(_, info) {
        if (!seeking.has(target) || !target.paused || Math.abs(target.currentTime - info.mediaTime) < 0.001) {
            shown.set(target, info.mediaTime);
            seeking.delete(target);
        }
        target.requestVideoFrameCallback(remember);
    }
    target.requestVideoFrameCallback(remember);
}, true);

addEventListener("contextmenu", event => {
    if (!event.isTrusted || event.defaultPrevented) return;
    const elements = event.composedPath();
    // Native edit controls have their own spelling, paste and undo menus.
    if (elements.some(n => n instanceof HTMLInputElement || n instanceof HTMLTextAreaElement || n.isContentEditable)) return;
    event.preventDefault();
    const link = elements.find(node => node instanceof HTMLAnchorElement);
    const media = elements.find(node => node instanceof HTMLImageElement || node instanceof HTMLMediaElement);
    const address = media?.currentSrc || media?.src || "";
    const image = media instanceof HTMLImageElement;
    const frame = media instanceof HTMLVideoElement && media.videoWidth ? shown.get(media) ?? media.currentTime : undefined;
    const src = /^(file|https?):/i.test(address) ? address : "";
    let pixels = "";
    // Use the pixels already loaded by this page. Never fetch the URL again.
    if (image && !src.startsWith("file:") && media.naturalWidth * media.naturalHeight <= 16000000) {
        try {
            const canvas = document.createElement("canvas");
            canvas.width = media.naturalWidth;
            canvas.height = media.naturalHeight;
            canvas.getContext("2d").drawImage(media, 0, 0);
            const png = canvas.toDataURL("image/png");
            if (png.startsWith("data:image/png;base64,") && png.length <= 33554432) pixels = png.slice(22);
        } catch { /* An image from another origin may allow only the address. */ }
    }
    const href = link?.href || "";
    webkit.messageHandlers.filePress.postMessage([
        String(event.clientX / innerWidth), String(event.clientY / innerHeight),
        String(getSelection()).trim().slice(0, 1048576), href.length <= 32768 ? href : "",
        src.length <= 32768 ? src : "", image ? "image" : "",
        Number.isFinite(frame) ? String(frame) : "", pixels
    ]);
});
