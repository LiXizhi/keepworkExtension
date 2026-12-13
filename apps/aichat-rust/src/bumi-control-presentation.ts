import type { LocomotionMode, RemoteSession, Snapshot } from "./bumi-control-types";
import { remoteGaitHint, supportsAutomaticRemote } from "./bumi-control-model";
import { button, syncRemoteMenu, text } from "./bumi-workspace";

export type PostureChange = "standUp" | "standToFall";

export function renderPosture(snapshot: Snapshot, change: PostureChange | null, blocked: boolean) {
  const panel = document.getElementById("posture-controls")!;
  panel.hidden = !snapshot.connected;
  const status = snapshot.status;
  const standing = status === 1 || status === 2 || status === 3;
  const phase = change ? (change === "standUp" ? "rising" : "stowing")
    : status === 0 ? "down" : standing ? "standing" : "unknown";
  panel.dataset.phase = phase;
  const up = button("stand-up");
  up.disabled = blocked || !!change || standing;
  button("stow").disabled = blocked || !!change || status === 0;
  const down = phase === "down";
  document.getElementById("posture-check")!.hidden = !down;
  up.setAttribute("aria-describedby", down ? "posture-help posture-check" : "posture-help");
  text("stand-up", phase === "rising" ? "正在起身…" : down ? "确认并起身" : "一键起身");
  text("stow", phase === "stowing" ? "正在收纳…" : "一键收纳");
  text("posture-title", change ? (change === "standUp" ? "等待小布米站稳" : "等待小布米收纳")
    : down ? "先让小布米起身" : standing ? "小布米已起身" : "起身与收纳");
  text("posture-help", change ? "正在查询状态，请勿重复操作。"
    : down ? (snapshot.remoteAutoRoute ? "确认下方条件后，点击起身。站稳后自动进入普通行走模式。" : "确认下方条件后，点击起身。站稳后再选择行走模式。")
    : standing ? "使用结束后，确认周围空旷再收纳。完成后请立即扶稳机器人。"
    : "请先查询状态并确认实际姿态。仅可从仰卧姿态起身，从站姿收纳。");
}

export function renderGaitControls(snapshot: Snapshot, remote: RemoteSession | null, {
  mode, gaitReady, gaitError, controlsBusy, motionFailed, postureChange,
}: { mode: LocomotionMode | null; gaitReady: boolean; gaitError: string; controlsBusy: boolean; motionFailed: boolean; postureChange: PostureChange | null }) {
  const connected = snapshot.connected !== null;
  const lastStatus = snapshot.status == null ? "尚未收到状态码。" : `最近收到的状态码为 ${snapshot.status}。`;
  const linkLabel = snapshot.transport === "wifi" ? "Wi-Fi" : "BLE";
  const needsStand = connected && (snapshot.status === 0 || !!postureChange);
  text("movement-title", needsStand ? "站稳后再行走" : gaitReady ? (mode === "run" ? "全身行走" : "普通行走") : "准备行走");
  text("gait-help", !connected ? "起身后默认普通行走，可切换到双臂摆动的全身行走。"
    : needsStand ? (postureChange ? "正在等待姿态确认，行走控制暂时锁定。" : "请先点击上方的“确认并起身”。")
    : snapshot.status === 1 && !mode && !gaitError ? "步态未确认。请确认小布米已站稳，再选择行走模式重试。全身行走时双臂会摆动。"
    : gaitError ? `${gaitError} ${lastStatus}${gaitReady ? "" : "移动控制保持锁定。"}`
    : !mode && (snapshot.status === 2 || snapshot.status === 3) && snapshot.gaitConfirmed === false
      ? "上次收到行走状态，当前移动已锁定。动作结束后会自动检查步态，如未恢复请查询状态。"
    : !mode ? `${linkLabel} 已连接，当前没有已确认的步态。${lastStatus} 确认机器人站稳后，可手动选择步态。`
      : !gaitReady ? `已发送${mode === "walk" ? "行走" : "全身行走"}模式指令，正在等待机器人确认。${lastStatus}移动控制保持锁定。`
        : `${mode === "walk" ? "普通行走时双臂不摆动，全身行走时双臂会摆动" : "全身行走时双臂会摆动，普通行走时双臂不摆动"}。请等小布米站稳，方向以机身朝向为准。`);
  const legacyHost = snapshot.locomotionMode === undefined;
  button("run-mode").hidden = legacyHost;
  const modeDisabled = needsStand || controlsBusy || motionFailed || !!(remote?.automatic && remote.ready && remote.held);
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
    panelRemoteStatus = "遥控器先配对电脑，连接小布米后自动启用。";
  }
  text("remote-status", panelRemoteStatus);
  const report = document.getElementById("remote-strafe-report")!;
  report.hidden = !remote?.strafeReport;
  text("remote-strafe-report", remote?.strafeReport ?? "");
  const lateralRemote = !!remote && lateralSupported && lateral;
  const legacyKeys = connected && snapshot.remoteClassroomKeysVersion !== 1;
  const windows = /^Win/i.test(globalThis.navigator?.platform ?? "");
  text("remote-help", lateralRemote ? "上下控制前后，按住左、右键侧移。"
    : legacyKeys ? "上下控制前后，左右控制方向。" : "上下控制前后，左右转向，双击左或右键侧移。");
  const holdMenu = !windows && !remote?.nativeConfirm && (!remote?.classroomKeys || lateralSupported);
  text("remote-menu-help", legacyKeys ? "此版本请在电脑的「动作库」选动作。"
    : windows || remote?.nativeConfirm ? "短按打开菜单，上下选择，OK 或右键确认。菜单外按 OK 停步并暂停或继续朗读。"
    : holdMenu ? "长按约 0.6 秒再松开，上下选动作，按 OK 执行。短按切换转向或侧移。"
      : "短按打开动作菜单。上下选动作，按 OK 执行。");
  syncRemoteMenu("remote-action-menu", remote?.automatic ? remote.menuIndex : null,
    remote?.automatic ? remote.menuTeachActions : undefined);
  return { remoteStatus, lateralRemote };
}
