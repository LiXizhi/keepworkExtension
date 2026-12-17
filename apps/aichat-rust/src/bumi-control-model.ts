import type { Motion, RemoteKey, RemoteMotion, RemoteSession, Snapshot } from "./bumi-control-types";
import type { ChatTask } from "./bumi-chat";
import type { PetNavigation } from "./bumi-pet-route";
import type { ClassroomFrameSource } from "./bumi-classroom-vision";

// The remote and jog buttons use a fixed step. The virtual stick scales to ±127.
export const DIGITAL_AXIS = 80;
export const moveVectors: Record<string, Motion> = {
  forward: { vx: DIGITAL_AXIS, vyaw: 0 }, backward: { vx: -DIGITAL_AXIS, vyaw: 0 },
  left: { vx: 0, vyaw: DIGITAL_AXIS }, right: { vx: 0, vyaw: -DIGITAL_AXIS },
};
export const zeroMotion = (): Motion => ({ vx: 0, vyaw: 0 });
export function sameMotion(left: Motion, right: Motion) {
  return left.vx === right.vx && left.vyaw === right.vyaw && (left.vy ?? 0) === (right.vy ?? 0);
}
export function isZero(motion: Motion) { return motion.vx === 0 && motion.vyaw === 0 && !motion.vy; }
export const MOTION_REFRESH_MS = 100;
export const remoteMotions: Record<RemoteMotion, Motion> = {
  forward: moveVectors.forward, backward: moveVectors.backward,
  turnLeft: moveVectors.left, turnRight: moveVectors.right,
  strafeLeft: { vx: 0, vyaw: 0, vy: DIGITAL_AXIS },
  strafeRight: { vx: 0, vyaw: 0, vy: -DIGITAL_AXIS },
};
export const remoteKeys: Record<RemoteKey, string> = { up: "上", down: "下", left: "左", right: "右", menu: "菜单", ok: "确认", back: "返回" };
export const REMOTE_TIMEOUT_MS = 500;
export const REMOTE_RETRY_MS = 1_000;

export interface ClassroomRun extends ClassroomFrameSource {
  directionsOnly: boolean;
  id: string;
  link: string;
  session?: RemoteSession;
  chat?: ChatTask;
  pet?: PetNavigation;
  sequence: number;
  halt?: Promise<void>;
  begin?: Promise<Snapshot>;
  interpreting?: boolean;
}

export interface SinglePulse {
  session?: RemoteSession;
  stopped: Promise<boolean>;
  finish(confirmed: boolean): void;
}


export type HeldLeg = { session: RemoteSession; pressId: number; timer?: number; deadline?: number; writing: boolean; pulse: SinglePulse; foregroundVoiceStep: boolean };

export function remoteSupportsLateralMode(session: RemoteSession, snapshot: Snapshot) {
  return session.nativeMotion && snapshot.remoteLateralModeVersion === 1;
}

export function remoteSupportsManualSpeed(session: RemoteSession, snapshot: Snapshot) {
  return session.nativeMotion && snapshot.remoteManualSpeedVersion === 1;
}

export function supportedRemoteAxis(axis: number, snapshot: Snapshot) {
  const axes = snapshot.remoteManualSpeedAxes;
  return axis === 72 && !(Array.isArray(axes) && axes.includes(72)) ? 64 : axis;
}

export function supportsAutomaticRemote(snapshot: Snapshot) {
  return snapshot.remoteAutoRoute === true && snapshot.remoteMotionVersion === 2 &&
    (!snapshot.connected || !!snapshot.connectionId);
}
export function remoteGaitHint(snapshot: Snapshot, automatic?: boolean) {
  if (automatic) {
    return "起身后默认进入普通行走模式。待机器人确认后即可用方向键移动。";
  }
  return snapshot.remoteVoiceContinue === true
    ? "移动前，请等机器人站稳后说“进入行走模式”或“进入全身行走模式”。"
    : "当前桌面版本需先关闭遥控，重新选择步态后再开启遥控。";
}
