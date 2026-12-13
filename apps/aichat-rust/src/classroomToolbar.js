// Shared by the bundled fallback page and the Rust main-frame init script.
export function mountClassroomToolbar({ host, right, shadow, invoke, bluetoothSupported, preferRobotWifi = false, deviceConnectToken = "" }) {
  const style = document.createElement("style");
  style.textContent = `
    .classroom-tools { display: flex; flex: none; align-items: center; gap: 10px; margin-inline-end: 12px; }
    @media (min-width: 851px) {
      :host(.has-classroom-toolbar:not([data-platform="darwin"])) .center { max-width: calc(100% - 532px); }
    }
    .classroom-tools .open-classroom, .classroom-device > button {
      display: grid; place-items: center; flex: none;
      width: 28px; height: 26px; padding: 0; -webkit-app-region: no-drag;
    }
    .classroom-tools svg {
      width: 16px; height: 16px; fill: none; stroke: currentColor;
      stroke-width: 1.7; stroke-linecap: round; stroke-linejoin: round;
    }
    .classroom-tools button:focus-visible { outline: 2px solid #395cda; outline-offset: -2px; }
    .classroom-tools [data-device] svg { opacity: .62; }
    .classroom-tools [data-locked] svg { opacity: .62; }
    .classroom-tools [data-state="connected"] svg { color: #25834f; opacity: 1; }
    .classroom-tools [data-device="bumiConnected"] { position: relative; }
    .classroom-tools [data-device="bumiConnected"] .classroom-box-speaker {
      display: none; position: absolute; top: 0; right: 2px;
      width: 11px; height: 11px; color: #25834f; opacity: 1; pointer-events: none;
    }
    .classroom-tools [data-box-connected="true"] .classroom-box-speaker { display: block; }
    .classroom-device { position: relative; }
    .classroom-device-status {
      position: absolute; z-index: 5; inset-inline-end: 0; top: calc(100% + 7px);
      box-sizing: border-box; width: 244px; padding: 10px 12px;
      border: 1px solid color-mix(in srgb, currentColor 18%, transparent); border-radius: 8px;
      background: var(--chrome-menu-bg, #fff); box-shadow: 0 5px 16px rgba(0,0,0,.18);
      color: var(--chrome-text, #1a1a2e); font-size: 13px; cursor: default;
      -webkit-app-region: no-drag;
    }
    .classroom-device-status[data-bridge="true"] { width: 304px; }
    .classroom-bridge {
      display: flex; gap: 5px; align-items: center; margin-top: 9px; padding-top: 8px;
      border-top: 1px solid color-mix(in srgb, currentColor 12%, transparent);
    }
    .classroom-bridge[hidden], .classroom-bridge-error[hidden] { display: none; }
    .classroom-bridge-name { display: flex; align-items: center; gap: 6px; font-size: 12px; white-space: nowrap; margin-inline-end: auto; }
    .classroom-bridge-name::before { content: ""; width: 7px; height: 7px; border-radius: 50%; background: #949baa; }
    .classroom-bridge-name[data-state="running"]::before { background: #249464; }
    .classroom-bridge-name[data-state="error"]::before { background: #d48d20; }
    .classroom-bridge button { background: var(--chrome-pill, #e2e6ef); min-width: 44px; font-size: 12px; }
    .classroom-bridge button:hover { background: var(--chrome-hover, #d6ddeb); }
    .classroom-bridge button:disabled { opacity: .6; cursor: default; }
    .classroom-bridge-error { margin-top: 5px; font-size: 12px; color: var(--chrome-address, #4a4a5a); }
    .classroom-device-status-title { font-weight: 600; margin-bottom: 4px; }
    .classroom-device-status-detail { color: var(--chrome-address, #4a4a5a); }
    .classroom-device-status-names {
      margin-top: 4px; max-height: 120px; overflow: auto;
      overflow-wrap: anywhere; white-space: pre-line;
    }
    .classroom-device-picker {
      box-sizing: border-box; width: 100%; margin-top: 8px; padding: 5px;
      border: 1px solid color-mix(in srgb, currentColor 24%, transparent); border-radius: 4px;
      background: var(--chrome-menu-bg, #fff); color: inherit; font: inherit;
    }
    .classroom-device-picker[hidden] { display: none; }
    .classroom-device-action {
      width: 100%; min-height: 30px; height: auto; margin-top: 8px; padding: 5px 8px;
      background: var(--chrome-pill, #e2e6ef); font-weight: 500;
    }
    .classroom-device-action[hidden] { display: none; }
    .classroom-device-action:disabled { opacity: .6; cursor: default; }
    .classroom-device-action-error { margin-top: 4px; }
  `;
  shadow.append(style);
  host.classList.add("has-classroom-toolbar");

  const group = document.createElement("div");
  group.className = "classroom-tools";
  right.append(group);

  const glyph = (content, className = "") => `<svg class="${className}" viewBox="0 0 24 24" aria-hidden="true">${content}</svg>`;
  const devices = bluetoothSupported ? [
    {
      key: "xiaomiRemoteConnected",
      title: ["小米语音遥控器", "Xiaomi voice remote"],
      command: "remote-voice",
      actionLabel: ["打开遥控器面板", "Open Remote Panel"],
      icon: '<rect x="7.5" y="2.5" width="9" height="19" rx="3"/><circle cx="12" cy="8" r="2"/><path d="M10.5 14h3m-3 3h3"/>',
    },
    {
      key: "bumiConnected",
      title: ["Bumi 机器人", "Bumi robot"],
      command: "bumi-control",
      actionLabel: ["打开机器人面板", "Open Robot Panel"],
      icon: '<rect x="4.5" y="7.5" width="15" height="12" rx="3"/><path d="M12 4v3.5M2 12v3m20-3v3m-12 1h4M8.5 12h.1m6.8 0h.1"/>',
      badge: glyph('<path stroke-width="2.6" d="M3 9h4l6-4v14l-6-4H3zM17 8a5.7 5.7 0 0 1 0 8m3-11a10 10 0 0 1 0 14"/>', "classroom-box-speaker"),
    },
  ].map(device => {
    const anchor = document.createElement("div");
    anchor.className = "classroom-device";
    const element = document.createElement("button");
    element.type = "button";
    element.setAttribute("aria-expanded", "false");
    element.dataset.device = device.key;
    element.innerHTML = glyph(device.icon) + (device.badge || "");
    anchor.append(element);
    group.append(anchor);
    return { ...device, anchor, element };
  }) : [];

  const classroomAnchor = document.createElement("div");
  classroomAnchor.className = "classroom-device";
  const classroom = document.createElement("button");
  classroom.className = "open-classroom";
  classroom.type = "button";
  classroom.setAttribute("aria-expanded", "false");
  classroom.innerHTML = glyph('<path d="M2 9l10-5 10 5-10 5-10-5Zm4 2v5.5c3.5 3 8.5 3 12 0V11m4-2v6"/>');
  classroomAnchor.append(classroom);
  group.append(classroomAnchor);
  const classroomTool = {
    anchor: classroomAnchor,
    element: classroom,
    title: ["虚拟教室", "Virtual Classroom"],
  };

  let english = false;
  let openFailed = false;
  let status;
  let access = "checking";
  let selected;
  let awaitingStatus = false;
  let openingPanel = false;
  let panelOpenFailed = false;
  let panelGeneration = 0;
  let robotOperation;
  let robotError;
  let robotStatusRevision = 0;
  let remoteStarting = false;
  let remoteError;
  let remoteStatusRevision = 0;
  let deviceChoices = "";
  let timer;
  let pending = false;
  let active = true;
  const labels = {
    connected: ["已连接", "Connected"],
    disconnected: ["未连接", "Disconnected"],
    unknown: ["状态不可用", "Status unavailable"],
  };
  const bluetoothLabels = {
    checking: ["正在检查蓝牙连接…", "Checking Bluetooth connection…"],
    connected: ["蓝牙已连接", "Bluetooth connected"],
    disconnected: ["蓝牙未连接", "Bluetooth disconnected"],
    unknown: ["暂时无法获取蓝牙状态", "Bluetooth status unavailable"],
  };
  const accessLabels = {
    checking: ["正在验证 SVIP 会员资格…", "Checking SVIP membership…"],
    signInRequired: ["请登录 Keepwork SVIP 账号后使用。", "Sign in to a Keepwork SVIP account to use this feature."],
    svipRequired: ["此功能仅限 Keepwork SVIP 会员使用。", "This feature requires Keepwork SVIP."],
    unavailable: ["暂时无法验证 SVIP 会员资格，请稍后重试。", "Couldn’t verify SVIP membership. Try again shortly."],
  };
  const panel = document.createElement("div");
  panel.className = "classroom-device-status";
  panel.id = "classroom-device-status";
  panel.setAttribute("data-no-drag", "");
  const panelTitle = document.createElement("div");
  panelTitle.className = "classroom-device-status-title";
  const panelStatus = document.createElement("div");
  panelStatus.setAttribute("role", "status");
  panelStatus.setAttribute("aria-atomic", "true");
  const panelDetail = document.createElement("div");
  panelDetail.className = "classroom-device-status-detail";
  const panelNames = document.createElement("div");
  panelNames.className = "classroom-device-status-names";
  panelStatus.append(panelDetail, panelNames);
  const panelAction = document.createElement("button");
  panelAction.className = "classroom-device-action";
  panelAction.type = "button";
  const panelConnect = document.createElement("button");
  panelConnect.className = "classroom-device-action classroom-device-connect";
  panelConnect.type = "button";
  const devicePicker = document.createElement("select");
  devicePicker.className = "classroom-device-picker";
  const devicePlaceholder = document.createElement("option");
  devicePlaceholder.value = "";
  devicePicker.append(devicePlaceholder);
  devicePicker.value = "";
  const panelSettings = document.createElement("button");
  panelSettings.className = "classroom-device-action classroom-device-settings";
  panelSettings.type = "button";
  const panelActionError = document.createElement("div");
  panelActionError.className = "classroom-device-action-error";
  panelActionError.setAttribute("role", "alert");
  const bridgeName = "bumi-mcp-npl-ble-bridge";
  const bridgeRow = document.createElement("div");
  bridgeRow.className = "classroom-bridge";
  bridgeRow.setAttribute("role", "group");
  bridgeRow.setAttribute("aria-label", bridgeName);
  const bridgeLabel = document.createElement("span");
  bridgeLabel.className = "classroom-bridge-name";
  bridgeLabel.textContent = bridgeName;
  const bridgeToggle = document.createElement("button");
  bridgeToggle.type = "button";
  bridgeToggle.className = "classroom-bridge-toggle";
  const bridgeView = document.createElement("button");
  bridgeView.type = "button";
  bridgeView.className = "classroom-bridge-view";
  bridgeRow.append(bridgeLabel, bridgeToggle, bridgeView);
  const bridgeError = document.createElement("div");
  bridgeError.className = "classroom-bridge-error";
  bridgeError.setAttribute("role", "status");
  panel.append(panelTitle, panelStatus, panelAction, devicePicker, bridgeRow, bridgeError, panelConnect, panelSettings, panelActionError);

  const localized = pair => pair[english ? 1 : 0];
  const deviceState = key => {
    if (key === "xiaomiRemoteConnected" && status?.remoteVoice) {
      // The live session supersedes the OS cache; only the absence of this
      // projection on an older host uses the independent OS enumeration.
      return status.remoteVoice.state === "connected" ? "connected" : "disconnected";
    }
    const connected = status?.[key];
    return connected === true ? "connected" : connected === false ? "disconnected" : "unknown";
  };
  const setText = (element, value) => {
    if (element.textContent !== value) element.textContent = value;
  };
  const describe = (element, label) => {
    if (element.title !== label) {
      element.title = label;
      element.setAttribute("aria-label", label);
    }
  };
  const setDeviceChoices = devices => {
    const choices = JSON.stringify(devices);
    if (choices === deviceChoices) return;
    deviceChoices = choices;
    const previous = devicePicker.value;
    devicePicker.replaceChildren(devicePlaceholder);
    for (const { id, name } of devices) {
      const option = document.createElement("option");
      option.value = id;
      const duplicate = name && devices.some(device => device.name === name && device.id !== id);
      option.textContent = duplicate ? `${name} · ${id.slice(-8)}` : name || id;
      devicePicker.append(option);
    }
    devicePicker.value = devices.some(device => device.id === previous) ? previous : "";
  };
  let bridgeRunning;
  let bridgeFailure;
  let bridgeOperation;
  const bridgeErrors = {
    offline: ["无法连接本机 MCP，请检查服务是否运行。", "Cannot reach local MCP. Check that it is running."],
    unsupported: ["当前 MCP 不支持桥接，请更新 Windows 版 Rust MCP。", "Update Rust MCP for Windows to use this bridge."],
    auth: ["无法验证 MCP 身份，请检查配对设置。", "Check MCP pairing settings."],
    unavailable: ["桥接服务状态暂不可用，请稍后重试。", "Bridge status unavailable. Try again shortly."],
  };
  const renderBridge = () => {
    const visible = selected?.key === "bumiConnected" && access === "granted" && preferRobotWifi;
    panel.dataset.bridge = String(visible);
    bridgeRow.hidden = !visible;
    bridgeError.hidden = !visible || !bridgeFailure;
    if (!visible) {
      bridgeOperation = bridgeRunning = bridgeFailure = undefined;
      return;
    }
    const known = typeof bridgeRunning === "boolean";
    const state = bridgeFailure ? "error" : !known ? "checking" : bridgeRunning ? "running" : "stopped";
    const label = bridgeFailure || (!known ? ["正在检查服务", "Checking service"] :
      bridgeRunning ? ["运行中", "Running"] : ["已停止", "Stopped"]);
    bridgeLabel.dataset.state = state;
    describe(bridgeLabel, bridgeName + " · " + localized(label));
    setText(bridgeError, bridgeFailure ? localized(bridgeFailure) : "");
    setText(bridgeToggle, state === "checking" ? "…" : localized(bridgeRunning ? ["停止", "Stop"] : ["启动", "Start"]));
    setText(bridgeView, localized(["查看", "View"]));
    describe(bridgeToggle, bridgeToggle.textContent + " " + bridgeName);
    describe(bridgeView, localized(["查看桥接服务详情", "View bridge details"]));
    const busy = !!bridgeOperation && bridgeOperation.action !== "status";
    bridgeToggle.disabled = !known || busy;
    bridgeView.disabled = busy;
  };
  const runBridge = async action => {
    if (!active || selected?.key !== "bumiConnected" || access !== "granted" || !preferRobotWifi) return;
    // A user action may supersede a pending poll. Ignore the superseded response.
    if (bridgeOperation && (bridgeOperation.action !== "status" || action === "status")) return;
    const operation = { action };
    bridgeOperation = operation;
    if (action !== "status") renderBridge();
    try {
      const info = await invoke("desktop_bumi_bridge", { token: deviceConnectToken, action, english });
      if (operation !== bridgeOperation) return;
      if (info?.name !== bridgeName || info.supported !== true || typeof info.running !== "boolean") throw "unsupported";
      bridgeRunning = info.running;
      bridgeFailure = undefined;
    } catch (error) {
      if (operation !== bridgeOperation) return;
      bridgeRunning = undefined;
      bridgeFailure = Object.hasOwn(bridgeErrors, error) ? bridgeErrors[error] : bridgeErrors.unavailable;
    } finally {
      if (operation === bridgeOperation) {
        bridgeOperation = undefined;
        renderBridge();
      }
    }
  };
  bridgeToggle.addEventListener("click", () => {
    if (!bridgeToggle.disabled) void runBridge(bridgeRunning ? "stop" : "start");
  });
  bridgeView.addEventListener("click", () => void runBridge("view"));

  const remoteConnectionLabels = {
    searching: ["正在搜索小米遥控器… 请按键唤醒遥控器。", "Searching for a Xiaomi remote… Press a button to wake it."],
    connecting: ["正在连接遥控器…", "Connecting to the remote…"],
    reconnecting: ["正在恢复遥控器连接…", "Reconnecting to the remote…"],
    connected: ["遥控器已就绪", "Remote ready"],
    // "select" only means a choice is required; the list may hold a single remote.
    selectOne: ["发现一只遥控器，请确认后连接。", "One remote found. Confirm it to connect."],
    selectMany: ["发现多只遥控器，请选择一只。", "Multiple remotes found. Choose one to connect."],
  };
  const render = () => {
    const granted = access === "granted";
    const accessLabel = granted ? "" : localized(accessLabels[access]);
    for (const { element } of [...devices, classroomTool]) {
      if (granted) element.removeAttribute("data-locked");
      else element.setAttribute("data-locked", "");
    }
    for (const { key, title, element } of devices) {
      const state = deviceState(key);
      if (element.dataset.state !== state) element.dataset.state = state;
      let label = `${localized(title)}${english ? ": " : "："}${accessLabel || localized(labels[state])}`;
      if (key === "bumiConnected") {
        const boxConnected = granted && status?.boxConnected === true;
        if (element.dataset.boxConnected !== String(boxConnected)) element.dataset.boxConnected = String(boxConnected);
        if (boxConnected) label += localized(["，感知盒子已连接", ", perception box connected"]);
      }
      describe(element, label);
    }
    describe(classroom, accessLabel ? `${localized(classroomTool.title)}${english ? ": " : "："}${accessLabel}` : openFailed
      ? (english ? "Couldn’t open Virtual Classroom" : "无法打开虚拟教室")
      : (english ? "Open Virtual Classroom" : "打开虚拟教室"));

    if (!selected) return;
    setText(panelTitle, localized(selected.title));
    renderBridge();
    if (!granted || !selected.key) {
      setText(panelDetail, accessLabel || localized(["请再次点击打开虚拟教室。", "Click again to open Virtual Classroom."]));
      setText(panelNames, "");
      panelNames.hidden = true;
      panelAction.hidden = true;
      devicePicker.hidden = true;
      panelConnect.hidden = true;
      panelSettings.hidden = true;
      panelActionError.hidden = true;
      return;
    }
    const robot = selected.key === "bumiConnected";
    const state = awaitingStatus ? "checking" : deviceState(selected.key);
    const remote = robot ? undefined : status?.remoteVoice;
    if (!robot) setDeviceChoices(remote?.devices || []);
    const choosing = state !== "checking" && devicePicker.children.length > 1 &&
      (robot ? state === "disconnected" : remote?.state === "select");
    let connectionLabel = robot && preferRobotWifi && state === "disconnected"
      ? ["请选择 Wi-Fi 连接或蓝牙配网。", "Connect over Wi-Fi or set up Wi-Fi via Bluetooth."]
      : robot && preferRobotWifi && state === "connected"
        ? ["机器人已连接", "Robot connected"]
        : bluetoothLabels[state];
    if (robot && robotOperation === "scan") {
      connectionLabel = ["正在搜索附近的 Bumi，每轮约 20 秒。未发现时会再搜一轮。如系统提示，请允许蓝牙访问。", "Searching for nearby Bumi robots. Each scan takes about 20 seconds. If none are found, a second scan runs. Allow Bluetooth access if prompted."];
    } else if (robot && robotOperation === "connect") {
      connectionLabel = ["正在连接 Bumi…", "Connecting to Bumi…"];
    } else if (robot && choosing) {
      connectionLabel = ["发现多台 Bumi，请选择一台。", "Multiple Bumi robots found. Choose one to connect."];
    } else if (!robot && state !== "checking") {
      const remotePhase = remoteStarting ? (choosing ? "connecting" : "searching") : remote?.state;
      if (remotePhase === "select") {
        connectionLabel = remoteConnectionLabels[remote?.devices?.length === 1 ? "selectOne" : "selectMany"];
      } else if (Object.hasOwn(remoteConnectionLabels, remotePhase)) connectionLabel = remoteConnectionLabels[remotePhase];
    }
    setText(panelDetail, localized(connectionLabel));
    const reportedNames = selected.key === "xiaomiRemoteConnected" ? status?.xiaomiRemoteNames : [status?.bumiName];
    const names = Array.isArray(reportedNames) ? reportedNames.filter(name => typeof name === "string" && name.trim()) : [];
    setText(panelNames, state === "connected"
      ? names.join("\n") || localized(["设备名称不可用", "Device name unavailable"])
      : "");
    panelNames.hidden = state !== "connected";
    setText(panelAction, localized(selected.actionLabel));
    setText(panelConnect, localized(robot ? ["连接机器人", "Connect Robot"] : ["连接遥控器", "Connect Remote"]));
    setText(panelSettings, localized(["打开设置", "Open Settings"]));
    describe(devicePicker, localized(robot ? ["选择机器人", "Choose a robot"] : ["选择遥控器", "Choose a remote"]));
    setText(devicePlaceholder, devicePicker.title);
    devicePicker.hidden = !choosing;
    const working = openingPanel || (robot ? !!robotOperation : remoteStarting);
    devicePicker.disabled = working;
    panelAction.hidden = state !== "connected";
    panelConnect.hidden = state === "checking" || (robot ? state !== "disconnected" : !["idle", "select"].includes(remote?.state));
    panelSettings.hidden = state === "checking" || !panelAction.hidden || (state !== "disconnected" && !remote);
    panelAction.disabled = panelSettings.disabled = working;
    panelConnect.disabled = working || (choosing && !devicePicker.value);
    const detail = (robot ? robotError : remoteError || remote?.error) ||
      (panelOpenFailed && ["无法打开设备面板", "Couldn’t open the device panel"]);
    setText(panelActionError, (Array.isArray(detail) ? localized(detail) : detail) || "");
    panelActionError.hidden = !detail || working || state === "checking";
  };

  const closePanel = () => {
    if (!selected) return;
    selected.element.setAttribute("aria-expanded", "false");
    selected.element.removeAttribute("aria-controls");
    selected = undefined;
    panelGeneration++;
    bridgeOperation = bridgeRunning = bridgeFailure = undefined;
    awaitingStatus = false;
    panelOpenFailed = false;
    robotError = undefined;
    remoteError = undefined;
    setDeviceChoices([]);
    panel.remove();
  };
  const openPanel = tool => {
    selected = tool;
    awaitingStatus = true;
    tool.element.setAttribute("aria-controls", panel.id);
    tool.element.setAttribute("aria-expanded", "true");
    tool.anchor.append(panel);
    render();
    void refresh();
  };

  const runDeviceAction = async button => {
    const device = selected;
    if (access !== "granted" || !device?.key || button.hidden || button.disabled) return;
    openingPanel = true;
    panelOpenFailed = false;
    render();
    try {
      await invoke("desktop_run_menu_command", {
        id: device.command,
        ...(button === panelConnect && { connectDevice: deviceConnectToken }),
      });
      if (selected === device) closePanel();
    } catch {
      if (selected === device) panelOpenFailed = true;
      void refresh();
    } finally {
      openingPanel = false;
      render();
    }
  };

  const connectRobot = async () => {
    if (access !== "granted" || selected?.key !== "bumiConnected" || openingPanel || robotOperation ||
        awaitingStatus || deviceState("bumiConnected") !== "disconnected") return;
    let id = devicePicker.value;
    if (devicePicker.children.length > 1 && !id) return;
    const generation = panelGeneration;
    const isCurrent = () => active && generation === panelGeneration && access === "granted";
    const invokeConnection = request => invoke("desktop_bumi_connection", { token: deviceConnectToken, request });
    robotError = undefined;
    panelOpenFailed = false;
    try {
      if (!id) {
        robotOperation = "scan";
        render();
        const { devices } = await invokeConnection({ operation: "scan" });
        if (!isCurrent()) return;
        if (!devices.length) {
          robotError = ["未找到 Bumi。请确认机器人已开机并断开手机 App 后重试。",
            "No Bumi robots found. Check that the robot is on and disconnected from the phone app, then retry."];
          return;
        }
        if (devices.length > 1) {
          setDeviceChoices(devices);
          return;
        }
        id = devices[0].id;
      }
      robotOperation = "connect";
      render();
      const { connected } = await invokeConnection({ operation: "connect", id });
      if (!connected) throw new Error("Bluetooth connection was not confirmed");
      if (access === "granted") {
        robotStatusRevision++;
        status = { ...status, bumiConnected: true, bumiName: connected.name };
      }
    } catch (error) {
      if (isCurrent()) {
        setDeviceChoices([]);
        robotError = error instanceof Error ? error.message : String(error);
      }
    } finally {
      robotOperation = undefined;
      render();
    }
  };
  const connectRemote = async () => {
    if (access !== "granted" || selected?.key !== "xiaomiRemoteConnected" || panelConnect.hidden || panelConnect.disabled) return;
    const generation = panelGeneration;
    const id = devicePicker.value || null;
    remoteStarting = true;
    remoteError = undefined;
    panelOpenFailed = false;
    render();
    try {
      const remoteVoice = await invoke("desktop_remote_voice_connection", { token: deviceConnectToken, id });
      if (active && access === "granted") {
        remoteStatusRevision++;
        status = { ...status, remoteVoice };
      }
    } catch (error) {
      if (active && access === "granted" && generation === panelGeneration) {
        remoteError = error instanceof Error ? error.message : String(error);
      }
      void refresh();
    } finally {
      remoteStarting = false;
      render();
    }
  };
  devicePicker.addEventListener("change", render);
  panelAction.addEventListener("click", () => void runDeviceAction(panelAction));
  panelConnect.addEventListener("click", () => {
    if (selected?.key === "bumiConnected") {
      if (preferRobotWifi) void runDeviceAction(panelConnect);
      else void connectRobot();
    }
    else void connectRemote();
  });
  panelSettings.addEventListener("click", () => void runDeviceAction(panelSettings));

  const refresh = async () => {
    clearTimeout(timer);
    if (!active || document.hidden || pending) return;
    pending = true;
    const robotRevision = robotStatusRevision;
    const remoteRevision = remoteStatusRevision;
    try {
      let next = await invoke("desktop_classroom_device_status", { token: deviceConnectToken });
      if (remoteRevision !== remoteStatusRevision && next?.access === "granted") next = { ...next, remoteVoice: status?.remoteVoice };
      status = robotRevision !== robotStatusRevision && next?.access === "granted"
        ? { ...next, bumiConnected: status?.bumiConnected, bumiName: status?.bumiName }
        : next;
      access = status?.access;
      if (access !== "granted" && !Object.hasOwn(accessLabels, access)) access = "unavailable";
      if (access !== "granted") status = undefined;
    } catch {
      status = undefined;
      access = "unavailable";
    } finally {
      pending = false;
      awaitingStatus = false;
    }
    if (!active) return;
    render();
    if (!document.hidden) {
      void runBridge("status");
      timer = setTimeout(refresh, 3000);
    }
  };

  classroom.addEventListener("click", async () => {
    const wasOpen = selected === classroomTool;
    closePanel();
    if (access !== "granted") {
      if (!wasOpen) openPanel(classroomTool);
      return;
    }
    openFailed = false;
    render();
    try {
      await invoke("desktop_run_menu_command", { id: "bumi-classroom" });
    } catch {
      openFailed = true;
      await refresh();
      if (active && access !== "granted" && !selected) openPanel(classroomTool);
    }
  });

  for (const device of devices) {
    device.element.addEventListener("click", () => {
      const wasOpen = selected === device;
      closePanel();
      if (!wasOpen) openPanel(device);
    });
  }
  document.addEventListener("pointerdown", event => {
    if (selected && !event.composedPath().includes(host)) closePanel();
  }, true);
  shadow.addEventListener("pointerdown", event => {
    if (selected && !event.composedPath().includes(group)) closePanel();
  });
  document.addEventListener("keydown", event => {
    if (!selected || event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    const trigger = selected.element;
    closePanel();
    trigger.focus({ preventScroll: true });
  }, true);
  window.addEventListener("blur", () => {
    // The OS Bluetooth permission dialog can take focus during first use.
    if (selected?.key === "bumiConnected" && robotOperation) return;
    if (selected?.key === "xiaomiRemoteConnected" &&
        (remoteStarting || ["searching", "connecting"].includes(status?.remoteVoice?.state))) return;
    closePanel();
  });
  document.addEventListener("visibilitychange", refresh);
  document.addEventListener("aichat:auth-changed", refresh);
  window.addEventListener("focus", refresh);
  window.addEventListener("pagehide", () => {
    active = false;
    closePanel();
    clearTimeout(timer);
  });
  window.addEventListener("pageshow", () => {
    active = true;
    void refresh();
  });
  void refresh();

  return isEnglish => {
    english = isEnglish;
    render();
  };
}
