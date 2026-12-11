import type { RemoteMotion } from "./bumi-control-types";

const blocks = {
  forward: "前进", backward: "后退", turnLeft: "左转", turnRight: "右转", wait: "等待",
} as const;
type Block = keyof typeof blocks;
type Motion = Exclude<Block, "wait"> & RemoteMotion;
const maxBlocks = 16;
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
  let program: Block[] = [];
  let running: AbortController | undefined;
  let active = -1;
  let physicalStep: number | undefined;
  let connection: number | undefined;
  let runEpoch: number | undefined;
  let cancelMessage = "";
  let dragged: { block: Block } | { index: number } | undefined;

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
    sequence.children[to]?.querySelector<HTMLButtonElement>("button")?.focus();
  }

  function save() {
    try { localStorage.setItem(storageKey, JSON.stringify({ program, repeat: repeat.valueAsNumber })); }
    catch { /* Storage may be unavailable in a restricted webview. */ }
    render();
  }

  function render() {
    controls.disabled = Boolean(running);
    run.disabled = Boolean(running) || !host.ready() || !program.length || !repeat.validity.valid ||
      (target.value === "twin" && connection === undefined);
    stop.disabled = !running || running.signal.aborted;
    empty.hidden = program.length > 0;
    for (const item of palette.querySelectorAll("button")) item.disabled = program.length >= maxBlocks;
    sequence.replaceChildren(...program.map((block, index) => {
      const row = document.createElement("li");
      row.dataset.block = block;
      row.draggable = !running;
      if (active === index) row.setAttribute("aria-current", "step");
      const label = document.createElement("span");
      label.textContent = blocks[block];
      const earlier = button("↑", () => move(index, index - 1), "上移" + blocks[block]);
      const later = button("↓", () => move(index, index + 1), "下移" + blocks[block]);
      const remove = button("×", () => { program.splice(index, 1); save(); }, "移除" + blocks[block]);
      earlier.disabled = Boolean(running) || index === 0;
      later.disabled = Boolean(running) || index === program.length - 1;
      remove.disabled = Boolean(running);
      row.append(label, earlier, later, remove);
      row.addEventListener("dragstart", event => startDrag(event, { index }));
      return row;
    }));
  }

  function startDrag(event: DragEvent, item: NonNullable<typeof dragged>) {
    if (running || !event.dataTransfer) { event.preventDefault(); return; }
    dragged = item;
    event.dataTransfer.setData("text/plain", "Bumi");
  }

  for (const [block, label] of Object.entries(blocks) as [Block, string][]) {
    const item = button(label, () => add(block));
    item.dataset.block = block;
    item.draggable = true;
    item.addEventListener("dragstart", event => startDrag(event, { block }));
    palette.append(item);
  }
  document.addEventListener("dragend", () => { dragged = undefined; });
  const script = sequence.parentElement!;
  script.addEventListener("dragover", event => { if (dragged && !running) event.preventDefault(); });
  script.addEventListener("drop", event => {
    if (!dragged || running) return;
    event.preventDefault();
    const row = (event.target as Element).closest("li");
    const at = row ? Array.from(sequence.children).indexOf(row) : program.length;
    if ("block" in dragged) add(dragged.block, at);
    else move(dragged.index, Math.min(at, program.length - 1));
    dragged = undefined;
  });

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
      const timer = window.setTimeout(done, 400);
      signal.addEventListener("abort", done, { once: true });
    });
  }

  run.addEventListener("click", async event => {
    if (!event.isTrusted || run.disabled || running || !repeat.reportValidity()) return;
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
      for (let pass = 0; pass < times && !signal.aborted; pass++) {
        for (const [index, block] of program.entries()) {
          if (signal.aborted) break;
          active = index;
          render();
          if (block === "wait") {
            await delay(signal);
          } else if (runEpoch !== undefined) {
            physicalStep = host.nextStep();
            await host.physical(physicalStep, block, runEpoch);
            physicalStep = undefined;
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
    if (!show) cancel();
    panel.hidden = !show;
    open.setAttribute("aria-expanded", String(show));
    (show ? close : open).focus();
  }

  open.addEventListener("click", () => toggle(panel.hidden));
  close.addEventListener("click", () => toggle(false));
  stop.addEventListener("click", () => cancel());
  repeat.addEventListener("input", save);
  target.addEventListener("change", render);
  panel.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      event.stopPropagation();
      if (running) cancel();
      else toggle(false);
    }
    if (event.code === "KeyB") event.stopPropagation();
  });
  device.textContent = "真机未连接";
  render();

  return {
    cancel,
    render,
    get running() { return Boolean(running); },
    get virtualRun() { return Boolean(running) && runEpoch === undefined; },
    connection(epoch?: number, name?: string | null) {
      const label = epoch === undefined ? "真机未连接" : "真机已连接 · " + (name || "Bumi");
      if (epoch === connection && device.textContent === label) return;
      connection = epoch;
      if (runEpoch !== undefined && epoch !== runEpoch) cancel("真机已断开或切换，积木已停止。");
      twin.disabled = epoch === undefined;
      device.textContent = label;
      render();
    },
  };
}
