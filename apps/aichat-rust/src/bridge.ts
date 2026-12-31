import { Channel, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  AIChatDesktopBridge,
  ClassroomStatus,
  BrainFolderResult,
  BumiBoxMicrophoneEvent,
  BumiBoxReadAloudRequest,
  BumiBoxReadAloudResult,
  BumiClassroomRequest,
  BumiClassroomResult,
  DesktopCapabilities,
  DesktopStatus,
  DesktopScreenshot,
  DesktopScreenshotDisplay,
  ScreenshotPermission,
  GitInstallResult,
  GitStatus,
  LaunchIntent,
  RootGrant,
  UpdatesSnapshot,
} from "./types";

// 与 `apps/aichat-desktop` 的 `preload.cjs` / `menu.rs` 保持一致的无前缀 id。
const ALLOWED_HOST_COMMANDS = new Set([
  "open-folder",
  "reload",
  "check-updates",
  "toggle-login",
  "quit",
  "undo",
  "redo",
  "cut",
  "copy",
  "paste",
  "remote-voice",
  "bumi-classroom",
  "bumi-control",
  "select-all",
  "zoom-in",
  "zoom-out",
  "zoom-reset",
  "fullscreen",
  "mcp-status",
  "mcp-dashboard",
  "mcp-restart",
  "open-browser",
  "local-source",
  "published-site",
  "close-window",
  "toggle-pet",
  "open-keepwork",
]);

/** 页面命令：由 AIChat 页面自行执行，桌面进程只投递。 */
export const PAGE_COMMANDS = [
  "new-chat",
  "toggle-sidebar",
  "toggle-files",
  "open-settings",
  "experience-simple",
  "experience-professional",
  "theme-light",
  "theme-dark",
] as const;

export function installAIChatDesktopBridge(launchCapability = ""): AIChatDesktopBridge | null {
  if (window !== window.top) return null;
  if (window.aichatDesktop) return window.aichatDesktop;

  const launchDocument = globalThis.crypto?.randomUUID?.() || "";
  const launchEnabled = (() => {
    if (!launchCapability || !launchDocument || window.__AICHAT_PAGE_CONNECTION__) return false;
    try {
      const current = new URL(window.location.href);
      const entry = new URL(window.__AICHAT_DESKTOP_BOOTSTRAP__?.entryUrl || "https://keepwork.com/chat");
      return !current.username && !current.password && (
        (current.origin === entry.origin && current.pathname === entry.pathname)
        || (current.origin === "https://keepwork.com" && current.pathname === "/chat")
        || (current.protocol === "http:" && ["127.0.0.1", "localhost"].includes(current.hostname)
          && current.pathname.endsWith("/AIChat.html")));
    } catch { return false; }
  })();

  const capabilities: DesktopCapabilities = Object.freeze({
    files: true,
    markdownExportVersion: 1,
    videoSaveVersion: 1,
    terminal: true,
    defaultBrainFolder: true,
    desktopBrainFolderVersion: 1,
    gitSetup: true,
    floatingPet: true,
    ...(launchEnabled && ["darwin", "win32"].includes(window.__AICHAT_DESKTOP_BOOTSTRAP__?.platform ?? "") ? { classroomTeacherVersion: 1 as const } : {}),
    petReplyPresentationVersion: 1,
    petStreamingSpeechVersion: 1,
    petSpeechProgressVersion: 1,
    ...(["darwin", "win32"].includes(window.__AICHAT_DESKTOP_BOOTSTRAP__?.platform ?? "") ? { remoteNarrationPauseVersion: 1 as const } : {}),
    startupSignIn: true,
    ...(launchEnabled && ["darwin", "win32"].includes(window.__AICHAT_DESKTOP_BOOTSTRAP__?.platform || "") ? { desktopScreenshotVersion: 1 as const, desktopScreenshotFullAccessVersion: 1 as const, desktopScreenshotToolPolicyVersion: 1 as const, desktopScreenshotPresentationVersion: 1 as const, desktopScreenshotDisplaysVersion: 1 as const, bumiClassroomVersion: 1 as const, bumiBoxReadAloudVersion: 1 as const, bumiBoxReadAloudStreamVersion: 1 as const, bumiBoxSpeechGestureVersion: 1 as const, bumiBoxMicrophoneVersion: 1 as const, bumiCountedWalkVersion: 1 as const, bumiWalkIntentVersion: 1 as const } : {}),
    ...(launchEnabled && window.__AICHAT_DESKTOP_BOOTSTRAP__?.platform === "darwin" ? { petCameraPresentationVersion: 1 as const } : {}),
    ...(launchEnabled ? { launchIntents: true as const, petApprovalRevealVersion: 1 as const, petApprovalReturnVersion: 1 as const, personaNotificationsVersion: 1 as const } : {}),
    ...(["darwin", "win32"].includes(window.__AICHAT_DESKTOP_BOOTSTRAP__?.platform || "") ? { browserSurfaceVersion: 1 as const, remoteDialogueVersion: 1 as const, remotePhoneVersion: 1 as const, remotePhoneCaptionVersion: 1 as const, remotePhoneActivityVersion: 1 as const } : {}),
    ...(window.__AICHAT_DESKTOP_BOOTSTRAP__?.platform === "darwin" ? { browserSurfaceViewportVersion: 1 as const, browserSurfaceScaleVersion: 1 as const } : {}),
  });

  const petListeners = new Set<(payload: Record<string, unknown>) => void>();
  const classroomListeners = new Set<(status: ClassroomStatus) => void>();
  const launchListeners = new Set<() => void>();
  const personaNotificationListeners = new Set<(id: string) => void>();
  let launchLive = launchEnabled;
  window.addEventListener("pagehide", () => { launchLive = false; launchListeners.clear(); personaNotificationListeners.clear(); }, { once: true });
  const invokeLaunch = <T>(command: string, args: Record<string, unknown> = {}): Promise<T> => launchLive
    ? invoke<T>(command, { document: launchDocument, token: launchCapability, ...args })
    : Promise.reject(new Error("Launch document is no longer active"));
  const browserListeners = new Set<(payload: Record<string, unknown>) => void>();
  void listen<Record<string, unknown>>("aichat-desktop:browser-surface", (event) => {
    for (const cb of browserListeners) { try { cb(event.payload); } catch {} }
  });
  window.addEventListener("__aichat_desktop_event__", ((event: CustomEvent) => {
    if (event.detail?.event === "persona-notification-click" && launchLive && event.detail.payload?.document === launchDocument) {
      for (const cb of personaNotificationListeners) { try { cb(event.detail.payload.id); } catch {} }
      return;
    }
    if (event.detail?.event === "launch-intent" && launchLive) {
      for (const cb of launchListeners) { try { cb(); } catch {} }
      return;
    }
    if (event.detail?.event === "classroom-status" && launchLive) {
      for (const cb of classroomListeners) { try { cb(event.detail.payload); } catch {} }
      return;
    }
    if (event.detail?.event !== "browser-surface") return;
    for (const cb of browserListeners) { try { cb(event.detail.payload); } catch {} }
  }) as EventListener);
  const updateListeners = new Set<(payload: UpdatesSnapshot) => void>();
  const folderListeners = new Set<(root: RootGrant) => void>();

  void listen<Record<string, unknown>>("aichat-desktop:pet-command", (event) => {
    for (const cb of petListeners) {
      try {
        cb(event.payload);
      } catch {
        // Ignore listener error
      }
    }
  });

  void listen<UpdatesSnapshot>("aichat-desktop:update-status", (event) => {
    for (const cb of updateListeners) {
      try {
        cb(event.payload);
      } catch {
        // Ignore listener error
      }
    }
  });

  void listen<RootGrant>("aichat-desktop:folder-selected", (event) => {
    for (const cb of folderListeners) {
      try {
        cb(event.payload);
      } catch {
        // Ignore listener error
      }
    }
  });

  void listen<Record<string, unknown>>("aichat-desktop:menu-message", (event) => {
    window.postMessage(
      {
        channel: "aichat.desktop-menu.v1",
        ...event.payload,
      },
      window.location.origin
    );
  });

  const bridge: AIChatDesktopBridge = Object.freeze({
    version: 1,
    capabilities,
    ...(capabilities.classroomTeacherVersion === 1 ? {
      getClassroomStatus: () => invokeLaunch<ClassroomStatus>("desktop_teacher_session", { operation: "status" }),
      enterClassroomPetMode: () => invokeLaunch<boolean>("desktop_teacher_session", { operation: "enter" }),
      openClassroomDevice: (operation: "remote-voice" | "bumi-control") =>
        ["remote-voice","bumi-control"].includes(operation) ? invokeLaunch<boolean>("desktop_teacher_session", { operation }) : Promise.resolve(false),
      onClassroomStatusChanged(callback: (status: ClassroomStatus) => void) {
        classroomListeners.add(callback);
        return () => { classroomListeners.delete(callback); };
      },
    } : {}),
    ...(capabilities.petCameraPresentationVersion === 1 ? {
      presentPetCamera: (active: boolean): Promise<boolean> => invokeLaunch("desktop_present_pet_camera", { active }),
    } : {}),
    ...(capabilities.bumiClassroomVersion === 1 ? {
      bumiClassroom: async (request: BumiClassroomRequest): Promise<BumiClassroomResult> => {
        const result = await invokeLaunch<BumiClassroomResult>("desktop_bumi_classroom", { request });
        if (!launchLive) throw new Error("Classroom document is no longer active");
        return result;
      },
    } : {}),
    ...(capabilities.bumiBoxMicrophoneVersion === 1 ? {
      async startBumiBoxMicrophone(onEvent: (event: BumiBoxMicrophoneEvent) => void) {
        const sessionId = crypto.randomUUID();
        const events = new Channel<BumiBoxMicrophoneEvent>();
        events.onmessage = onEvent;
        const started = await invokeLaunch<boolean>("bumi_box_microphone", { sessionId, events });
        if (!started) return null;
        let stopping: Promise<void> | undefined;
        return {
          stop() {
            events.onmessage = () => {};
            stopping ??= invokeLaunch<boolean>("bumi_box_microphone", { sessionId }).then(() => {});
            return stopping;
          },
        };
      },
    } : {}),
    ...(capabilities.bumiBoxReadAloudVersion === 1 ? {
      bumiBoxReadAloud: (request: BumiBoxReadAloudRequest): Promise<BumiBoxReadAloudResult> =>
        invokeLaunch("bumi_box_read_aloud", { request }),
    } : {}),
    ...(capabilities.desktopScreenshotVersion === 1 ? {
      captureScreenshot: async (options?: { fullAccess?: true; displayId?: string }): Promise<DesktopScreenshot> => {
        const shot = await invokeLaunch<DesktopScreenshot>("desktop_capture_screenshot", {
          ...options?.fullAccess === true && { fullAccess: true },
          ...typeof options?.displayId === "string" && { displayId: options.displayId },
        });
        if (!launchLive) throw new Error("Screenshot document is no longer active");
        return shot;
      },
      getScreenshotPermission: (): Promise<ScreenshotPermission> => invokeLaunch("desktop_get_screenshot_permission"),
      setScreenshotPermission: (enabled: boolean): Promise<ScreenshotPermission> => invokeLaunch("desktop_set_screenshot_permission", { enabled }),
    } : {}),
    ...(capabilities.desktopScreenshotPresentationVersion === 1 ? {
      presentScreenshotEditor: (id: string, active: boolean, displayId?: string): Promise<boolean> =>
        invokeLaunch("desktop_present_screenshot_editor", { id, active, ...typeof displayId === "string" && { displayId } }),
    } : {}),
    ...(capabilities.desktopScreenshotDisplaysVersion === 1 ? {
      listScreenshotDisplays: (): Promise<DesktopScreenshotDisplay[]> => invokeLaunch("desktop_list_screenshot_displays"),
    } : {}),
    ...(launchEnabled ? {
      showPersonaNotification: ({ id, title, body }: { id: string; title: string; body: string }): Promise<void> =>
        invokeLaunch("desktop_show_persona_notification", { id, title, body }),
      onPersonaNotificationClick: (callback: (id: string) => void): (() => void) => {
        if (typeof callback !== "function") return () => {};
        personaNotificationListeners.add(callback);
        return () => { personaNotificationListeners.delete(callback); };
      },
      revealPetApproval: (options?: { returnToPet?: boolean }): Promise<boolean> =>
        invokeLaunch("desktop_reveal_pet_approval", options?.returnToPet === true ? { returnToPet: true } : {}),
      returnToPetAfterApproval: (): Promise<boolean> => invokeLaunch("desktop_return_to_pet_after_approval"),
      getLaunchIntent: (options?: { acceptTeamInvitation?: boolean }): Promise<LaunchIntent | null> =>
        invokeLaunch("desktop_get_launch_intent", options?.acceptTeamInvitation === true ? { acceptTeamInvitation: true } : {}),
      acknowledgeLaunchIntent: (id: string): Promise<boolean> => invokeLaunch("desktop_acknowledge_launch_intent", { id: String(id || "") }),
      onLaunchIntent: (callback: () => void): (() => void) => {
        if (typeof callback !== "function") return () => {};
        launchListeners.add(callback);
        return () => { launchListeners.delete(callback); };
      },
    } : {}),
    browserSurface(op: string, args: Record<string, unknown> = {}): Promise<unknown> {
      return invoke("desktop_browser_surface", { op, args });
    },
    onBrowserSurface(callback: (payload: Record<string, unknown>) => void): () => void {
      browserListeners.add(callback);
      return () => { browserListeners.delete(callback); };
    },
    reportStartupSignIn(signedIn: boolean): Promise<boolean> {
      return invoke<boolean>("desktop_report_startup_signin", { signedIn: !!signedIn });
    },
    closeRemoteDialogue(id: string): Promise<boolean> { return invoke("remote_voice_dialogue_closed", { id }); },
    publishPetState(state: Record<string, unknown>): Promise<boolean> {
      return invoke<boolean>("desktop_publish_pet_state", { state: state || {} });
    },
    petResult(result: Record<string, unknown>): Promise<boolean> {
      return invoke<boolean>("desktop_pet_result", { result: result || {} });
    },
    onPetCommand(callback: (payload: Record<string, unknown>) => void): () => void {
      if (typeof callback !== "function") return () => {};
      petListeners.add(callback);
      return () => {
        petListeners.delete(callback);
      };
    },
    checkGit(): Promise<GitStatus> {
      return invoke<GitStatus>("desktop_check_git");
    },
    installGit(): Promise<GitInstallResult> {
      return invoke<GitInstallResult>("desktop_install_git");
    },
    roots(): Promise<RootGrant[]> {
      return invoke<RootGrant[]>("desktop_roots");
    },
    pickFolder(): Promise<RootGrant | null> {
      return invoke<RootGrant | null>("desktop_pick_folder");
    },
    saveMarkdownExport(fileName: string, data: string): Promise<boolean> {
      return invoke("desktop_save_markdown_export", { fileName, data });
    },
    saveVideo(fileName: string, bytes: ArrayBuffer): Promise<boolean> {
      return invoke("desktop_save_video", bytes, { headers: {
        "x-video-name": btoa(String.fromCharCode(...new TextEncoder().encode(fileName))),
        "x-video-size": String(bytes.byteLength),
      } });
    },
    defaultBrainFolder(prepare = false, location?: "desktop"): Promise<BrainFolderResult> {
      return invoke<BrainFolderResult>("desktop_default_brain_folder", {
        prepare: !!prepare,
        ...(location === undefined ? {} : { location }),
      });
    },
    revokeFolder(rootId: string): Promise<boolean> {
      return invoke<boolean>("desktop_revoke_folder", { rootId: String(rootId || "") });
    },
    file(op: string, args: Record<string, unknown> = {}): Promise<unknown> {
      return invoke<unknown>("desktop_file", {
        op: String(op || ""),
        args: args || {},
      });
    },
    terminal(op: string, args: Record<string, unknown> = {}): Promise<unknown> {
      return invoke<unknown>("desktop_terminal", {
        op: String(op || ""),
        args: args || {},
      });
    },
    status(): Promise<DesktopStatus> {
      return invoke<DesktopStatus>("desktop_status");
    },
    checkUpdates(): Promise<UpdatesSnapshot> {
      return invoke<UpdatesSnapshot>("desktop_check_updates");
    },
    installUpdate(): Promise<unknown> {
      return invoke<unknown>("desktop_install_update");
    },
    onUpdateStatus(callback: (payload: UpdatesSnapshot) => void): () => void {
      if (typeof callback !== "function") return () => {};
      updateListeners.add(callback);
      return () => {
        updateListeners.delete(callback);
      };
    },
    runMenuCommand(id: string): Promise<boolean> {
      const commandId = String(id || "");
      if (!ALLOWED_HOST_COMMANDS.has(commandId)) {
        return Promise.reject(new Error(`Unsupported menu command: ${commandId}`));
      }
      return invoke<boolean>("desktop_run_menu_command", { id: commandId });
    },
    onFolderSelected(callback: (root: RootGrant) => void): () => void {
      if (typeof callback !== "function") return () => {};
      folderListeners.add(callback);
      return () => {
        folderListeners.delete(callback);
      };
    },
  });

  Object.defineProperty(window, "aichatDesktop", {
    value: bridge,
    writable: false,
    configurable: false,
    enumerable: true,
  });

  return bridge;
}
