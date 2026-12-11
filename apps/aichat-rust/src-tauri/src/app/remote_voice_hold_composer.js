// Bind a hold to the focused composer before audio recognition begins.
((enabled, context) => {
  const key = "__keepworkRemoteHoldV1";
  window[key]?.cancel();
  delete window[key];
  if (!enabled || window !== window.top || !document.hasFocus()) return;
  const editor = document.activeElement;
  const button = editor?.id === "chatInput" ? document.getElementById("chatSendBtn") :
    editor?.closest(".persona-composer")?.querySelector('button[type="submit"]') ||
    editor?.closest(".remote-composer")?.querySelector(".remote-send");
  if (!button) return;
  const original = editor.value ?? editor.textContent;
  const events = new AbortController();
  const cancel = () => events.abort();
  let claimed = false;
  for (const event of ["aichat:composer-session-change", "aichat:auth-changed", "aichat:composer-submit"]) {
    document.addEventListener(event, cancel, { signal: events.signal });
  }
  editor.addEventListener("blur", cancel, { signal: events.signal });
  editor.addEventListener("input", cancel, { signal: events.signal });
  window[key] = {
    cancel,
    claim(target, currentContext) {
      if (claimed || events.signal.aborted || target !== editor || currentContext !== context ||
          (editor.value ?? editor.textContent) !== original) return false;
      claimed = true;
      editor.removeEventListener("input", cancel);
      return true;
    },
    submit(presentOnPet) {
      if (!claimed || events.signal.aborted || document.activeElement !== editor || !document.hasFocus() ||
          !button.isConnected || !button.getClientRects().length || getComputedStyle(button).visibility !== "visible" ||
          button.matches(':disabled, .is-sending, [aria-disabled="true"]') ||
          button.closest('[hidden], [inert], [aria-hidden="true"]')) return false;
      cancel();
      if (presentOnPet && editor.id === "chatInput" &&
          !document.dispatchEvent(new CustomEvent("aichat:remote-voice-main-send", {
            cancelable: true, detail: { context, text: editor.value },
          }))) return true;
      button.click();
      return true;
    },
  };
})
