/** Serialize TV / Back so a second press observes the first draft clear.
 * The host checks native visibility. WebView2 occlusion alone is not a hide.
 * Recheck the conversation and prompts whenever queued work resumes. */
export function installPetBack(
  availableContext: () => string | undefined,
  handle: (context: string, current: () => boolean) => Promise<void>,
) {
  let pending = Promise.resolve();
  window.addEventListener("aichat:remote-back", event => {
    const context = (event as CustomEvent<{ context: string }>).detail?.context;
    if (!context || context !== availableContext()) return;
    const received = performance.now();
    const current = () => performance.now() - received < 1000 && context === availableContext();
    event.preventDefault();
    pending = pending.then(() => current() ? handle(context, current) : undefined);
  });
}
