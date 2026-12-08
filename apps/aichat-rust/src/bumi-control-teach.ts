import type { RemoteSession, Request, Snapshot, TeachAction } from "./bumi-control-types";
import { button, commandLabels } from "./bumi-workspace";

const TEACH_MAX_SECONDS = 60;

interface TeachControllerOptions {
  teachName: HTMLInputElement;
  render(): void;
  request(request: Request, success?: string, activity?: string): Promise<void>;
  moving(): boolean;
  endRemote(note: string, dismiss?: boolean): unknown;
  resetTracking(): void;
  watchRobotDisconnect(): Promise<void>;
  teaching(): boolean;
  clearTeachTimer(): void;
  state: {
    readonly snapshot: Snapshot;
    readonly pending: boolean;
    readonly disconnecting: boolean;
    readonly motionFailed: boolean;
    readonly error: string;
    readonly remote: RemoteSession | null;
    namingTeach: boolean;
    teachNote: string;
    teachRemaining: number;
    awaitingTeach: { name: string; previousIds: Set<number> } | null;
    teachTimer: number | undefined;
    remoteNote: string;
  };
}

// Teach recording and the custom action library. Page state stays in bumi-control.ts
// and is shared through `state`, like the other Bumi controllers.
export function createBumiTeach(options: TeachControllerOptions) {
  const {
    teachName, render, request, moving, endRemote, resetTracking, watchRobotDisconnect,
    teaching, clearTeachTimer, state,
  } = options;

  async function startTeachRecording() {
    if (state.pending || state.disconnecting || moving() || state.motionFailed || teaching() || state.namingTeach || !state.snapshot.connected || state.snapshot.teachVersion !== 1) return;
    if (state.remote) endRemote("已进入示教录制，遥控已关闭。");
    resetTracking();
    state.snapshot.walkMode = false;
    if (state.snapshot.locomotionMode !== undefined) state.snapshot.locomotionMode = null;
    void watchRobotDisconnect().catch(() => {});
    await request({ operation: "send", command: { action: "startTeach" } }, commandLabels.startTeach, "正在进入示教录制…");
    if (!state.error && state.snapshot.connected && teaching()) {
      state.teachRemaining = TEACH_MAX_SECONDS;
      state.teachNote = "示教录制中：请轻缓引导 Bumi 手臂摆动，完成后点“命名并结束录制”。";
      clearTeachTimer();
      const deadline = Date.now() + TEACH_MAX_SECONDS * 1000;
      state.teachTimer = window.setInterval(() => {
        if (!teaching() || !state.snapshot.connected) { clearTeachTimer(); render(); return; }
        state.teachRemaining = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
        if (state.teachRemaining === 0) {
          if (!state.pending) void stopTeachRecording(true);
          return;
        }
        render();
      }, 1000);
      render();
    }
  }

  function nameTeachRecording() {
    if (state.pending || state.disconnecting || !teaching() || state.namingTeach) return;
    state.namingTeach = true;
    state.teachNote = "录制仍在进行。输入名称后点击“保存动作”即可结束录制，也可点击“放弃”。";
    render();
    teachName.focus();
  }

  async function stopTeachRecording(expired: boolean) {
    if (state.pending || state.disconnecting || !state.snapshot.connected || !teaching()) return;
    clearTeachTimer();
    state.namingTeach = true;
    await request({ operation: "send", command: { action: "stopTeach" } }, commandLabels.stopTeach, "正在停止示教录制…");
    if (!state.snapshot.connected) return;
    state.teachNote = state.error
      ? "未能确认录制已停止，请点击“放弃”重试停止，或断开连接。"
      : expired ? "已达到 60 秒上限并自动停止录制，请为动作命名并保存。" : "录制已停止，请为动作命名并保存。";
    render();
  }

  async function discardTeachRecording() {
    if (state.pending || state.disconnecting || !state.namingTeach || !state.snapshot.connected) return;
    if (teaching()) {
      await request({ operation: "send", command: { action: "stopTeach" } }, commandLabels.stopTeach);
      if (state.error || !state.snapshot.connected) return;
    }
    clearTeachTimer();
    state.namingTeach = false;
    teachName.value = "";
    state.teachNote = "已放弃保存本次示教录制。";
    render();
  }

  async function saveTeachAction() {
    if (state.pending || state.disconnecting || !state.snapshot.connected || !state.namingTeach) return;
    const name = teachName.value.trim();
    if (!name) {
      state.teachNote = "请输入动作名称。";
      render();
      return;
    }
    const previousIds = new Set((state.snapshot.teachActions ?? []).map(item => item.id));
    await request(
      { operation: "send", command: { action: "saveTeach", name } },
      commandLabels.saveTeach,
      "正在保存示教动作…",
    );
    if (!state.error && state.snapshot.connected) {
      clearTeachTimer();
      state.namingTeach = false;
      state.awaitingTeach = { name, previousIds };
      teachName.value = "";
      state.teachNote = `已发送保存指令，正在从机器人读取“${name}”…`;
      render();
      await refreshTeachList();
    }
  }

  async function refreshTeachList() {
    if (state.pending || state.disconnecting || moving() || teaching() || !state.snapshot.connected || state.snapshot.teachVersion !== 1) return;
    await request({ operation: "send", command: { action: "teachList" } }, commandLabels.teachList, "正在读取示教动作库…");
    if (!state.snapshot.connected) return;
    const actions = state.snapshot.teachActions ?? [];
    const expected = state.awaitingTeach;
    if (expected) {
      const entry = !state.error && actions.find(item => item.name === expected.name && !expected.previousIds.has(item.id));
      if (entry) {
        state.teachNote = `动作库已读到“${entry.name}”（#${entry.id}），共 ${actions.length} 个自定义动作。`;
        state.awaitingTeach = null;
      } else {
        state.teachNote = `暂未确认“${expected.name}”已保存，请稍后点击“刷新动作库”核对。`;
      }
    } else if (!state.error) {
      state.teachNote = actions.length ? `动作库已更新，共 ${actions.length} 个自定义动作。` : "动作库已更新，当前暂无已保存的自定义动作。";
    }
    render();
  }

  async function playTeachAction(action: TeachAction, session?: RemoteSession) {
    if (state.pending || state.disconnecting || moving() || state.motionFailed || teaching() || state.namingTeach || !state.snapshot.connected) return;
    const connectionId = state.snapshot.connectionId;
    const deviceId = state.snapshot.connected.id;
    if (session) session.gaitReady = false;
    else if (state.remote) endRemote("已切换为自定义动作回放，请重新开启遥控。");
    resetTracking();
    state.snapshot.walkMode = false;
    if (state.snapshot.locomotionMode !== undefined) state.snapshot.locomotionMode = null;
    await request(
      { operation: "send", command: { action: "playTeach", id: action.id }, ...(connectionId && { connectionId }) },
      `自定义动作“${action.name}”回放指令已发送。`,
      `正在回放“${action.name}”…`,
    );
    if (state.snapshot.connectionId !== connectionId || state.snapshot.connected?.id !== deviceId) return;
    if (!state.error) state.teachNote = `已发送回放：${action.name}（#${action.id}）。`;
    if (session && state.remote === session) state.remoteNote = state.error || state.teachNote;
    render();
  }

  async function deleteTeachAction(action: TeachAction) {
    if (state.pending || state.disconnecting || moving() || teaching() || state.namingTeach || !state.snapshot.connected) return;
    if (!window.confirm(`确定删除自定义动作“${action.name}”（#${action.id}）吗？此操作无法撤销。`)) return;
    await request(
      { operation: "send", command: { action: "deleteTeach", id: action.id } },
      `自定义动作“${action.name}”已删除。`,
      `正在删除“${action.name}”…`,
    );
    if (!state.error) {
      state.teachNote = `已删除动作：${action.name}。`;
      render();
    }
  }

  function initialize() {
    button("teach-start").addEventListener("click", () => { void startTeachRecording(); });
    button("teach-stop").addEventListener("click", nameTeachRecording);
    button("teach-save").addEventListener("click", () => { void saveTeachAction(); });
    button("teach-discard").addEventListener("click", () => { void discardTeachRecording(); });
    button("teach-refresh").addEventListener("click", () => { void refreshTeachList(); });
    teachName.addEventListener("input", render);
    teachName.addEventListener("keydown", event => {
      if (event.key === "Enter" && !event.isComposing && event.keyCode !== 229 && !button("teach-save").disabled) button("teach-save").click();
    });
  }

  return { initialize, playTeachAction, deleteTeachAction, stopTeachRecording };
}
