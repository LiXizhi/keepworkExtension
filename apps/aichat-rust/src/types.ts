export interface DesktopCapabilities {
  markdownExportVersion?: 1;
  readonly videoSaveVersion?: 1;
  readonly browserSurfaceVersion?: 1;
  readonly browserSurfaceViewportVersion?: 1;
  readonly browserSurfaceScaleVersion?: 1;
  readonly files: true;
  readonly terminal: true;
  readonly defaultBrainFolder: true;
  readonly desktopBrainFolderVersion?: 1;
  readonly gitSetup: true;
  readonly floatingPet: true;
  readonly petCameraPresentationVersion?: 1;
  readonly petApprovalReturnVersion?: 1;
  readonly desktopScreenshotVersion?: 1;
  readonly desktopScreenshotFullAccessVersion?: 1;
  readonly desktopScreenshotToolPolicyVersion?: 1;
  readonly desktopScreenshotPresentationVersion?: 1;
  readonly desktopScreenshotDisplaysVersion?: 1;
  readonly classroomTeacherVersion?: 1;
  readonly bumiClassroomVersion?: 1;
  readonly bumiBoxReadAloudVersion?: 1;
  readonly bumiBoxReadAloudStreamVersion?: 1;
  readonly bumiBoxSpeechGestureVersion?: 1;
  readonly bumiBoxMicrophoneVersion?: 1;
  readonly bumiCountedWalkVersion?: 1;
  readonly bumiWalkIntentVersion?: 1;
  readonly petApprovalRevealVersion?: 1;
  readonly petReplyPresentationVersion?: 1;
  readonly petStreamingSpeechVersion?: 1;
  readonly petSpeechProgressVersion?: 1;
  readonly remoteNarrationPauseVersion?: 1;
  readonly remoteDialogueVersion?: 1;
  readonly remotePhoneVersion?: 1;
  readonly remotePhoneCaptionVersion?: 1;
  readonly remotePhoneActivityVersion?: 1;
  readonly petDictationAudioVersion?: 1;
  readonly petVoiceAudioVersion?: 1;
  readonly startupSignIn: true;
  readonly launchIntents?: true;
  readonly personaNotificationsVersion?: 1;
}

export type BumiClassroomRequest =
  | { operation: "start"; taskId: string; command: string; afterTaskId?: string }
  | { operation: "clarify"; taskId: string; command: string }
  | { operation: "status"; taskId: string }
  | { operation: "stop"; taskId?: string; global?: boolean }
  | { operation: "observe"; taskId?: string };

export interface BumiClassroomResult {
  status: "accepted" | "running" | "awaitingChoice" | "completed" | "stopping" | "stopped" | "failed" | "unavailable";
  taskId?: string;
  message?: string;
  imageDataUrl?: string;
  capturedAt?: number;
}

export type BumiBoxMicrophoneEvent = { samples: number[] } | { error: string };

export type BumiBoxReadAloudRequest =
  | { operation: "status"; sessionId: string }
  | { operation: "play"; sessionId: string; samples: number[]; speechGesture?: boolean }
  | { operation: "streamStart"; sessionId: string }
  | { operation: "streamChunk"; sessionId: string; samples: number[] }
  | { operation: "streamFinish"; sessionId: string }
  | { operation: "stop"; sessionId: string };

export interface BumiBoxReadAloudResult {
  /** Stop only. Number of 16 kHz samples paced by the desktop for this segment. */
  playedSamples?: number;
  status: "ready" | "completed" | "stopped" | "failed" | "unavailable";
  message: string;
}

export type LaunchIntent = { id: string } & (
  { kind: "first-launch" | "onboarding" }
  | { kind: "join-team"; invitation: { teamKey: string; name: string } }
);

export interface RootGrant {
  id: string;
  name: string;
  path?: string;
}

export interface BrainFolderResult {
  root?: RootGrant;
  path: string;
  name: string;
  exists: boolean;
  granted: boolean;
}

export interface GitStatus {
  installed: boolean;
  version: string;
  path: string;
  platform: string;
  canInstall: boolean;
}

export interface GitInstallResult {
  started: boolean;
  installed?: boolean;
  method?: string;
  message: string;
}

export interface RuntimeStatusSnapshot {
  engine?: string;
  id: string;
  port: number;
  state: "starting" | "running" | "attached" | "conflict" | "stopped" | "error";
  owner: "desktop" | "vscode-extension" | "local-helper" | "external" | "";
  pid: number;
  version: string;
  commit: string;
  builtAt: string;
  error: string;
  updateState: "idle" | "checking" | "downloading" | "verifying" | "unpacking" | "installing" | "restarting" | "staged" | "error";
  updateProgress: number | null;
  updateError: string;
  latestVersion: string;
  latestBuiltAt: string;
  pendingVersion: string;
}

export interface UpdateComponentStatus {
  id: "mcp" | "desktop";
  title: string;
  installedVersion: string;
  runningVersion?: string;
  owner?: string;
  latestVersion: string;
  pendingVersion?: string;
  publishedAt: string;
  state: "idle" | "checking" | "downloading" | "verifying" | "unpacking" | "installing" | "restarting" | "ready" | "up-to-date" | "error";
  progress: number | null;
  canApply: boolean;
  stale: boolean;
  error: string;
  checkedAt?: string;
}

export interface UpdatesSnapshot {
  checking: boolean;
  checkedAt: string;
  mcp: UpdateComponentStatus;
  desktop: UpdateComponentStatus;
}

export interface DesktopStatus {
  readonly theme?: "light" | "dark";
  version: string;
  platform: string;
  arch: string;
  entryUrl: string;
  localSource: boolean;
  mcp: RuntimeStatusSnapshot;
  localModel: RuntimeStatusSnapshot;
  updates: UpdatesSnapshot;
  pageConnection?: PageConnectionSnapshot;
}

export interface PageConnectionSnapshot {
  phase: "idle" | "connecting" | "unavailable" | "ready";
  entryOrigin: string;
  localEntry: boolean;
  autoRetries: number;
  maxAutoRetries: number;
  error: string;
}

export interface ClassroomStatus {
  access: string;
  active: boolean;
  remote: boolean;
  robot: boolean;
  box: boolean;
  canDrive: boolean;
  warning: boolean;
  direction?: string;
}

export interface DesktopScreenshotDisplay {
  id: string;
  name: string;
  width: number;
  height: number;
  primary: boolean;
  current: boolean;
}

export interface AIChatDesktopBridge {
  getClassroomStatus?(): Promise<ClassroomStatus>;
  onClassroomStatusChanged?(callback: (status: ClassroomStatus) => void): () => void;
  enterClassroomPetMode?(): Promise<boolean>;
  openClassroomDevice?(device: "remote-voice" | "bumi-control"): Promise<boolean>;
  browserSurface(op: string, args?: Record<string, unknown>): Promise<unknown>;
  onBrowserSurface(callback: (payload: Record<string, unknown>) => void): () => void;
  readonly version: 1;
  readonly capabilities: DesktopCapabilities;
  getLaunchIntent?(options?: { acceptTeamInvitation?: boolean }): Promise<LaunchIntent | null>;
  acknowledgeLaunchIntent?(id: string): Promise<boolean>;
  onLaunchIntent?(callback: () => void): () => void;
  showPersonaNotification?(notice: { id: string; title: string; body: string }): Promise<void>;
  onPersonaNotificationClick?(callback: (id: string) => void): () => void;
  reportStartupSignIn(signedIn: boolean): Promise<boolean>;
  closeRemoteDialogue?(id: string): Promise<boolean>;
  bumiClassroom?(request: BumiClassroomRequest): Promise<BumiClassroomResult>;
  startBumiBoxMicrophone?(onEvent: (event: BumiBoxMicrophoneEvent) => void): Promise<{ stop(): Promise<void> } | null>;
  bumiBoxReadAloud?(request: BumiBoxReadAloudRequest): Promise<BumiBoxReadAloudResult>;
  captureScreenshot?(options?: { fullAccess?: true; displayId?: string }): Promise<DesktopScreenshot>;
  listScreenshotDisplays?(): Promise<DesktopScreenshotDisplay[]>;
  presentScreenshotEditor?(id: string, active: boolean, displayId?: string): Promise<boolean>;
  getScreenshotPermission?(): Promise<ScreenshotPermission>;
  setScreenshotPermission?(enabled: boolean): Promise<ScreenshotPermission>;
  revealPetApproval?(options?: { returnToPet?: boolean }): Promise<boolean>;
  presentPetCamera?(active: boolean): Promise<boolean>;
  returnToPetAfterApproval?(): Promise<boolean>;
  publishPetState(state: Record<string, unknown>): Promise<boolean>;
  petResult(result: Record<string, unknown>): Promise<boolean>;
  petAudio?(op: "start" | "activate" | "stop" | "ack", id: string, seq?: number): Promise<Record<string, unknown>>;
  onPetAudio?(callback: (payload: Record<string, unknown>) => void): () => void;
  onPetCommand(callback: (payload: Record<string, unknown>) => void): () => void;
  checkGit(): Promise<GitStatus>;
  installGit(): Promise<GitInstallResult>;
  roots(): Promise<RootGrant[]>;
  pickFolder(): Promise<RootGrant | null>;
  saveMarkdownExport?(fileName: string, base64url: string): Promise<boolean>;
  saveVideo?(fileName: string, bytes: ArrayBuffer): Promise<boolean>;
  defaultBrainFolder(prepare?: boolean, location?: "desktop"): Promise<BrainFolderResult>;
  revokeFolder(rootId: string): Promise<boolean>;
  file(op: string, args?: Record<string, unknown>): Promise<unknown>;
  terminal(op: string, args?: Record<string, unknown>): Promise<unknown>;
  status(): Promise<DesktopStatus>;
  checkUpdates(): Promise<UpdatesSnapshot>;
  installUpdate(): Promise<unknown>;
  onUpdateStatus(callback: (payload: UpdatesSnapshot) => void): () => void;
  runMenuCommand(id: string): Promise<boolean>;
  onFolderSelected(callback: (root: RootGrant) => void): () => void;
}

export interface DesktopPetBridge {
  action(name: string, args?: Record<string, unknown>): Promise<Record<string, unknown> | null>;
  subscribe(callback: (state: Record<string, unknown>) => void): () => void;
}

export interface UpdatesWindowBridge {
  status(): Promise<UpdatesSnapshot>;
  check(): Promise<UpdatesSnapshot>;
  mcp(): Promise<UpdatesSnapshot>;
  desktop(): Promise<UpdatesSnapshot>;
  subscribe(callback: (snapshot: UpdatesSnapshot) => void): () => void;
}

declare global {
  interface Window {
    __AICHAT_PAGE_CONNECTION__?: {
      status(): Promise<DesktopStatus>;
      retry(automatic?: boolean): Promise<void>;
    };
    aichatDesktop?: AIChatDesktopBridge;
    desktopPet?: DesktopPetBridge;
    updates?: UpdatesWindowBridge;
    __AICHAT_DESKTOP_BOOTSTRAP__?: {
      platform: string;
      iconDataUrl: string;
      menus: Array<{ id: string; label: string }>;
      hostCommands: string[];
      pageCommands?: string[];
      entryUrl?: string;
      classroomToolbar?: boolean;
    };
  }
}

export interface DesktopScreenshot {
  content: [{type: "text"; text: string}, {type: "image"; mimeType: "image/jpeg"; data: string}];
}
export interface ScreenshotPermission {
  alwaysAllowScreenshots: boolean;
  pending: boolean;
}
