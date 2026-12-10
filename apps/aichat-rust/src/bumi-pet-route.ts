import { parseEmbodiedTask, type CountedWalk, type EmbodiedTask } from "./bumi-embodied";
import { commandSentence, isStopCommand, parseSpokenSteps } from "./bumi-voice-commands";

type PetRoute = { target: string } | { forwardStep: true } | { stop: true } | { forwardSteps: number };

export function parsePetBumiRoute(raw: string): PetRoute | undefined {
  if (raw.length > 120 || /[\r\n]/u.test(raw)) return;
  const sentence = /^(?:请\s*)?(?:小布米|布米|Bumi)[，,\s]*(.+)$/iu.exec(raw.trim())?.[1];
  if (!sentence) return;
  if (isStopCommand(sentence.trim().replace(/[。！!.]+$/u, ""))) return { stop: true };
  const { step, walk } = parseSpokenSteps(commandSentence(sentence));
  if (step === "forward") return { forwardStep: true };
  if (walk?.direction === "forward") return { forwardSteps: walk.count };
  if (!/^(?:走到|走去|前往).+(?:旁边|身旁|旁|附近|处)[。！!.]*$/u.test(sentence)) return;
  const task = parseEmbodiedTask(sentence);
  if (task?.mode === "approach" && !task.gesture && task.standOffM === undefined && task.forwardDistanceM === undefined) {
    return { target: task.target };
  }
}

export interface PetNavigation {
  id: string;
  current(): boolean;
  report(message: string, done?: boolean): void;
}

interface PetRouteControls {
  connection(): string | undefined;
  refresh(): Promise<unknown>;
  ready(): boolean;
  singleFrameEnabled(): boolean;
  canStart(): boolean;
  openCamera(owner?: symbol): Promise<void>;
  releaseCamera(owner: symbol): void;
  cameraReady(): boolean;
  start(task: EmbodiedTask | CountedWalk, connection: string, owner?: PetNavigation): Promise<void>;
  stop(id?: string): void;
  note(message: string): void;
  acknowledge(id: string): Promise<unknown>;
  status(id: string, message: string, done: boolean): Promise<unknown>;
}

export function bindPetBumiRoute(controls: PetRouteControls) {
  let active: { id?: string; cancel(reason: string): void } | undefined;
  const acknowledging = new Set<string>();
  const background = () => !!active?.id;
  const cancel = (reason = "已取消本次导航。") => {
    acknowledging.clear();
    active?.cancel(reason);
  };
  window.addEventListener("pagehide", () => cancel("控制页面已关闭。"));
  window.addEventListener("bumi:pet-route", async event => {
    const detail = (event as CustomEvent<{ target?: string; connection?: string; stop?: boolean; petRouteId?: string; forwardSteps?: number }>).detail;
    if (!detail) return;
    const { target, connection, petRouteId: id } = detail;
    if (detail.stop === true) {
      if (id) acknowledging.delete(id);
      if (!id || id === active?.id) controls.stop(id);
      return;
    }
    if (!connection) return;
    const count = detail.forwardSteps ?? 0;
    const task = target && !count ? { mode: "approach" as const, target }
      : id && Number.isInteger(count) && count >= 2 && count <= 10
        ? { direction: "forward" as const, count } : undefined;
    if (!task) return;
    if (id) {
      // Native binds this one-use grant to the conversation and original robot.
      if (acknowledging.has(id) || active?.id === id) return;
      acknowledging.add(id);
      try { await controls.acknowledge(id); } catch { acknowledging.delete(id); return; }
      if (!acknowledging.delete(id)) return;
      if (active?.id && active.id !== id) controls.stop(active.id);
    }
    let done = false;
    let started = false;
    const report = (message: string, terminal = false) => {
      if (done) return;
      done = terminal;
      controls.note(message);
      if (id) void controls.status(id, Array.from(message).slice(0, 500).join(""), terminal).catch(() => {});
    };
    if (!controls.singleFrameEnabled()) {
      report("已选择逐步观察。请打开 Bumi 控制台和摄像头，再执行行走指令。", true);
      return;
    }
    if (active) {
      report("请确认 Bumi 已连接并停稳，再重新发送行走口令。", true);
      return;
    }
    const cameraOwner = id ? Symbol() : undefined;
    const request = { id, cancel(reason: string) {
      if (active !== request) return;
      active = undefined;
      if (!started) report(reason, true);
      if (cameraOwner) controls.releaseCamera(cameraOwner);
    } };
    active = request;
    const current = () => active === request && connection === controls.connection() && (!!id || !document.hidden);
    const deadline = Date.now() + 8000;
    const waitFor = async (ready: () => boolean) => {
      while (current() && !ready() && Date.now() < deadline) {
        await new Promise(resolve => window.setTimeout(resolve, 50));
      }
      return current() && ready() && Date.now() < deadline;
    };
    try {
      if (id && (!controls.connection() || !controls.ready())) await controls.refresh();
      if (!current() || !controls.canStart()) throw new Error("请确认 Bumi 已连接并停稳，再重新发送行走口令。");
      if (!controls.ready()) throw new Error("请确认 Bumi 已进入行走模式，再重新发送行走口令。");
      report("正在准备 Bumi 内置摄像头…");
      if (!id && !(await waitFor(() => document.hasFocus()))) throw new Error("请在 Bumi 控制窗口就绪后重新发送口令。");
      let timer: number | undefined;
      try {
        await Promise.race([controls.openCamera(cameraOwner), new Promise<never>((_, reject) => {
          timer = window.setTimeout(() => reject(new Error("开启 Bumi 内置摄像头超时，请检查图传连接。")), Math.max(0, deadline - Date.now()));
        })]);
      } finally { window.clearTimeout(timer); }
      if (!(await waitFor(controls.cameraReady))) throw new Error("未收到原机器人内置摄像头的新画面，已取消规划。");
      if (!current() || (!id && !document.hasFocus()) || !controls.canStart() || !controls.ready()) {
        throw new Error("机器人控制状态已改变，请停稳后重新发送行走口令。");
      }
      started = true;
      await controls.start(task, connection, id ? { id, current, report } : undefined);
    } catch (error) {
      report(error instanceof Error ? error.message : String(error), true);
    } finally {
      if (active === request) {
        active = undefined;
        if (cameraOwner) controls.releaseCamera(cameraOwner);
      }
    }
  });
  return { cancel, background };
}
