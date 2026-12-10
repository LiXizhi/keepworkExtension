import type { PetSpeechProgress } from "./petNarration";

// Playback uses plain text. Index the rendered text nodes so Markdown
// formatting and line wrapping do not affect the position we scroll to.
export function indexReplyText(element: HTMLElement) {
  const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
  const positions: { node: Text; offset: number }[] = [];
  let text = "";
  for (let node = walker.nextNode() as Text | null; node; node = walker.nextNode() as Text | null) {
    for (const match of node.data.matchAll(/\S/gu)) {
      text += match[0];
      for (let unit = 0; unit < match[0].length; unit++) positions.push({ node, offset: match.index });
    }
  }
  let previous: PetSpeechProgress | undefined;
  let previousIndex = -1;
  return (progress: PetSpeechProgress) => {
    if (previous && progress.offset < previous.offset) return;
    const phrase = progress.text.replace(/\s/g, "");
    if (!phrase) return;
    const expected = previous
      ? previousIndex + progress.offset - previous.offset
      : progress.offset;
    const minimum = previous ? previousIndex + Number(progress.offset > previous.offset) : 0;
    let index = -1;
    // Local speech may omit Markdown code, URLs or media in the middle of
    // a chunk. Match a shorter prefix when the complete phrase is absent.
    for (const length of new Set([phrase.length, Math.min(phrase.length, 24), Math.min(phrase.length, 8)])) {
      const anchor = phrase.slice(0, length);
      for (let candidate = text.indexOf(anchor, minimum); candidate >= 0; candidate = text.indexOf(anchor, candidate + 1)) {
        if (index < 0 || Math.abs(candidate - expected) < Math.abs(index - expected)) index = candidate;
      }
      if (index >= 0) break;
    }
    if (index < 0) return;
    previous = progress;
    previousIndex = index;
    const { node, offset } = positions[index];
    const width = node.data.codePointAt(offset)! > 0xffff ? 2 : 1;
    const range = document.createRange();
    range.setStart(node, offset);
    range.setEnd(node, offset + width);
    const line = range.getBoundingClientRect();
    const top = element.getBoundingClientRect().top + element.clientTop;
    const bottom = top + element.clientHeight;
    if (line.top < top || line.bottom > bottom) element.scrollTop += line.top - top - 8;
  };
}
