use crate::menu::{top_menu_bar_labels, HOST_COMMANDS, PAGE_COMMANDS};
use base64::Engine;
use serde_json::json;

/// Generates the main-frame initialization script injected into `KeepWork 第二大脑` (`main` window).
/// - Strict guard: never executes in subframes (`window !== window.top`) or untrusted pages.
/// - Injects the 34px closed-Shadow-DOM `#keepwork-desktop-titlebar` with K icon, inline menus,
///   centered title, address pill, SVG refresh button, and CSS theme variable observer.
/// - Installs the frozen `window.aichatDesktop` v1 bridge with all capabilities and methods.
pub fn build_main_window_init_script(platform: &str, icon_data_url: &str) -> String {
    build_main_window_init_script_for_entry(platform, icon_data_url, crate::security::ENTRY)
}

pub fn build_main_window_init_script_for_entry(
    platform: &str,
    icon_data_url: &str,
    entry_url: &str,
) -> String {
    build_main_window_init_script_with_launch_capability(platform, icon_data_url, entry_url, "")
}

pub fn build_main_window_init_script_with_launch_capability(
    platform: &str,
    icon_data_url: &str,
    entry_url: &str,
    launch_capability: &str,
) -> String {
    // Only origin/path is needed for early appearance. Do not expose an entry's
    // query, fragment or credentials through the public bootstrap object.
    let entry = url::Url::parse(entry_url)
        .ok()
        .filter(|url| !crate::security::has_credentials(url))
        .map(|mut url| {
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        })
        .unwrap_or_else(|| crate::security::ENTRY.to_string());
    let bumi_sheet = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../src/assets/bumi-pet.svg"));
    let bumi_still = base64::engine::general_purpose::STANDARD
        .encode(include_bytes!("../../src/assets/bumi-pet-still.webp"));
    let bootstrap = json!({
        "platform": platform,
        "iconDataUrl": icon_data_url,
        "menus": top_menu_bar_labels(),
        "petScales": crate::pet::ALLOWED_SCALES,
        "hostCommands": HOST_COMMANDS,
        "pageCommands": PAGE_COMMANDS,
        "entryUrl": entry,
        "classroomToolbar": true,
    });

    let chat_pet_appearance =
        include_str!("../../src/chatPetAppearance.js").replacen("export function", "function", 1);
    let chat_pet_size_menu =
        include_str!("../../src/chatPetSizeMenu.js").replacen("export function", "function", 1);
    let menu_chrome =
        include_str!("../../src/menuChrome.js").replacen("export function", "function", 1);
    let classroom_toolbar =
        include_str!("../../src/classroomToolbar.js").replacen("export function", "function", 1);
    let bumi_action_voice =
        include_str!("../../src/bumiActionVoice.js").replacen("export function", "function", 1);

    let chrome_theme =
        include_str!("../../src/chromeTheme.js").replacen("export function", "function", 1);
    let page_theme =
        include_str!("../../src/pageTheme.js").replacen("export function", "function", 1);
    let local_mcp_fetch =
        include_str!("../../src/localMcpFetch.js").replacen("export function", "function", 1);

    format!(
        r#"(() => {{
  if (window !== window.top) return;
  const bootstrap = {bootstrap};
  const launchCapability = {launch_capability};
  {menu_chrome}
  {classroom_toolbar}
  {bumi_action_voice}
  {chrome_theme}
  {page_theme}
  {local_mcp_fetch}
  {chat_pet_appearance}
  {chat_pet_size_menu}
  installLocalMcpFetch(bootstrap);
  installPageTheme(bootstrap.entryUrl);
  window.__AICHAT_DESKTOP_BOOTSTRAP__ = bootstrap;

  // Native desktop chrome should not be text-selectable. Inputs, the composer
  // and ordinary/persona messages stay selectable for native copy/paste.
  const mountInputGuard = () => {{
    if (document.getElementById("keepwork-desktop-input-guard")) return;
    const guardStyle = document.createElement("style");
    guardStyle.id = "keepwork-desktop-input-guard";
    guardStyle.textContent = `
      html, body, body * {{ -webkit-user-select: none !important; user-select: none !important; }}
      body input, body textarea, body select,
      body [contenteditable]:not([contenteditable="false"]),
      body [contenteditable]:not([contenteditable="false"]) *,
      body .chat-msg-bubble, body .chat-msg-bubble *,
      body .persona-message, body .persona-message *,
      body .md-body, body .md-body *,
      body pre, body pre *, body code {{
        -webkit-user-select: text !important; user-select: text !important;
      }}
    `;
    (document.head || document.documentElement).appendChild(guardStyle);
  }};
  if (document.documentElement) mountInputGuard();
  if (document.readyState === "loading") {{
    document.addEventListener("DOMContentLoaded", mountInputGuard, {{ once: true }});
  }}

  // Suppress the native/webview context menu on app chrome; keep the edit menu
  // on text fields and message bodies where copy/paste is meaningful.
  document.addEventListener("contextmenu", (event) => {{
    const target = event.target;
    if (target && target.closest
        && target.closest('input, textarea, select, [contenteditable]:not([contenteditable="false"]), .chat-msg-bubble, .persona-message, .md-body, pre, code')) return;
    event.preventDefault();
  }}, true);

  const invoke = (cmd, args = {{}}, options) => {{
    if (window.__TAURI_INTERNALS__ && typeof window.__TAURI_INTERNALS__.invoke === "function") {{
      return window.__TAURI_INTERNALS__.invoke(cmd, args, options);
    }}
    return Promise.reject(new Error("Tauri IPC is unavailable in this context"));
  }};

  const classroomListeners = new Set();
  const petListeners = new Set();
  // Older pages slice UTF-16 previews at code-unit boundaries. WebView2 can
  // stringify an unpaired surrogate, but Rust rejects the entire IPC payload.
  function petWireValue(value) {{
    if (typeof value === "string") return value.replace(/[\uD800-\uDFFF]/gu, "\uFFFD");
    if (!value || typeof value !== "object") return value;
    let result = value;
    for (const key of Object.keys(value)) {{
      const next = petWireValue(value[key]);
      if (next !== value[key]) {{
        if (result === value) result = Array.isArray(value) ? value.slice() : {{ ...value }};
        result[key] = next;
      }}
    }}
    return result;
  }}
  const petAudioListeners = new Set();
  const petAudioDocument = globalThis.crypto?.randomUUID?.() || "";
  Object.defineProperty(window, "__AICHAT_PET_AUDIO_DOCUMENT__", {{ value: petAudioDocument }});
  const updateListeners = new Set();
  const folderListeners = new Set();
  const browserListeners = new Set();
  const launchListeners = new Set();
  const personaNotificationListeners = new Set();
  const launchDocument = globalThis.crypto?.randomUUID?.() || "";
  const chatPage = (() => {{
    if (window.__AICHAT_PAGE_CONNECTION__) return false;
    try {{
      const current = new URL(window.location.href);
      const entry = new URL(bootstrap.entryUrl || "https://keepwork.com/chat");
      return !current.username && !current.password && (
        (current.origin === entry.origin && current.pathname === entry.pathname)
        || (current.origin === "https://keepwork.com" && current.pathname === "/chat")
        || (current.protocol === "http:" && ["127.0.0.1", "localhost"].includes(current.hostname)
          && current.pathname.endsWith("/AIChat.html")));
    }} catch {{ return false; }}
  }})();
  if (chatPage) {{
    installClientPetVisibility();
    installChatPetSizeMenu(bootstrap.petScales);
  }}
  const launchEnabled = !!launchCapability && !!launchDocument && chatPage;
  let launchLive = launchEnabled;
  let webChatClick = false;
  let webAction = null;
  let wechatClickUntil = 0;
  let wechatSubmitUntil = 0;
  let wechatPictureFolderClick = null;
  let wechatVideoClick = null;
  let wechatVisual = null;
  if (launchEnabled && ["win32","darwin"].includes(bootstrap.platform)) {{
    window.addEventListener("click", event => {{
      webAction = event.isTrusted && event.target?.closest?.("button[data-wechat-action]")?.dataset.wechatAction;
      setTimeout(() => {{ webAction = null; }});
      webChatClick = !!(event.isTrusted && event.target?.closest?.('button[data-wechat-web]'));
      setTimeout(() => {{ webChatClick = false; }});
      wechatClickUntil = event.isTrusted && event.target?.closest?.('button[data-act="wechat"],button[data-wechat-connect]')
        ? performance.now() + 15000 : 0;
      wechatSubmitUntil = event.isTrusted && event.target?.closest?.('button[data-wechat-submit]')
        ? performance.now() + 1500 : 0;
      const folder = event.isTrusted && event.target?.closest?.('button[data-wechat-picture-folder]');
      const video = event.isTrusted && event.target?.closest?.('button[data-wechat-video]');
      wechatVideoClick = video ? {{ op:video.dataset.wechatVideo, until:performance.now()+1500 }} : null;
      wechatPictureFolderClick = folder ? {{
        op: folder.dataset.wechatPictureFolder === "pick-save" ? "pick-save" : "pick",
        until: performance.now() + 1500
      }} : null;
      const operation = event.isTrusted && event.target?.closest?.("button[data-wechat-visual]")?.dataset?.wechatVisual;
      wechatVisual = operation ? {{ operation, until:performance.now()+1500 }} : null;
    }}, true);
  }}
  window.addEventListener("pagehide", () => {{ launchLive = false; launchListeners.clear(); personaNotificationListeners.clear(); }}, {{ once: true }});
  const invokeLaunch = (command, args = {{}}) => launchLive
    ? invoke(command, {{ document: launchDocument, token: launchCapability, ...args }})
    : Promise.reject(new Error("Launch document is no longer active"));
  const playActionCue = launchEnabled && ["darwin", "win32"].includes(bootstrap.platform)
    ? createBumiActionVoice(request => invokeLaunch("bumi_box_read_aloud", {{ request }}))
    : null;

  window.addEventListener("__aichat_desktop_event__", (e) => {{
    const detail = e.detail || {{}};
    if (detail.event === "launch-intent" && launchLive) {{
      for (const cb of launchListeners) {{ try {{ cb(); }} catch {{}} }}
    }} else if (detail.event === "persona-notification-click" && launchLive && detail.payload?.document === launchDocument) {{
      for (const cb of personaNotificationListeners) {{ try {{ cb(detail.payload.id); }} catch {{}} }}
    }} else if (detail.event === "browser-surface") {{
      for (const cb of browserListeners) {{ try {{ cb(detail.payload); }} catch {{}} }}
    }} else if (detail.event === "pet-appearance" && chatPage) {{
      setChatPetAppearance(detail.payload, "data:image/svg+xml;base64,{bumi_sheet}", "data:image/webp;base64,{bumi_still}");
    }} else if (detail.event === "bumi-action-menu" && chatPage) {{
      if (presentChatBumiActions(detail.payload, detail.source === "robot" ? "robot" : "simulator")) e.preventDefault();
    }} else if (detail.event === "bumi-action-cue" && launchLive && playActionCue) {{
      void playActionCue(detail.payload).catch(() => {{}});
    }} else if (detail.event === "classroom-status" && launchLive) {{
      for (const cb of classroomListeners) {{ try {{ cb(detail.payload); }} catch {{}} }}
    }} else if (detail.event === "pet-command") {{
      for (const cb of petListeners) {{ try {{ cb(detail.payload); }} catch {{}} }}
    }} else if (detail.event === "pet-audio") {{
      for (const cb of petAudioListeners) {{ try {{ cb(detail.payload); }} catch {{}} }}
    }} else if (detail.event === "update-status") {{
      for (const cb of updateListeners) {{ try {{ cb(detail.payload); }} catch {{}} }}
    }} else if (detail.event === "folder-selected") {{
      for (const cb of folderListeners) {{ try {{ cb(detail.payload); }} catch {{}} }}
    }} else if (detail.event === "menu-message") {{
      window.postMessage({{ channel: "aichat.desktop-menu.v1", ...(detail.payload || {{}}) }}, window.location.origin);
    }}
  }});

  const allowedHostCommands = new Set(bootstrap.hostCommands || []);
  const capabilities = Object.freeze({{
    files: true,
    markdownExportVersion: 1,
    videoSaveVersion: 1,
    terminal: true,
    defaultBrainFolder: true,
    desktopBrainFolderVersion: 1,
    gitSetup: true,
    floatingPet: true,
    ...(launchEnabled && ["darwin", "win32"].includes(bootstrap.platform) ? {{ classroomTeacherVersion: 1 }} : {{}}),
    petReplyPresentationVersion: 1,
    iframePetSendVersion: 1,
    remoteVoicePetSendVersion: 1,
    petStreamingSpeechVersion: 1,
    petSpeechProgressVersion: 1,
    ...(["darwin", "win32"].includes(bootstrap.platform) ? {{ remoteNarrationPauseVersion: 1 }} : {{}}),
    petDictationAudioVersion: 1,
    petVoiceAudioVersion: 1,
    startupSignIn: true,
    ...(launchEnabled && ["darwin", "win32"].includes(bootstrap.platform) ? {{ desktopScreenshotVersion: 1, desktopScreenshotFullAccessVersion: 1, desktopScreenshotToolPolicyVersion: 1, desktopScreenshotPresentationVersion: 1, desktopScreenshotDisplaysVersion: 1, bumiClassroomVersion: 1, bumiBoxReadAloudVersion: 1, bumiBoxReadAloudStreamVersion: 1, bumiBoxSpeechGestureVersion: 1, classroomLayoutVersion: 1, bumiCountedWalkVersion: 1, bumiWalkIntentVersion: 1 }} : {{}}),
    ...(launchEnabled && bootstrap.platform === "darwin" ? {{ petCameraPresentationVersion: 1, wechatWebVersion: 1, wechatInlineVersion: 1, wechatProfileVersion: 1, wechatActionVersion: 1, wechatPersonaVersion: 1, wechatLoginStateVersion: 1, wechatLoginEventsVersion: 1, wechatChatPickerVersion: 1, wechatAllowlistVersion: 1, wechatIncomingVersion: 1, wechatDiscussionVersion: 1, wechatMenuCutoutVersion: 1, wechatSessionsVersion: 1 }} : {{}}),
    ...(launchEnabled && bootstrap.platform === "win32" ? {{ wechatWindowsWebVersion: 1, wechatLoginStateVersion: 1, wechatActionVersion: 1, wechatPersonaVersion: 1, wechatChatPickerVersion: 1, wechatAllowlistVersion: 1, wechatIncomingVersion: 1, wechatDiscussionVersion: 1, wechatSessionsVersion: 1 }} : {{}}),
    ...(launchEnabled ? {{ launchIntents: true, petApprovalRevealVersion: 1, petApprovalReturnVersion: 1, personaNotificationsVersion: 1 }} : {{}}),
    ...(launchEnabled && ["win32","darwin"].includes(bootstrap.platform) ? {{ wechatConnectVersion: 1, wechatSubmitTextVersion: 1, wechatVisualVersion: 1 }} : {{}}),
    ...(launchEnabled && bootstrap.platform === "win32" ? {{ wechatImageOpenVersion: 1 }} : {{}}),
    ...(launchEnabled && bootstrap.platform === "win32" ? {{ wechatPictureFolderVersion: 1, wechatPictureSaveVersion: 1, wechatImageFetchVersion: 1, wechatVideoVersion: 1, wechatVideoAutoSaveVersion: 1 }} : {{}}),
    ...(["darwin", "win32"].includes(bootstrap.platform) ? {{ browserSurfaceVersion: 1, remoteDialogueVersion: 1, remotePhoneVersion: 1, remotePhoneCaptionVersion: 1, remotePhoneActivityVersion: 1 }} : {{}}),
    ...(bootstrap.platform === "darwin" ? {{ browserSurfaceViewportVersion: 1, browserSurfaceScaleVersion: 1 }} : {{}}),
  }});

  if (!window.aichatDesktop) {{
    const bridge = Object.freeze({{
      version: 1,
      capabilities,
      ...(capabilities.wechatActionVersion === 1 ? {{
        wechatAction: (session,op,text="",ticket="",recipient="",allowlist=[]) => {{
          if (!["stop","next","deliver","background-next","background-wait","background-deliver","background-skip"].includes(op) && (!webAction || webAction!==op)) return Promise.reject(new Error("请点击微信操作按钮"));
          webAction=null;
          return invokeLaunch("desktop_wechat_web", {{ session, action:{{op,text,ticket,recipient,allowlist}} }});
        }},
        wechatLoginState: session => invokeLaunch("desktop_wechat_web", {{ session, action:{{op:"login-state"}} }}),
      }} : {{}}),
      ...(capabilities.wechatWebVersion === 1 ? {{
        wechatLayout: (session,layout) => invokeLaunch("desktop_wechat_web", {{ session, layout, resize:true }}),
        wechatWeb: (session,layout,profile) => {{
          if (!webChatClick && !(layout && wechatClickUntil && performance.now() <= wechatClickUntil)) return Promise.reject(new Error("请点击微信网页版"));
          webChatClick = false;
          wechatClickUntil = 0;
          return invokeLaunch("desktop_wechat_web", {{ session, layout, profile }});
        }},
      }} : {{}}),
      ...(capabilities.wechatPictureFolderVersion === 1 ? {{
        wechatVideo: (op, args) => {{
          // Cleanup can only drop a pending copy and returns no media.
          if (op === "release") return invokeLaunch("desktop_wechat_video", {{ op, args }}).then(() => true);
          // UIA can move focus to WeChat while reading history. Only an
          // outstanding native refresh ticket permits these delayed writes.
          if (op === "auto-save" || op === "finish") {{
            if (!args?.ticket) return Promise.reject(new Error("刷新已结束"));
            return invokeLaunch("desktop_wechat_video", {{ op, args }});
          }}
          const gate = wechatVideoClick;
          wechatVideoClick = null;
          if (!["play","save","choose","forget","prepare"].includes(op) || !gate || gate.op !== op || performance.now() > gate.until)
            return Promise.reject(new Error("请点击微信视频操作按钮"));
          return invokeLaunch("desktop_wechat_video", {{ op, args }}).then(value =>
            op === "save" || op === "forget" ? true : value);
        }},
        wechatPictureFolder: (op, args) => {{
          if (!["pick", "pick-save", "get", "remove", "list", "read", "lookup", "save"].includes(op)) return Promise.reject(new Error("不支持的图片文件夹操作"));
          if (op === "pick" || op === "pick-save") {{
            const gate = wechatPictureFolderClick;
            wechatPictureFolderClick = null;
            if (!gate || gate.op !== op || performance.now() > gate.until) return Promise.reject(new Error("请点击选择微信大图文件夹"));
          }}
          return invokeLaunch("desktop_wechat_picture_folder", {{ op, args }});
        }},
      }} : {{}}),
      ...(capabilities.wechatConnectVersion === 1 ? {{
        wechatVisualClick: (owner,id,challenge,submit) => {{
          const gate=wechatVisual;
          wechatVisual=null;
          if (!gate || gate.operation!==submit.operation || performance.now()>gate.until) return Promise.reject(new Error("请重新点击微信会话操作"));
          return invokeLaunch("desktop_wechat_connect_click", {{owner,id,choice:"",challenge,submit}});
        }},
        wechatSubmitClick: (owner, id, challenge, submit) => {{
          if (submit.operation) return Promise.reject(new Error("请点击直接发送"));
          if (!wechatSubmitUntil || performance.now() > wechatSubmitUntil) return Promise.reject(new Error("请点击直接发送"));
          wechatSubmitUntil = 0;
          return invokeLaunch("desktop_wechat_connect_click", {{ owner, id, choice:"", challenge, submit }});
        }},
        wechatConnectClick: (owner, id, choice, challenge) => {{
          if (!wechatClickUntil || performance.now() > wechatClickUntil) return Promise.reject(new Error("请重新点击微信"));
          wechatClickUntil = 0;
          return invokeLaunch("desktop_wechat_connect_click", {{ owner, id, choice, challenge }});
        }},
      }} : {{}}),
      ...(capabilities.classroomTeacherVersion === 1 ? {{
        getClassroomStatus: () => invokeLaunch("desktop_teacher_session", {{ operation: "status" }}),
        enterClassroomPetMode: () => invokeLaunch("desktop_teacher_session", {{ operation: "enter" }}),
        openClassroomDevice: (operation) => ["remote-voice","bumi-control"].includes(operation)
          ? invokeLaunch("desktop_teacher_session", {{ operation }}) : Promise.resolve(false),
        onClassroomStatusChanged(callback) {{
          classroomListeners.add(callback);
          return () => classroomListeners.delete(callback);
        }},
      }} : {{}}),
      ...(capabilities.petCameraPresentationVersion === 1 ? {{
        presentPetCamera: (active) => invokeLaunch("desktop_present_pet_camera", {{ active }}),
      }} : {{}}),
      ...(capabilities.bumiClassroomVersion === 1 ? {{
        bumiClassroom: async (request) => {{
          const result = await invokeLaunch("desktop_bumi_classroom", {{ request }});
          if (!launchLive) throw new Error("Classroom document is no longer active");
          return result;
        }},
      }} : {{}}),
      ...(capabilities.bumiBoxReadAloudVersion === 1 ? {{
        bumiBoxReadAloud: (request) => invokeLaunch("bumi_box_read_aloud", {{ request }}),
      }} : {{}}),
      ...(capabilities.desktopScreenshotVersion === 1 ? {{
        captureScreenshot: async (options) => {{
          const shot = await invokeLaunch("desktop_capture_screenshot", {{
            ...options?.fullAccess === true && {{ fullAccess: true }},
            ...typeof options?.displayId === "string" && {{ displayId: options.displayId }},
          }});
          if (!launchLive) throw new Error("Screenshot document is no longer active");
          return shot;
        }},
        getScreenshotPermission: () => invokeLaunch("desktop_get_screenshot_permission"),
        setScreenshotPermission: (enabled) => invokeLaunch("desktop_set_screenshot_permission", {{ enabled }}),
      }} : {{}}),
      ...(capabilities.desktopScreenshotPresentationVersion === 1 ? {{
        presentScreenshotEditor: (id, active, displayId) => invokeLaunch("desktop_present_screenshot_editor",
          {{ id, active, ...typeof displayId === "string" && {{ displayId }} }}),
      }} : {{}}),
      ...(capabilities.desktopScreenshotDisplaysVersion === 1 ? {{
        listScreenshotDisplays: () => invokeLaunch("desktop_list_screenshot_displays"),
      }} : {{}}),
      ...(launchEnabled ? {{
        showPersonaNotification: ({{ id, title, body }}) => invokeLaunch("desktop_show_persona_notification", {{ id, title, body }}),
        onPersonaNotificationClick: (cb) => {{
          if (typeof cb !== "function") return () => {{}};
          personaNotificationListeners.add(cb);
          return () => personaNotificationListeners.delete(cb);
        }},
        revealPetApproval: (options) => invokeLaunch("desktop_reveal_pet_approval", options?.returnToPet === true ? {{ returnToPet: true }} : {{}}),
        returnToPetAfterApproval: () => invokeLaunch("desktop_return_to_pet_after_approval"),
        getLaunchIntent: (options) => invokeLaunch("desktop_get_launch_intent", options?.acceptTeamInvitation === true ? {{ acceptTeamInvitation: true }} : {{}}),
        acknowledgeLaunchIntent: (id) => invokeLaunch("desktop_acknowledge_launch_intent", {{ id: String(id || "") }}),
        onLaunchIntent: (cb) => {{
          if (typeof cb !== "function") return () => {{}};
          launchListeners.add(cb);
          return () => launchListeners.delete(cb);
        }},
      }} : {{}}),
      browserSurface: (op, args = {{}}) => invoke("desktop_browser_surface", {{ op: String(op || ""), args: args || {{}} }}),
      onBrowserSurface: (cb) => {{
        if (typeof cb !== "function") return () => {{}};
        browserListeners.add(cb);
        return () => browserListeners.delete(cb);
      }},
      reportStartupSignIn: (signedIn) => invoke("desktop_report_startup_signin", {{ signedIn: !!signedIn }}),
      ...(capabilities.classroomLayoutVersion === 1 ? {{
        classroomLayoutResult: (result) => invoke("bumi_classroom_layout_result", {{ result: result || {{}} }}),
      }} : {{}}),
      closeRemoteDialogue: (id) => invoke("remote_voice_dialogue_closed", {{ id }}),
      publishPetState: (state, options) => invoke("desktop_publish_pet_state", {{ state: petWireValue(state || {{}}), document: petAudioDocument, handoff: options?.handoff === true }}),
      handoffRemoteVoice: (context, text) => invoke("desktop_remote_voice_handoff", {{ context, text }}),
      petResult: (result) => invoke("desktop_pet_result", {{ result: result || {{}} }}),
      petAudio: (op, id, seq) => invoke("desktop_pet_audio", {{ op: String(op || ""), id: String(id || ""), ...(seq == null ? {{}} : {{ seq }}), document: petAudioDocument }}),
      onPetAudio: (cb) => {{
        if (typeof cb !== "function") return () => {{}};
        petAudioListeners.add(cb);
        return () => petAudioListeners.delete(cb);
      }},
      onPetCommand: (cb) => {{
        if (typeof cb !== "function") return () => {{}};
        petListeners.add(cb);
        return () => petListeners.delete(cb);
      }},
      checkGit: () => invoke("desktop_check_git"),
      installGit: () => invoke("desktop_install_git"),
      roots: () => invoke("desktop_roots"),
      pickFolder: () => invoke("desktop_pick_folder"),
      saveMarkdownExport: (fileName, data) => invoke("desktop_save_markdown_export", {{ fileName, data }}),
      saveVideo: (fileName, bytes) => invoke("desktop_save_video", bytes, {{ headers: {{
        "x-video-name": btoa(String.fromCharCode(...new TextEncoder().encode(fileName))),
        "x-video-size": String(bytes.byteLength),
      }} }}),
      defaultBrainFolder: (prepare = false, location) => invoke("desktop_default_brain_folder", {{ prepare: !!prepare, ...(location === undefined ? {{}} : {{ location }}) }}),
      revokeFolder: (rootId) => invoke("desktop_revoke_folder", {{ rootId: String(rootId || "") }}),
      file: (op, args = {{}}) => invoke("desktop_file", {{ op: String(op || ""), args: args || {{}} }}),
      terminal: (op, args = {{}}) => invoke("desktop_terminal", {{ op: String(op || ""), args: args || {{}} }}),
      status: () => invoke("desktop_status"),
      checkUpdates: () => invoke("desktop_check_updates"),
      installUpdate: () => invoke("desktop_install_update"),
      onUpdateStatus: (cb) => {{
        if (typeof cb !== "function") return () => {{}};
        updateListeners.add(cb);
        return () => updateListeners.delete(cb);
      }},
      runMenuCommand: (id) => {{
        const cmdId = String(id || "");
        if (!allowedHostCommands.has(cmdId)) {{
          return Promise.reject(new Error("Unsupported menu command: " + cmdId));
        }}
        return invoke("desktop_run_menu_command", {{ id: cmdId }});
      }},
      onFolderSelected: (cb) => {{
        if (typeof cb !== "function") return () => {{}};
        folderListeners.add(cb);
        return () => folderListeners.delete(cb);
      }},
    }});
    Object.defineProperty(window, "aichatDesktop", {{
      value: bridge,
      writable: false,
      configurable: false,
      enumerable: true,
    }});
  }}

  const mountChrome = () => {{
    if (document.getElementById("keepwork-desktop-titlebar")) return;
    const isMac = bootstrap.platform === "darwin" || bootstrap.platform === "macos";
    const isWindows = ["win32", "windows"].includes(bootstrap.platform);
    const host = document.createElement("div");
    host.id = "keepwork-desktop-titlebar";
    if (isMac) {{
      host.setAttribute("data-platform", "darwin");
    }}
    const shadow = host.attachShadow({{ mode: "closed" }});
    const style = document.createElement("style");
    style.textContent = `
      :host {{
        all: initial;
        position: fixed;
        inset: 0 0 auto 0;
        height: 34px;
        z-index: 2147483647;
        display: flex;
        align-items: center;
        justify-content: space-between;
        box-sizing: border-box;
        padding-left: 10px;
        font: 14px/1.4 system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
        color: var(--chrome-text, #1a1a2e);
        background: var(--chrome-bg, #f2f3f7);
        user-select: none;
        -webkit-user-select: none;
        -webkit-app-region: drag;
      }}
      :host::after {{
        content: "";
        position: absolute;
        left: var(--chrome-surface-start, 0px);
        right: 0;
        bottom: 0;
        height: 5px;
        pointer-events: none;
        background: linear-gradient(to top, color-mix(in srgb, var(--chrome-text, #1a1a2e) 7%, transparent), transparent);
      }}
      :host([data-platform="darwin"]) {{ padding-left: 80px; padding-right: 0; }}
      .left, .center, .right {{ display: flex; align-items: center; min-width: 0; height: 100%; }}
      .left {{ flex: none; gap: 2px; }}
      .right {{ flex: 1; min-width: max-content; justify-content: flex-end; }}
      .center {{ position: absolute; left: 50%; transform: translateX(-50%); gap: 8px; max-width: calc(100% - 448px); }}
      .icon {{ width: 18px; height: 18px; margin-left: 12px; margin-right: 2px; flex: none; pointer-events: none; display: block; line-height: 0; transform: none; object-fit: contain; }}
      button {{
        all: unset;
        box-sizing: border-box;
        display: inline-flex;
        align-items: center;
        justify-content: center;
        height: 26px;
        padding: 0 8px;
        border-radius: 5px;
        font: inherit;
        color: inherit;
        cursor: pointer;
        -webkit-app-region: no-drag;
      }}
      button:hover, button:focus-visible, button[aria-expanded="true"] {{ background: var(--chrome-hover, #e2e6ef); }}
      .title {{ font-weight: 600; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }}
      @media (max-width: 850px) {{
        :host {{ column-gap: 8px; }}
        .title {{ display: none; }}
        .center {{ position: static; transform: none; max-width: none; margin-inline: auto; }}
        :host(:not([data-platform="darwin"])) .left {{ flex-shrink: 1; overflow-x: auto; scrollbar-width: none; }}
        :host(:not([data-platform="darwin"])) .center {{ overflow: hidden; }}
        .right {{ flex: none; }}
        .right:empty {{ display: none; }}
      }}
      .address {{ display: block; min-width: 0; padding: 0 10px; height: 24px; border-radius: 4px; color: var(--chrome-address, #4a4a5a); background: var(--chrome-pill, #e2e6ef); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }}
      .refresh {{ flex: none; width: 28px; height: 28px; padding: 0; }}
      .refresh svg {{ width: 16px; height: 16px; stroke: currentColor; fill: none; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; }}
.window-controls{{
  display:flex;
  flex:none;
  height:34px;
  -webkit-app-region:no-drag;
}}
.window-controls button{{
  width:46px;
  height:34px;
  padding:0;
  border-radius:0;
}}
.window-controls button[data-window-action="close"]:hover{{
  color:#fff;
  background:#c42b1c;
}}
.window-controls svg{{
  width:12px;
  height:12px;
  fill:none;
  stroke:currentColor;
  stroke-width:1.2;
  pointer-events:none;
}}
@media (max-width:480px){{
  :host(:not([data-platform="darwin"])){{column-gap:4px;padding-left:6px;}}
  :host(:not([data-platform="darwin"])) .address{{display:none;}}
  .icon{{margin-left:4px;}}
  .left .menu-heading{{padding-inline:5px;}}
  .window-controls button{{width:26px;}}
}}
    `;

    const left = document.createElement("div");
    left.className = "left";
    if (!isMac) {{
      {{
        const img = document.createElement("span");
        img.className = "icon";
        img.setAttribute("aria-hidden", "true");
        img.innerHTML = `<svg xmlns="http://www.w3.org/2000/svg" width="18" height="18" viewBox="0 0 18 18" aria-hidden="true"><path d="M3.5 3h3v4.5L11 3h3.5L8.5 9l6 6H11L6.5 10.5V15H3.5z" fill="currentColor" opacity="0.72"/></svg>`;
        left.appendChild(img);
      }}

    }}

    const center = document.createElement("div");
    center.className = "center";
    const title = document.createElement("span");
    title.className = "title";
    title.textContent = "KeepWork 第二大脑";

    const address = document.createElement("button");
    address.type = "button";
    address.className = "address";
    address.title = "在默认浏览器中打开";
    const h = window.location.host || "keepwork.com";
    const p = window.location.pathname || "/chat";
    address.textContent = h.startsWith("127.0.0.1") ? h.replace("127.0.0.1", "localhost") : (h + (p === "/" ? "" : p));
    address.addEventListener("click", () => {{
      void invoke("desktop_titlebar_action", {{ action: "open-external", url: window.location.href }});
    }});

    const refresh = document.createElement("button");
    refresh.type = "button";
    refresh.className = "refresh";
    refresh.title = "刷新页面";
    refresh.innerHTML = '<svg viewBox="0 0 24 24"><path d="M21 12a9 9 0 1 1-2.64-6.36"/><polyline points="21 3 21 9 15 9"/></svg>';
    refresh.addEventListener("click", () => {{
      void invoke("desktop_titlebar_action", {{ action: "reload" }});
    }});

    const right = document.createElement("div");
    right.className = "right";

    center.append(title, address, refresh);
    shadow.append(style, left, center, right);

    // Keep both button groups in flow inside the shadow root. Page styles can reset host padding.
    const onLanguage = bootstrap.classroomToolbar ? mountClassroomToolbar({{
      host, right, shadow, invoke, bluetoothSupported: isMac || isWindows, preferRobotWifi: isWindows,
      deviceConnectToken: launchCapability,
    }}) : undefined;

  // Frameless Windows/Linux windows have no native caption buttons.
  if (!isMac) {{
    const controls = document.createElement("div");
    controls.className = "window-controls";
    for (const [action, label, path] of [
      ["minimize", "最小化", "M1 6h10"],
      ["toggle-maximize", "最大化或还原", "M1.5 1.5h9v9h-9z"],
      ["close", "关闭", "M1 1l10 10M11 1L1 11"],
    ]) {{
      const button = document.createElement("button");
      button.type = "button";
      button.setAttribute("data-window-action", action);
      button.setAttribute("aria-label", label);
      button.title = label;
      button.innerHTML = `<svg viewBox="0 0 12 12" aria-hidden="true"><path d="${{path}}"/></svg>`;
      button.addEventListener("click", () => {{
        void invoke("desktop_titlebar_action", {{ action }}).catch(() => {{}});
      }});
      controls.appendChild(button);
    }}
    right.append(controls);
  }}


    mountDesktopMenus({{ host, shadow, left, invoke, menus: isMac ? [] : (bootstrap.menus || []), nativeMenu: isMac, onLanguage }});

    let pendingMaximize = null;
    const isInteractive = (event) => {{
      const target = event.target;
      return !!target?.closest?.(
        "button, a, input, select, textarea, [role='button'], [role='menuitem'], [data-no-drag]"
      );
    }};
    const toggleMaximize = () => {{
      void invoke("desktop_titlebar_action", {{ action: "toggle-maximize" }}).catch(() => {{}});
    }};
    const handleDragMouseDown = (e) => {{
      if (e.button !== 0) return;
      // Keep the original target inside the closed shadow root. Bubbling would
      // retarget it to host and execute the gesture again (including on buttons).
      e.stopPropagation();
      pendingMaximize = null;
      if (isInteractive(e)) return;
      e.preventDefault();
      if (e.detail === 2) {{
        // Match Tauri's macOS gesture: commit on release so dragging the second
        // press can cancel maximization before the window changes size.
        if (isMac) {{
          pendingMaximize = {{ x: e.clientX, y: e.clientY }};
        }} else {{
          toggleMaximize();
        }}
      }} else if (e.detail === 1) {{
        void invoke("desktop_titlebar_action", {{ action: "drag" }}).catch(() => {{}});
      }}
    }};
    const handleDragMouseUp = (e) => {{
      if (e.button !== 0) return;
      e.stopPropagation();
      const pending = pendingMaximize;
      pendingMaximize = null;
      if (pending && e.detail === 2 && !isInteractive(e)
          && e.clientX === pending.x && e.clientY === pending.y) {{
        toggleMaximize();
      }}
    }};

    shadow.addEventListener("mousedown", handleDragMouseDown);
    host.addEventListener("mousedown", handleDragMouseDown);
    shadow.addEventListener("mouseup", handleDragMouseUp);
    host.addEventListener("mouseup", handleDragMouseUp);
    window.addEventListener("mousemove", (e) => {{
      if (pendingMaximize && (e.clientX !== pendingMaximize.x || e.clientY !== pendingMaximize.y)) {{
        pendingMaximize = null;
      }}
    }});
    window.addEventListener("mouseup", () => {{ pendingMaximize = null; }});
    window.addEventListener("blur", () => {{ pendingMaximize = null; }});

    const offsetStyle = document.createElement("style");
    offsetStyle.id = "keepwork-desktop-offset";
    // Keep viewport coordinates for anchored menus and reserve space for the fixed onboarding views.
    // The wizard header is absolutely positioned inside .bo-main, so shifting the
    // overlay alone still leaves its "×" under the fixed title bar; offset the
    // header band by the title bar height as well.
    offsetStyle.textContent = `body {{ height: calc(100vh - 34px) !important; margin-top: 34px !important; position: relative; }}
      .app-shell {{ height: calc(100vh - 34px) !important; }}
      .brain-onboarding, #chatSidePanel.chat-side-onboarding-mode, .image-viewer, .workspace-git-overlay,
      #aichatGlobalSettingsModal {{ top: 34px !important; }}
      #aichatGlobalSettingsModal > .gs-box {{
        display: flex;
        flex-direction: column;
        max-height: calc(100% - 24px) !important;
      }}
      #aichatGlobalSettingsModal > .gs-box > :not(.gs-body) {{ flex-shrink: 0; }}
      #aichatGlobalSettingsModal > .gs-box > .gs-body {{ min-height: 0; }}
      .image-viewer > .image-viewer-close {{ position: absolute; }}
      .brain-onboarding .bo-main > header {{ top: calc(12px + 34px) !important; }}
      .brain-onboarding .bo-main > header > .bo-close, .brain-onboarding .bo-main > header > .bo-btn {{ position: relative; z-index: 1; }}
      /* Center the native dialog in the area below the title bar, preserving both gutters. */
      .chat-changes-dialog {{
        top: 34px !important;
        max-height: calc(100% - 34px - 2 * var(--chat-changes-inset, 0px)) !important;
      }}
      .chat-changes-dialog::backdrop {{ top: 34px !important; }}`;
    if (document.head && !document.getElementById("keepwork-desktop-offset")) {{
      document.head.appendChild(offsetStyle);
    }}
    if (document.documentElement) {{
      document.documentElement.appendChild(host);
    }}


    mountDesktopTheme({{ host, invoke }});
  }};

  if (document.readyState === "loading") {{
    window.addEventListener("DOMContentLoaded", mountChrome, {{ once: true }});
  }} else {{
    mountChrome();
  }}
}})();"#,
        launch_capability = json!(launch_capability),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_appearance_receives_only_the_configured_entry_origin_and_path() {
        let script = build_main_window_init_script_for_entry(
            "darwin",
            "",
            "http://localhost:3001/AIChat.html?token=private-entry-secret#private-entry-fragment",
        );
        assert!(script.contains("\"entryUrl\":\"http://localhost:3001/AIChat.html\""));
        assert!(!script.contains("private-entry-secret"));
        assert!(!script.contains("private-entry-fragment"));
        let credentialed = build_main_window_init_script_for_entry(
            "darwin",
            "",
            "https://user:private-password@example.com/chat",
        );
        assert!(!credentialed.contains("private-password"));
        assert!(credentialed.contains("\"entryUrl\":\"https://keepwork.com/chat\""));
    }

    #[test]
    fn generates_frozen_main_frame_init_script_with_titlebar_and_v1_bridge() {
        let script = build_main_window_init_script("darwin", "data:image/png;base64,AAAA");
        assert!(script.contains("if (window !== window.top) return;"));
        assert!(script.contains("keepwork-desktop-titlebar"));
        assert!(script.contains("keepwork-desktop-input-guard"));
        assert!(script.contains("user-select: none"));
        assert!(script.contains("contextmenu"));
        assert!(script.contains("Object.freeze"));
        assert!(script.contains("reportStartupSignIn"));
        assert!(script.contains("defaultBrainFolder"));
        assert!(script.contains("markdownExportVersion: 1"));
        assert!(script.contains("saveMarkdownExport: (fileName, data) => invoke(\"desktop_save_markdown_export\", { fileName, data })"));
        assert!(script.contains("checkUpdates"));
        assert!(script.contains("installUpdate"));
    }

    #[test]
    fn launch_authority_stays_in_the_top_frame_closure_outside_public_bootstrap() {
        let script = build_main_window_init_script_with_launch_capability(
            "darwin",
            "",
            "https://keepwork.com/chat",
            "private-launch-authority",
        );
        let bootstrap = script
            .lines()
            .find(|line| line.contains("const bootstrap ="))
            .unwrap();
        assert!(!bootstrap.contains("private-launch-authority"));
        assert!(
            script.find("if (window !== window.top) return;").unwrap()
                < script.find("private-launch-authority").unwrap()
        );
        assert!(script.contains("token: launchCapability"));
    }
}
