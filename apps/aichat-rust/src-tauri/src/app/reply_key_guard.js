(() => {
  if (window !== window.top || window.__aichatReplyKeyGuard) return;
  Object.defineProperty(window, "__aichatReplyKeyGuard", { value: true });
  let offer = null;
  const held = new Set();
  window.addEventListener("aichat:narration-key-offer", event => { offer = event.detail; });
  window.addEventListener("keydown", event => {
    if (!event.isTrusted || event.key !== "Enter" || !document.hasFocus()) return;
    const code = event.code || "Enter";
    if (!held.has(code)) {
      if (!offer || event.repeat || event.isComposing || event.keyCode === 229 || event.shiftKey ||
          event.ctrlKey || event.altKey || event.metaKey || typeof window.__TAURI_INTERNALS__?.invoke !== "function") return;
      held.add(code);
      void window.__TAURI_INTERNALS__.invoke("desktop_pet_action", {
        name: "reply-narration-enter", args: { ...offer, eventMs: Math.round(performance.timeOrigin + event.timeStamp) },
      }).catch(() => {});
    }
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
  window.addEventListener("keyup", event => {
    if (event.key !== "Enter" || !held.delete(event.code || "Enter")) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
  window.addEventListener("blur", () => held.clear());
})();
