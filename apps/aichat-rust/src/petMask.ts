// Match CSS percentage background-size and background-position. Cache the
// decoded sheet across mood changes and the packed frame across drag events.
export function createPetMask(changed: () => void) {
  let sheet: HTMLImageElement | undefined;
  let source = "";
  let failed = false;
  let frame = "";
  let result: { side: number; mask: string } | undefined;
  return (art: HTMLElement, side: number) => {
    if (typeof Image === "undefined" || side < 1 || side > 1024) return;
    const css = getComputedStyle(art);
    const url = css.backgroundImage.match(/^url\(["']?(.*?)["']?\)$/)?.[1] || "";
    if (source !== url) {
      source = url;
      failed = false;
      frame = "";
      result = undefined;
      sheet = undefined;
      if (!url) return;
      const image = sheet = new Image();
      if (/^https?:/.test(url)) image.crossOrigin = "anonymous";
      image.onload = () => { if (sheet === image) changed(); };
      image.onerror = () => {
        if (sheet === image) {
          failed = true;
          changed();
        }
      };
      image.src = url;
    }
    if (!sheet || failed) return;
    // Nothing is clickable until the frame is decoded.
    if (!sheet.naturalWidth || !sheet.naturalHeight) return { side: 1, mask: "AA==" };
    const key = [side, css.backgroundSize, css.backgroundPosition].join("/");
    if (frame === key) return result;
    frame = key;
    result = undefined;
    const [w, h] = css.backgroundSize.split(" ").map(parseFloat);
    const [x, y] = css.backgroundPosition.split(" ").map(parseFloat);
    const width = sheet.naturalWidth * 100 / w;
    const height = sheet.naturalHeight * 100 / h;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = side;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    try {
      ctx.drawImage(sheet, Math.round((sheet.naturalWidth - width) * x / 100),
        Math.round((sheet.naturalHeight - height) * y / 100), width, height, 0, 0, side, side);
      const rgba = ctx.getImageData(0, 0, side, side).data;
      const bits = new Uint8Array(Math.ceil(side * side / 8));
      for (let i = 0; i < side * side; i++) {
        if (rgba[i * 4 + 3] >= 8) bits[i >> 3] |= 1 << (i & 7);
      }
      let binary = "";
      for (const byte of bits) binary += String.fromCharCode(byte);
      result = { side, mask: btoa(binary) };
    } catch {
      // Older pages may only supply a cross-origin URL without canvas access.
    }
    return result;
  };
}
