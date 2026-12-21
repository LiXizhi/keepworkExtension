import { text } from "./bumi-workspace";
import { invoke } from "@tauri-apps/api/core";
import type { RemoteSession, Snapshot } from "./bumi-control-types";
import { createLocalBumiVoiceInput, type VoicePhase } from "./bumi-voice-input";
import { remoteVoiceStatusText } from "./bumi-voice-commands";

interface VoiceControlOptions {
  note(message: string): void;
  refreshTarget(): void;
}

export function createBumiVoiceControl(options: VoiceControlOptions) {
  const command = document.getElementById("voice-command") as HTMLInputElement;
  const control = document.getElementById("voice-input") as HTMLButtonElement;
  let phase: VoicePhase = "idle";

  function render() {
    const active = phase !== "idle";
    control.dataset.state = phase;
    control.setAttribute("aria-pressed", String(active));
    control.textContent = phase === "recording" ? "结束并识别" : phase === "starting" ? "取消语音输入" : phase === "transcribing" ? "取消识别" : "电脑麦克风";
    command.readOnly = active;
    (document.getElementById("voice-run") as HTMLButtonElement).disabled = active;
    options.refreshTarget();
    if (active) (document.getElementById("vision-inspect-classroom") as HTMLButtonElement).disabled = true;
  }

  const input = createLocalBumiVoiceInput({
    onPhase(next, message) {
      phase = next;
      if (message) options.note(message);
      render();
    },
    onPreview(preview) { options.note(`正在听写：${preview.slice(-160)}`); },
    onResult(transcript) {
      const words = Array.from(transcript);
      command.value = words.slice(0, 128).join("");
      command.dispatchEvent(new Event("input", { bubbles: true }));
      options.note(`语音已填入，请核对后点击“只识别，不移动”或“执行指令”。${words.length > 128 ? "超过 128 字的末尾未填入。" : ""}`);
      command.focus();
    },
  });

  control.addEventListener("click", () => input.toggle());
  window.addEventListener("blur", () => {
    if (phase !== "starting") input.cancel("Bumi 窗口已失去焦点，语音输入已停止。");
  });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) input.cancel("Bumi 窗口已隐藏，语音输入已停止。");
  });
  window.addEventListener("pagehide", () => input.cancel());

  const transcript = document.getElementById("remote-transcript")!;
  function showRemoteResult(raw: string, dictation: boolean) {
    transcript.textContent = `遥控器识别：${raw}`;
    transcript.hidden = false;
    if (!dictation || input.active()) return;
    const from = command.selectionStart ?? command.value.length;
    const to = command.selectionEnd ?? from;
    const value = command.value.slice(0, from) + raw + command.value.slice(to);
    if (value.length > 128) { options.note("指令框剩余空间不足，完整文字显示在遥控器识别结果中。"); return; }
    command.value = value;
    command.setSelectionRange?.(from + raw.length, from + raw.length);
    command.dispatchEvent(new Event("input", { bubbles: true }));
    options.note("听写已填入指令框。");
  }
  function clearRemoteResult() { transcript.textContent = ""; transcript.hidden = true; }
  return { active: input.active, cancel: input.cancel, render, showRemoteResult, clearRemoteResult };
}

let remoteVoiceStatusOwner: RemoteSession | undefined;
let remoteVoiceStatusTimer: number | undefined;
let remoteVoiceStatusGeneration = 0;

export function observeRemoteVoiceStatus(session?: RemoteSession) {
  const remoteVoiceStatus = document.getElementById("class-remote-voice-status")!;
  if (session === remoteVoiceStatusOwner) return;
  window.clearInterval(remoteVoiceStatusTimer);
  remoteVoiceStatusOwner = session;
  const generation = ++remoteVoiceStatusGeneration;
  remoteVoiceStatus.textContent = "";
  if (!session) return;
  let pending = false;
  async function poll() {
    if (pending || document.hidden) return;
    pending = true;
    try {
      const status = await invoke<{ state: string; error: string }>("bumi_remote_voice_status");
      if (generation !== remoteVoiceStatusGeneration) return;
      const message = status.error || remoteVoiceStatusText.get(status.state) ||
        "遥控器语音服务未就绪。可在「编辑 → 遥控器语音输入」查看或重试。";
      if (remoteVoiceStatus.textContent !== message) remoteVoiceStatus.textContent = message;
    } catch {
      if (generation === remoteVoiceStatusGeneration) remoteVoiceStatus.textContent = "暂时无法读取遥控器语音状态。";
    } finally {
      pending = false;
    }
  }
  void poll();
  remoteVoiceStatusTimer = window.setInterval(poll, 500);
}

export function syncRemoteVoiceStep(snapshot: Snapshot, remote: RemoteSession | null, remoteVoiceStepControl: HTMLInputElement, canSet: boolean, routeWalk: boolean) {
  document.getElementById("class-remote-voice")!.hidden = snapshot.remoteClassroomVoiceStepVersion !== 1;
  remoteVoiceStepControl.checked = remote?.voiceStep === true;
  remoteVoiceStepControl.disabled = !canSet;
  observeRemoteVoiceStatus(remote?.voiceStep && snapshot.remoteClassroomVoiceStatusVersion === 1 ? remote : undefined);
  const routeHint = snapshot.remoteClassroomVoiceRouteVersion === 1 && routeWalk
    ? "开启「单图规划」后，也可说“走到灭火器旁边”，松开后规划并行走。"
    : "";
  text("class-remote-voice-hint", !remote?.ready || !remote.drive
    ? "请连接 Bumi，并在 Keepwork 主窗口连接小米 RC003 遥控器。"
    : snapshot.remoteClassroomVoiceRouteVersion === 2
    ? "勾选后，在此窗口开启摄像头和「单图规划」即可说出目的地。切回聊天或桌宠后，普通口述会写入草稿。说“小布米，向前走一步”可点动一次，也可直接说“停止”。"
    : remote.voiceStep
      ? `在此窗口按住遥控器语音键说“向前走一步”，松开后点动一次。${routeHint}`
      : "勾选后，在此窗口用口令“向前走一步”点动。");
}

export function bindRemoteVoiceStep(get: () => { snapshot: Snapshot; remote: RemoteSession | null; routeWalk: boolean },
    canSetRemoteVoiceStep: (session: RemoteSession | null) => session is RemoteSession,
    consoleFocused: () => boolean, voiceNote: (message: string) => void) {
  const remoteVoiceStepControl = document.getElementById("class-remote-voice-step") as HTMLInputElement;
  function renderRemoteVoiceStep() {
    const { snapshot, remote, routeWalk } = get();
    syncRemoteVoiceStep(snapshot, remote, remoteVoiceStepControl, canSetRemoteVoiceStep(remote), routeWalk);
  }

  remoteVoiceStepControl.addEventListener("change", async () => {
    const session = get().remote;
    if (!canSetRemoteVoiceStep(session) || !consoleFocused()) { renderRemoteVoiceStep(); return; }
    const voiceStep = remoteVoiceStepControl.checked;
    session.voiceStepPending = true;
    session.pendingVoice = undefined;
    renderRemoteVoiceStep();
    try {
      await invoke("bumi_remote_input", { enabled: true, captureId: session.id, voiceStep });
      if (get().remote === session) session.voiceStep = voiceStep;
    } catch (cause) {
      if (get().remote === session) voiceNote(String(cause));
    } finally {
      session.voiceStepPending = false;
      renderRemoteVoiceStep();
    }
  });
  return renderRemoteVoiceStep;
}
