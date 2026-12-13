/** Serialize TV / Back so queued presses observe the previous clear or collapse.
 * The host checks native visibility. WebView2 occlusion alone is not a hide.
 * Recheck the conversation and prompts whenever queued work resumes. */
export function installPetBack(
  draft: HTMLTextAreaElement,
  availableContext: () => string | undefined,
  handle: (context: string, current: () => boolean, tvEcho: boolean) => Promise<void>,
  heldTV?: (eventMs: number) => Promise<boolean>,
) {
  // The Chinese IME can report Process/229 and commit one or more middle dots.
  // Keep the first make time, even when Windows auto-repeats the key.
  let candidate: { context: string; at: number; key: string } | undefined;
  draft.addEventListener("keydown", event => {
    const context = availableContext();
    const tvCode = event.code === "Backquote" || event.code === "Comma" || event.key === "·";
    if (event.isTrusted && tvCode && event.repeat && candidate?.context === context) return;
    candidate = event.isTrusted && tvCode && context && !draft.value
      ? { context, at: performance.timeOrigin + event.timeStamp, key: event.key } : undefined;
  });
  draft.addEventListener("beforeinput", event => {
    if (!event.isTrusted || (event.inputType !== "insertText" && event.inputType !== "insertCompositionText")) {
      candidate = undefined;
      return;
    }
    const context = availableContext();
    if (!context || draft.value || !event.data || !/^·+$/.test(event.data)) return;
    const at = performance.timeOrigin + event.timeStamp;
    if (candidate?.context !== context || Math.abs(at - candidate.at) > 1000) {
      candidate = { context, at, key: "·" };
    }
  });
  // A long hold has no Back action. Remove its dots while the selected remote
  // is still down, without interpreting a typed middle dot as navigation.
  draft.addEventListener("input", event => {
    const before = candidate;
    if (!heldTV || !event.isTrusted || !before || !/^·+$/.test(draft.value)) return;
    void heldTV(Math.round(before.at)).then(held => {
      if (!held || candidate !== before || before.context !== availableContext() ||
          draft.disabled || !/^·+$/.test(draft.value)) return;
      draft.value = "";
      draft.dispatchEvent(new Event("input", { bubbles: true }));
    }).catch(() => {});
  });
  let pending = Promise.resolve();
  window.addEventListener("aichat:remote-back", event => {
    const { context, tvMakeMs } = (event as CustomEvent<{ context: string; tvMakeMs?: number }>).detail ?? {};
    if (!context || context !== availableContext()) return;
    const before = candidate;
    candidate = undefined;
    const received = performance.now();
    const current = () => performance.now() - received < 1000 && context === availableContext();
    event.preventDefault();
    pending = pending.then(() => {
      if (!current()) return;
      const text = draft.value;
      // Blank and dot-only drafts count as empty even without IME timing.
      // Other punctuation must match this TV press to count as an echo.
      const tvEcho = /^(?:[\s·…]|\.\.\.)+$/.test(text) ||
        (before?.context === context && typeof tvMakeMs === "number" &&
          Math.abs(before.at - tvMakeMs) <= 32 && text.length === 1 &&
          (text === before.key || text === "," || text === "，"));
      return handle(context, current, tvEcho);
    });
  });
}
