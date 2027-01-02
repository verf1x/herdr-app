// Route text from a local page's copy button to the visible preview.
// The isolated world and window check the gesture and focus independently.
(() => {
  const board = navigator.clipboard;
  if (!board || window !== top) return;
  board.writeText = async text => {
    const value = String(text);
    if (!navigator.userActivation?.isActive || value.length > 1048576) {
      throw new DOMException("Clipboard write requires a user action", "NotAllowedError");
    }
    dispatchEvent(new CustomEvent("herdr-write-text", {detail:value}));
  };
})();
