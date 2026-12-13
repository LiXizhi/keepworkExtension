import { startPetNarration, type PetSpeechProgress } from "./petNarration";

// One text node keeps measurement independent of the original Markdown layout.
// Boundaries are UTF-16 offsets. Some voices report only phrase starts, others
// report no positions. Between reports estimate the reading pace within the phrase.
export function createReplyCaption(line: HTMLElement) {
  let key = "";
  let text = "";
  let cursor = 0;
  let limit = 0;
  let boundary = -1;
  let timer = 0;
  let paused = false;
  let cue: ReturnType<typeof startPetNarration> = null;

  function stopCue() {
    cue?.cancel();
    cue = null;
    paused = false;
  }

  function scroll() {
    const node = line.firstChild;
    if (!node || !line.clientWidth || line.scrollWidth <= line.clientWidth) return;
    const range = document.createRange();
    range.setStart(node, Math.min(cursor, text.length));
    range.collapse(true);
    const x = range.getBoundingClientRect().left - line.getBoundingClientRect().left;
    // Keep a little preceding context. Let short answers stay completely still.
    if (x < 0 || x > line.clientWidth * 0.55) line.scrollLeft += x - line.clientWidth * 0.25;
  }

  function schedule() {
    if (timer || paused || cursor >= limit || !line.clientWidth || line.scrollWidth <= line.clientWidth) return;
    const code = text.codePointAt(cursor);
    if (code === undefined) return;
    timer = window.setTimeout(() => {
      timer = 0;
      cursor += code > 0xffff ? 2 : 1;
      scroll();
      schedule();
    }, code <= 127 ? 75 : 215);
  }

  function render(owner: string, content: string, isPaused: boolean, progress?: PetSpeechProgress | null) {
    if (key !== owner) {
      stopCue();
      window.clearTimeout(timer);
      key = owner;
      timer = cursor = 0;
      limit = content.length;
      boundary = -1;
      line.scrollLeft = 0;
    }
    const changed = text !== content;
    if (changed) {
      text = content;
      limit = text.length;
    }
    if (paused !== isPaused) {
      if (isPaused) {
        paused = true;
        window.clearTimeout(timer);
        timer = 0;
        cue = startPetNarration("暂停中", () => { cue = null; });
      } else stopCue();
    }
    const visible = paused ? "暂停中" : text;
    if (line.textContent !== visible) line.textContent = visible;
    if (paused || !text) return;
    if (progress?.text && Number.isSafeInteger(progress.offset) && progress.offset >= 0 &&
        (progress.offset > boundary || (progress.offset === boundary && changed))) {
      // Markdown stripping and sentence joins can change whitespace. Locate
      // the nearest occurrence when the supplied offset is not an exact match.
      const phrase = progress.text.replace(/\s/g, " ");
      const anchor = phrase.slice(0, 16);
      const before = text.lastIndexOf(anchor, progress.offset);
      const after = text.indexOf(anchor, progress.offset);
      const match = before < 0 || (after >= 0 && after - progress.offset < progress.offset - before) ? after : before;
      if (match >= 0) {
        if (progress.offset > boundary) {
          window.clearTimeout(timer);
          timer = 0;
          cursor = match;
        }
        boundary = progress.offset;
        // The bridge caps a phrase at 256 characters, even for longer utterances.
        limit = phrase.length >= 256 ? text.length : Math.min(text.length, match + phrase.length);
      }
    }
    scroll();
    schedule();
  }
  return { render, stopCue };
}
