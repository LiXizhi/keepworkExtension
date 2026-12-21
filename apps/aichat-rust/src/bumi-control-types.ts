import type { Device } from "./bumi-workspace";
import type { EmbodiedDirection } from "./bumi-embodied";
import type { ClassroomPulseProfile } from "./bumi-classroom-vision";

export interface TeachAction {
  id: number;
  name: string;
  duration?: number | null;
  time?: string | null;
}
export type LocomotionMode = "walk" | "run";
export type TransportKind = "ble" | "wifi";
export interface FirmwareState {
  revision: number;
  currentVersion: string | null;
  serverVersion: string | null;
  hasUpdate: boolean | null;
  description: string;
  phase: "idle" | "requested" | "downloading" | "downloaded" | "installing" | "succeeded" | "failed";
  progress: number | null;
}
export interface CurrentWifiInfo {
  available: boolean;
  connected: boolean;
  isHotspot?: boolean;
  ssid?: string | null;
  bssid?: string | null;
  band?: string | null;
  note?: string | null;
}
export interface SavedWifiCredential {
  ssid: string;
  password: string;
  useEncryption: boolean;
  updatedAt?: number;
}
export interface WifiRobotDevice {
  name: string;
  host: string;
  perceptionIp: string;
  motionIp?: string | null;
}
export type Gesture = "dance" | "wave" | "handshake" | "cheer";
export type PostureAction = LocomotionMode | Gesture | "standUp" | "standToFall";
export interface Snapshot {
  boxActionAudioStarted?: boolean;
  boxActionAudioRequested?: boolean;
  conversationMotion?: number;
  available: boolean;
  devices: Device[];
  connected: Device | null;
  connectionId?: string | null;
  battery: number | null;
  status: number | null;
  moving: boolean;
  walkMode: boolean;
  locomotionMode?: LocomotionMode | null;
  gaitConfirmed?: boolean;
  remoteMotionVersion?: number;
  remoteAutoRoute?: boolean;
  remoteMenuSwitch?: boolean;
  remoteClassroomKeysVersion?: number;
  remoteNativeStrafe?: boolean;
  remoteNativeMotionVersion?: number;
  remoteLateralModeVersion?: number;
  remoteManualSpeedVersion?: number;
  remoteManualSpeedAxes?: number[];
  remoteBackgroundVersion?: number;
  remoteVoiceCommandVersion?: number;
  remoteClassroomVoiceStepVersion?: number;
  remoteClassroomVoiceStatusVersion?: number;
  remoteClassroomVoiceRouteVersion?: number;
  remoteVoiceGestures?: boolean;
  remoteVoiceContinue?: boolean;
  remoteVoiceStepDirections?: boolean;
  guidedMotionVersion?: number;
  sceneWalkPathVersion?: number;
  automaticWalkClearanceVersion?: number;
  walkPathReferenceVersion?: number;
  walkFloorScaleVersion?: number;
  walkIntentVersion?: number;
  sceneVisionVersion?: number;
  sceneConfidenceVersion?: number;
  sceneInspectionVersion?: number;
  searchViewVersion?: number;
  walkContinueVersion?: number;
  singleFrameDirectionsVersion?: number;
  singleFrameRouteVersion?: number;
  singleFrameEstimatedStepVersion?: number;
  singleFramePulseDirectionsVersion?: number;
  singleFrameForwardCountVersion?: number;
  classroomPulseVersion?: number;
  sceneSpokenChoice?: boolean;
  teachVersion?: number;
  wifiControlVersion?: number;
  wifiHistoryVersion?: number;
  wifiAutoDiscoveryVersion?: number;
  robotCameraVersion?: number;
  robotAudioVersion?: number;
  robotVoiceVersion?: number;
  firmwareUpdateVersion?: number;
  robotUnbindVersion?: number;
  firmware?: FirmwareState;
  robotVoiceWriteOnly?: boolean;
  /** Requested value written on this invocation, independent of the robot's reply. */
  robotVoiceSent?: boolean;
  robotVoiceEnabled?: boolean;
  audioFiles?: string[];
  transport?: TransportKind | null;
  wifiIp?: string | null;
  wifiAutoReconnectName?: string | null;
  wifiInfo?: CurrentWifiInfo | null;
  wifiDevices?: WifiRobotDevice[];
  wifiCredentials?: SavedWifiCredential[];
  teachRecording?: boolean;
  teachActions?: TeachAction[];
  listening: boolean;
}
export interface BluetoothMessage {
  direction?: "tx" | "rx";
  receivedAt: string;
  size: number;
  truncated: boolean;
  hex: string;
  opcode: number | null;
  summary: string;
  text: string | null;
}
export interface BumiAudioEvent {
  kind: "audio_list" | "audio_upload_result" | "xmly_return" | "asr_text";
  files?: string[];
  payload?: unknown;
  text?: string;
}
type Command =
  | {
      action:
        | "battery"
        | "status"
        | PostureAction
        | "startTeach"
        | "stopTeach"
        | "teachList"
        | "stopSpeak"
        | "audioList"
        | "stopAudio"
        | "xmlyPause"
        | "xmlyStop"
        | "xmlyNext"
        | "xmlyPrev";
    }
  | { action: "saveTeach"; name: string }
  | { action: "playTeach" | "deleteTeach"; id: number }
  | { action: "volume"; percent: number }
  | ({ action: "move" } & Motion)
  | { action: "speak"; text: string }
  | { action: "playAudio" | "deleteAudio"; filename: string }
  | {
      action: "xmlyPlay";
      trackId: string;
      albumId?: string;
      sort?: "asc" | "desc";
      currentTime?: number;
      trackTitle?: string;
      duration?: number;
    };
export type Request =
  | { operation: "conversationMotion"; level: number }
  | { operation: "status" | "disconnect" | "wifiInfo" }
  | { operation: "wifiScan"; timeoutSecs?: number; attemptId?: string }
  | { operation: "wifiConnect"; ip: string; name?: string; attemptId?: string }
  | { operation: "wifiProvision"; deviceId?: string; ssid: string; password: string; blePsk?: string; useEncryption?: boolean; attemptId?: string }
  | { operation: "deleteWifiCredential"; ssid: string }
  | { operation: "cancelConnection"; attemptId: string }
  | { operation: "listen"; enabled: boolean }
  | { operation: "ackPetRoute"; petRouteId: string }
  | { operation: "petRouteStatus"; petRouteId: string; message: string; done: boolean }
  | { operation: "beginClassroom"; taskId: string; connectionId: string; petRouteId?: string; captureId?: number; voiceId?: number; pulseProfile?: ClassroomPulseProfile }
  | { operation: "classroomStep"; taskId: string; sequence: number; petRouteId?: string; action: EmbodiedDirection | "handshake" | "wave" | "greet" | "askDoorOrLectern" | "askWhich" }
  | { operation: "endClassroom"; taskId: string }
  | { operation: "classroomStop"; taskId: string; sequence: number }
  | { operation: "robotVoice"; connectionId: string; enabled?: boolean }
  | { operation: "firmwareCheck"; connectionId: string }
  | { operation: "firmwareUpdate"; connectionId: string; currentVersion: string; targetVersion: string }
  | { operation: "send"; command: Command; connectionId?: string; remoteCaptureId?: number; voiceId?: number };
export interface Motion { vx: number; vyaw: number; vy?: number }
export type RemoteKey = "up" | "down" | "left" | "right" | "menu" | "ok" | "back";
export type RemoteMotion = "forward" | "backward" | "turnLeft" | "turnRight" | "strafeLeft" | "strafeRight";
export interface RemoteSample {
  keys: RemoteKey[];
  sampledAt: number;
  error?: string;
  strafe?: boolean;
  motion?: RemoteMotion | null;
  menuIndex?: number | null;
  menuTeachActions?: TeachAction[];
  nativeStopped?: boolean;
  menuStopped?: boolean;
  nativeConfirm?: boolean;
  strafeReport?: string;
  voiceCommand?: string;
  voiceError?: string;
  voiceId?: number;
  voiceStep?: boolean;
  voiceRoute?: boolean;
  voiceForwardStep?: boolean;
  voicePosture?: boolean;
  voiceDictation?: boolean;
  voiceStop?: boolean;
}
export interface RemoteSession {
  id: number;
  nativeConfirm?: boolean;
  drive: boolean;
  automatic: boolean;
  menuSwitch: boolean;
  classroomKeys: boolean;
  nativeStrafe: boolean;
  nativeMotion: boolean;
  nativeMoving: boolean;
  strafeReport?: string;
  background: boolean;
  menuIndex: number | null;
  menuTeachActions?: TeachAction[];
  allowMotion: boolean;
  strafe: boolean;
  ready: boolean;
  gaitReady: boolean;
  stopping: boolean;
  lastSample: number;
  held: string | null;
  blocked: boolean;
  connectionId: string | null | undefined;
  lastVoiceId: number;
  voiceStep?: boolean;
  voiceStepPending?: boolean;
  pendingVoice?: RemoteSample;
  releaseWakeLock?: () => void;
  watchdog?: number;
}
