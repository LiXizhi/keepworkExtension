// Shared by the bundled fallback page and the Rust main-frame init script.
export function mountClassroomToolbar({ host, right, shadow, invoke, bluetoothSupported }) {
  const style = document.createElement("style");
  style.textContent = `
    :host(.has-classroom-toolbar) .right { justify-content: flex-end; padding-inline-end: 12px; }
    .classroom-tools { display: flex; align-items: center; gap: 10px; }
    @media (min-width: 851px) {
      :host(.has-classroom-toolbar:not([data-platform="darwin"])) .center { max-width: calc(100% - 532px); }
    }
    @media (max-width: 850px) {
      :host(.has-classroom-toolbar) .right { display: flex; flex: none; }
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
    .classroom-device { position: relative; }
    .classroom-device-status {
      position: absolute; z-index: 5; inset-inline-end: 0; top: calc(100% + 7px);
      box-sizing: border-box; width: 244px; padding: 10px 12px;
      border: 1px solid color-mix(in srgb, currentColor 18%, transparent); border-radius: 8px;
      background: var(--chrome-menu-bg, #fff); box-shadow: 0 5px 16px rgba(0,0,0,.18);
      color: var(--chrome-text, #1a1a2e); font-size: 13px; cursor: default;
      -webkit-app-region: no-drag;
    }
    .classroom-device-status-title { font-weight: 600; margin-bottom: 4px; }
    .classroom-device-status-detail { color: var(--chrome-address, #4a4a5a); }
    .classroom-device-status-names {
      margin-top: 4px; max-height: 120px; overflow: auto;
      overflow-wrap: anywhere; white-space: pre-line;
    }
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

  const glyph = content => `<svg viewBox="0 0 24 24" aria-hidden="true">${content}</svg>`;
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
    },
  ].map(device => {
    const anchor = document.createElement("div");
    anchor.className = "classroom-device";
    const element = document.createElement("button");
    element.type = "button";
    element.setAttribute("aria-expanded", "false");
    element.dataset.device = device.key;
    element.innerHTML = glyph(device.icon);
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
  const panelActionError = document.createElement("div");
  panelActionError.className = "classroom-device-action-error";
  panelActionError.setAttribute("role", "alert");
  panel.append(panelTitle, panelStatus, panelAction, panelActionError);

  const localized = pair => pair[english ? 1 : 0];
  const deviceState = key => {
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
      describe(element, `${localized(title)}${english ? ": " : "："}${accessLabel || localized(labels[state])}`);
    }
    describe(classroom, accessLabel ? `${localized(classroomTool.title)}${english ? ": " : "："}${accessLabel}` : openFailed
      ? (english ? "Couldn’t open Virtual Classroom" : "无法打开虚拟教室")
      : (english ? "Open Virtual Classroom" : "打开虚拟教室"));

    if (!selected) return;
    setText(panelTitle, localized(selected.title));
    if (!granted || !selected.key) {
      setText(panelDetail, accessLabel || localized(["请再次点击打开虚拟教室。", "Click again to open Virtual Classroom."]));
      setText(panelNames, "");
      panelNames.hidden = true;
      panelAction.hidden = true;
      panelActionError.hidden = true;
      return;
    }
    const state = awaitingStatus ? "checking" : deviceState(selected.key);
    setText(panelDetail, localized(bluetoothLabels[state]));
    const reportedNames = selected.key === "xiaomiRemoteConnected" ? status?.xiaomiRemoteNames : [status?.bumiName];
    const names = Array.isArray(reportedNames) ? reportedNames.filter(name => typeof name === "string" && name.trim()) : [];
    setText(panelNames, state === "connected"
      ? names.join("\n") || localized(["设备名称不可用", "Device name unavailable"])
      : "");
    panelNames.hidden = state !== "connected";
    setText(panelAction, localized(selected.actionLabel));
    panelAction.hidden = state !== "connected";
    panelAction.disabled = openingPanel;
    setText(panelActionError, localized(["无法打开设备面板", "Couldn’t open the device panel"]));
    panelActionError.hidden = state !== "connected" || !panelOpenFailed;
  };

  const closePanel = () => {
    if (!selected) return;
    selected.element.setAttribute("aria-expanded", "false");
    selected.element.removeAttribute("aria-controls");
    selected = undefined;
    awaitingStatus = false;
    panelOpenFailed = false;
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

  panelAction.addEventListener("click", async () => {
    const device = selected;
    if (access !== "granted" || !device?.key || openingPanel || awaitingStatus || deviceState(device.key) !== "connected") return;
    openingPanel = true;
    panelOpenFailed = false;
    render();
    try {
      await invoke("desktop_run_menu_command", { id: device.command });
      if (selected === device) closePanel();
    } catch {
      if (selected === device) panelOpenFailed = true;
      void refresh();
    } finally {
      openingPanel = false;
      render();
    }
  });

  const refresh = async () => {
    clearTimeout(timer);
    if (!active || document.hidden || pending) return;
    pending = true;
    try {
      status = await invoke("desktop_classroom_device_status");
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
    if (!document.hidden) timer = setTimeout(refresh, 3000);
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
  window.addEventListener("blur", closePanel);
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
