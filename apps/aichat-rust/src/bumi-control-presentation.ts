import type { LocomotionMode, RemoteSession, Snapshot } from "./bumi-control-types";
import { remoteGaitHint, supportsAutomaticRemote } from "./bumi-control-model";
import { button, remoteClassroomHelp, syncRemoteMenu, text } from "./bumi-workspace";

export function renderGaitControls(snapshot: Snapshot, remote: RemoteSession | null, {
  mode, gaitReady, gaitError, controlsBusy, motionFailed,
}: { mode: LocomotionMode | null; gaitReady: boolean; gaitError: string; controlsBusy: boolean; motionFailed: boolean }) {
  const connected = snapshot.connected !== null;
  const lastStatus = snapshot.status == null ? "尚未收到状态码。" : `最近收到的状态码为 ${snapshot.status}。`;
  const linkLabel = snapshot.transport === "wifi" ? "Wi-Fi" : "BLE";
  text("gait-help", !connected ? "按随机说明书或厂商说明开机，放在平坦地面并退出手机 App，再连接机器人。"
    : gaitError ? `${gaitError} ${lastStatus}${gaitReady ? "" : "移动控制保持锁定。"}`
    : !mode ? `${linkLabel} 已连接，当前没有已确认的步态。${lastStatus} 确认机器人站稳后，可手动选择步态。`
      : !gaitReady ? `已发送${mode === "walk" ? "行走" : "全身行走"}模式指令，正在等待机器人确认。${lastStatus}移动控制保持锁定。`
        : `③ 已确认${mode === "walk" ? "行走" : "全身行走"}步态，可以移动。点动前请确认机器人在平坦地面站稳。`);
  const legacyHost = snapshot.locomotionMode === undefined;
  button("run-mode").hidden = legacyHost;
  const modeDisabled = controlsBusy || motionFailed || !!(remote?.automatic && remote.ready && remote.held);
  button("walk-mode").disabled = modeDisabled;
  button("run-mode").disabled = legacyHost || modeDisabled;
  text("walk-mode", mode === "walk" ? "重发行走模式指令" : "进入行走模式");
  text("run-mode", mode === "run" ? "重发全身行走模式指令" : "进入全身行走模式");
}

export function renderRemoteControls(snapshot: Snapshot, remote: RemoteSession | null, {
  mode, controlsBusy, diagnosticsBusy, motionFailed, error, remoteNote, lateral, lateralSupported,
}: { mode: LocomotionMode | null; controlsBusy: boolean; diagnosticsBusy: boolean; motionFailed: boolean; error: string; remoteNote: string;
  lateral: boolean; lateralSupported: boolean }) {
  const connected = snapshot.connected !== null;
  button("remote-toggle").hidden = !snapshot.available || snapshot.remoteMotionVersion !== 2 || supportsAutomaticRemote(snapshot);
  button("remote-toggle").disabled = remote ? !remote.drive :
    snapshot.remoteMotionVersion !== 2 || (!mode && snapshot.remoteAutoRoute !== true) || controlsBusy || motionFailed;
  button("remote-diagnose").disabled = (remote?.drive === true && !remote.automatic) ||
    !snapshot.available || diagnosticsBusy;
  text("remote-toggle", remote?.drive ? "关闭方向键遥控" : "开启方向键遥控");
  text("remote-diagnose", remote && !remote.drive ? "结束检查" : "检查按键");
  const keyStatus = remote?.menuSwitch && remote.ready
    ? `左右键：${remote.strafe ? "平移" : "转向"}（菜单键切换） · ${remoteNote}` : remoteNote;
  const remoteStatus = remote?.drive && remote.ready && !remote.gaitReady && remote.menuIndex === null
    ? (remote.classroomKeys ? `${error || keyStatus} ${remoteGaitHint(snapshot, remote?.automatic)}` :
      remote.automatic && error ? `${error} ${remoteGaitHint(snapshot, remote?.automatic)}` : remoteGaitHint(snapshot, remote?.automatic)) : keyStatus;
  let panelRemoteStatus = remoteStatus;
  if (!remote && connected && snapshot.remoteMotionVersion !== 2) {
    panelRemoteStatus = "当前桌面接口不支持遥控器左右转向。可继续使用屏幕摇杆。";
  } else if (!remote && !connected && supportsAutomaticRemote(snapshot)) {
    panelRemoteStatus = "连接 Bumi 后自动启用已配对的小米遥控器。";
  }
  text("remote-status", panelRemoteStatus);
  const report = document.getElementById("remote-strafe-report")!;
  report.hidden = !remote?.strafeReport;
  text("remote-strafe-report", remote?.strafeReport ?? "");
  const lateralRemote = !!remote && lateralSupported && lateral;
  text("remote-help", remote?.classroomKeys ? remoteClassroomHelp(lateralRemote, lateralSupported, remote.nativeConfirm) : "RC003 可用方向键移动，按住语音键说话，松开执行。");
  syncRemoteMenu("remote-action-menu", remote?.automatic ? remote.menuIndex : null,
    remote?.automatic ? remote.menuTeachActions : undefined);
  return { remoteStatus, lateralRemote };
}
