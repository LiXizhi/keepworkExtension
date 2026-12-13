import type { RemoteMotion } from "./bumi-control-types";

const blocks = {
  forward: "前进", backward: "后退", turnLeft: "左转", turnRight: "右转", wait: "等待",
} as const;
const blockIcons = { forward: "↑", backward: "↓", turnLeft: "↶", turnRight: "↷", wait: "◷" } as const;
type Block = keyof typeof blocks;
type Motion = Exclude<Block, "wait"> & RemoteMotion;
type DraggedBlock = { block: Block } | { index: number };
interface BlockDrag {
  item: DraggedBlock;
  block: Block;
  pointerId: number;
  startX: number;
  startY: number;
  preview?: HTMLElement;
}
const maxBlocks = 16;
const blockDurationMs = 400;
const storageKey = "keepwork.bumi-classroom.blocks.v1";

export function bindClassroomBlocks(host: {
  ready: () => boolean;
  prepare: () => Promise<unknown>;
  changed: () => void;
  virtual: (motion: Motion | null) => void;
  physical: (step: number, motion: Motion | null, epoch?: number) => Promise<void>;
  nextStep: () => number;
}) {
  const panel = document.getElementById("block-editor")!;
  const open = document.querySelector<HTMLButtonElement>("#blocks-open")!;
  const close = document.querySelector<HTMLButtonElement>("#blocks-close")!;
  const palette = document.getElementById("blocks-palette")!;
  const categoryTitle = document.getElementById("blocks-category")!;
  const motionCategory = document.getElementById("blocks-motion")!;
  const flowCategory = document.getElementById("blocks-flow")!;
  const sequence = document.getElementById("blocks-sequence")!;
  const empty = document.getElementById("blocks-empty")!;
  const controls = document.querySelector<HTMLFieldSetElement>("#blocks-controls")!;
  const repeat = document.querySelector<HTMLInputElement>("#blocks-repeat")!;
  const target = document.querySelector<HTMLSelectElement>("#blocks-target")!;
  const twin = target.options[1]!;
  const run = document.querySelector<HTMLButtonElement>("#blocks-run")!;
  const stop = document.querySelector<HTMLButtonElement>("#blocks-stop")!;
  const status = document.getElementById("blocks-status")!;
  const device = document.getElementById("blocks-device")!;
  const safetyToast = document.getElementById("blocks-safety-toast")!;
  let safetyTimer: number | undefined;
  let program: Block[] = [];
  let running: AbortController | undefined;
  let active = -1;
  let physicalStep: number | undefined;
  let connection: number | undefined;
  let runEpoch: number | undefined;
  let cancelMessage = "";
  let dropMarker: HTMLElement | undefined;
  let drag: BlockDrag | undefined;
  let suppressPointerClick = false;

  function isBlock(value: unknown): value is Block {
    return typeof value === "string" && Object.prototype.hasOwnProperty.call(blocks, value);
  }

  try {
    const saved = JSON.parse(localStorage.getItem(storageKey) ?? "null");
    if (Array.isArray(saved?.program)) program = saved.program.filter(isBlock).slice(0, maxBlocks);
    if (Number.isInteger(saved?.repeat) && saved.repeat >= 1 && saved.repeat <= 5) repeat.value = saved.repeat;
  } catch { /* The editor also works without local storage. */ }

  function button(label: string, action: () => void, title = label) {
    const item = document.createElement("button");
    item.type = "button";
    item.textContent = label;
    item.title = title;
    item.setAttribute("aria-label", title);
    item.addEventListener("click", action);
    return item;
  }

  function add(block: Block, at = program.length) {
    if (running || program.length >= maxBlocks) return;
    program.splice(at, 0, block);
    save();
  }

  function move(from: number, to: number) {
    if (running || from === to || to < 0 || to >= program.length) return;
    const [block] = program.splice(from, 1);
    program.splice(to, 0, block!);
    save();
    sequence.children[to]?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }

  function save() {
    try { localStorage.setItem(storageKey, JSON.stringify({ program, repeat: repeat.valueAsNumber })); }
    catch { /* Storage may be unavailable in a restricted webview. */ }
    render();
  }

  function decorate(item: HTMLElement, block: Block) {
    item.className = "block-piece";
    item.dataset.block = block;
    const label = document.createElement("span");
    label.textContent = blockIcons[block] + " " + blocks[block];
    const duration = document.createElement("span");
    duration.className = "block-duration";
    duration.textContent = blockDurationMs / 1000 + " 秒";
    item.replaceChildren(label, duration);
  }

  function selectCategory(next: "motion" | "flow") {
    categoryTitle.textContent = next === "motion" ? "运动" : "控制";
    motionCategory.setAttribute("aria-pressed", String(next === "motion"));
    flowCategory.setAttribute("aria-pressed", String(next === "flow"));
    for (const item of palette.querySelectorAll<HTMLButtonElement>("button")) {
      item.hidden = item.dataset.category !== next;
    }
  }

  function render() {
    controls.disabled = repeat.disabled = Boolean(running);
    run.disabled = Boolean(running) || !host.ready() || !program.length || !repeat.validity.valid ||
      (target.value === "twin" && connection === undefined);
    stop.disabled = !running || running.signal.aborted;
    empty.hidden = program.length > 0;
    for (const item of palette.querySelectorAll("button")) item.disabled = Boolean(running) || program.length >= maxBlocks;
    sequence.replaceChildren(...program.map((block, index) => {
      const row = document.createElement("li");
      row.dataset.block = block;
      if (active === index) row.setAttribute("aria-current", "step");
      const piece = document.createElement("div");
      decorate(piece, block);
      const tools = document.createElement("div");
      tools.className = "block-tools";
      const earlier = button("↑", () => move(index, index - 1), "上移" + blocks[block]);
      const later = button("↓", () => move(index, index + 1), "下移" + blocks[block]);
      const remove = button("×", () => { program.splice(index, 1); save(); }, "移除" + blocks[block]);
      earlier.disabled = Boolean(running) || index === 0;
      later.disabled = Boolean(running) || index === program.length - 1;
      remove.disabled = Boolean(running);
      tools.append(earlier, later, remove);
      row.append(piece, tools);
      piece.addEventListener("pointerdown", event => startDrag(event, { index }, block));
      return row;
    }));
  }

  function startDrag(event: PointerEvent, item: DraggedBlock, block: Block) {
    if (running || drag || !event.isPrimary || event.button !== 0) return;
    drag = { item, block, pointerId: event.pointerId, startX: event.clientX, startY: event.clientY };
  }

  for (const [block, label] of Object.entries(blocks) as [Block, string][]) {
    const item = button(label, () => add(block));
    decorate(item, block);
    item.dataset.category = block === "wait" ? "flow" : "motion";
    item.addEventListener("pointerdown", event => startDrag(event, { block }, block));
    palette.append(item);
  }
  motionCategory.addEventListener("click", () => selectCategory("motion"));
  flowCategory.addEventListener("click", () => selectCategory("flow"));
  selectCategory("motion");

  const script = sequence.parentElement!;
  function markDrop(marker?: HTMLElement) {
    if (dropMarker === marker) return;
    if (dropMarker) delete dropMarker.dataset.dropBefore;
    dropMarker = marker;
    if (marker) marker.dataset.dropBefore = "true";
  }

  function insertionPoint({ clientX, clientY }: PointerEvent): number | undefined {
    const { left, right, top, bottom } = script.getBoundingClientRect();
    if (clientX < left || clientX >= right || clientY < top || clientY >= bottom) return;
    const rows = Array.from(sequence.children);
    const next = rows.findIndex(row => {
      const rect = row.getBoundingClientRect();
      return clientY < rect.top + rect.height / 2;
    });
    return next === -1 ? rows.length : next;
  }

  function clearDrag() {
    if (!drag) return;
    const { preview, pointerId } = drag;
    drag = undefined;
    preview?.remove();
    markDrop();
    delete script.dataset.dragOver;
    if (preview && panel.hasPointerCapture(pointerId)) panel.releasePointerCapture(pointerId);
  }

  // The desktop webview can intercept native HTML drag-and-drop. Track the
  // pointer here so the editor handles mouse, pen and touch inside the page.
  document.addEventListener("pointerdown", event => {
    if (event.isPrimary) suppressPointerClick = false;
  }, true);
  panel.addEventListener("click", event => {
    if (!suppressPointerClick || !event.detail) return;
    event.preventDefault();
    event.stopImmediatePropagation();
  }, true);
  document.addEventListener("pointermove", event => {
    if (!drag || drag.pointerId !== event.pointerId) return;
    if (!drag.preview) {
      if (Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) < 6) return;
      panel.setPointerCapture(event.pointerId);
      drag.preview = document.createElement("div");
      decorate(drag.preview, drag.block);
      drag.preview.classList.add("block-drag-preview");
      drag.preview.setAttribute("aria-hidden", "true");
      panel.append(drag.preview);
      suppressPointerClick = true;
    }
    drag.preview.style.transform = `translate(${event.clientX + 10}px, ${event.clientY + 10}px)`;
    const at = insertionPoint(event);
    if (at === undefined || running) {
      markDrop();
      delete script.dataset.dragOver;
    } else {
      script.dataset.dragOver = "true";
      markDrop(at === program.length ? (program.length ? sequence : empty) : sequence.children[at] as HTMLElement);
    }
  });
  document.addEventListener("pointerup", event => {
    if (!drag || drag.pointerId !== event.pointerId) return;
    const { item, preview } = drag;
    const at = preview ? insertionPoint(event) : undefined;
    clearDrag();
    if (at === undefined || running) return;
    if ("block" in item) add(item.block, at);
    else move(item.index, at - Number(at > item.index));
  });
  document.addEventListener("pointercancel", event => {
    if (drag?.pointerId === event.pointerId) clearDrag();
  });
  panel.addEventListener("lostpointercapture", event => {
    if (event.target === panel && drag?.pointerId === event.pointerId) clearDrag();
  });
  window.addEventListener("blur", clearDrag);

  function targetChanged() {
    const linked = target.value === "twin";
    document.documentElement.toggleAttribute("data-twin-mode", linked);
    window.clearTimeout(safetyTimer);
    safetyToast.hidden = !linked;
    if (linked) safetyTimer = window.setTimeout(() => { safetyToast.hidden = true; }, 7000);
    render();
  }

  function cancel(message = "积木已停止。") {
    if (!running || running.signal.aborted) return;
    cancelMessage = message;
    running.abort();
    host.virtual(null);
    if (physicalStep !== undefined) void host.physical(physicalStep, null).catch(() => {});
    stop.disabled = true;
  }

  function delay(signal: AbortSignal) {
    return new Promise<void>(resolve => {
      if (signal.aborted) { resolve(); return; }
      const done = () => {
        window.clearTimeout(timer);
        signal.removeEventListener("abort", done);
        resolve();
      };
      const timer = window.setTimeout(done, blockDurationMs);
      signal.addEventListener("abort", done, { once: true });
    });
  }

  run.addEventListener("click", async event => {
    if (!event.isTrusted || run.disabled || running || !repeat.reportValidity()) return;
    clearDrag();
    const controller = new AbortController();
    const { signal } = controller;
    const times = repeat.valueAsNumber;
    runEpoch = target.value === "twin" ? connection : undefined;
    running = controller;
    render();
    host.changed();
    status.textContent = "正在运行…";
    stop.focus();
    try {
      await host.prepare();
      let needsPause = false;
      for (let pass = 0; pass < times && !signal.aborted; pass++) {
        for (const [index, block] of program.entries()) {
          if (signal.aborted) break;
          // Leave a neutral interval between physical moves, including across
          // repeat boundaries. A wait block already provides that interval.
          if (needsPause && block !== "wait") {
            active = -1;
            render();
            status.textContent = "真机动作间隔…";
            await delay(signal);
            if (signal.aborted) break;
          }
          status.textContent = `正在运行 · 第 ${pass + 1}/${times} 轮 · ${blocks[block]}`;
          active = index;
          render();
          sequence.children[index]?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
          if (block === "wait") {
            await delay(signal);
            needsPause = false;
          } else if (runEpoch !== undefined) {
            physicalStep = host.nextStep();
            await host.physical(physicalStep, block, runEpoch);
            physicalStep = undefined;
            needsPause = true;
          } else {
            host.virtual(block);
            await delay(signal);
            host.virtual(null);
          }
        }
      }
      status.textContent = signal.aborted ? cancelMessage : "运行完成。";
    } catch (cause) {
      status.textContent = "运行已中止。" + (cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (runEpoch === undefined) host.virtual(null);
      running = undefined;
      physicalStep = runEpoch = undefined;
      active = -1;
      render();
      host.changed();
    }
  });

  function toggle(show: boolean) {
    if (!show) {
      clearDrag();
      cancel();
    }
    panel.hidden = !show;
    open.setAttribute("aria-expanded", String(show));
    (show ? close : open).focus();
  }

  open.addEventListener("click", () => toggle(panel.hidden));
  close.addEventListener("click", () => toggle(false));
  stop.addEventListener("click", () => cancel());
  repeat.addEventListener("input", save);
  target.addEventListener("change", targetChanged);
  panel.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      event.stopPropagation();
      if (drag) clearDrag();
      else if (running) cancel();
      else toggle(false);
    }
    if (event.code === "KeyB") event.stopPropagation();
  });
  device.textContent = "正在读取真机状态…";
  render();

  return {
    cancel,
    render,
    get isOpen() { return !panel.hidden; },
    get running() { return Boolean(running); },
    get virtualRun() { return Boolean(running) && runEpoch === undefined; },
    connection(epoch?: number, name?: string | null, connected: boolean | null = epoch !== undefined) {
      const label = connected === null ? "真机状态暂不可用" : !connected ? "真机未连接"
        : "真机已连接 · " + (name || "Bumi") + (epoch === undefined ? " · 暂不支持积木联动" : "");
      if (epoch === connection && device.textContent === label) return;
      const changedDevice = epoch !== connection;
      connection = epoch;
      if (runEpoch !== undefined && epoch !== runEpoch) cancel("真机已断开或切换，积木已停止。");
      twin.disabled = epoch === undefined;
      device.textContent = label;
      device.title = label;
      if (target.value === "twin" && (twin.disabled || changedDevice)) {
        target.value = "virtual";
        targetChanged();
      } else render();
    },
  };
}
