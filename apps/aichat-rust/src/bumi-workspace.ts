import type { Motion, PostureAction, RemoteSession, Snapshot, TeachAction } from "./bumi-control-types";

export function button(id: string) { return document.getElementById(id) as HTMLButtonElement; }

export function bindParacraftWorld(open: () => Promise<void>) {
  const entry = button("open-paracraft");
  const error = document.getElementById("paracraft-error")!;
  entry.addEventListener("click", async () => {
    if (entry.disabled) return;
    entry.disabled = true;
    error.hidden = true;
    try {
      await open();
    } catch (reason) {
      error.textContent = typeof reason === "string" ? reason : "无法打开虚拟仿真，请检查 AIChat 主窗口。";
      error.hidden = false;
    } finally {
      entry.disabled = false;
    }
  });
}

export const remoteActions = ["dance", "wave", "handshake", "cheer"] as const;

export function syncRemoteMenu(id: string, selection: number | null, actions: TeachAction[] = []) {
  const menu = document.getElementById(id)!;
  menu.hidden = selection === null;
  const custom = Array.from(menu.children).slice(remoteActions.length);
  if (custom.length !== actions.length || actions.some((action, index) => custom[index].textContent !== action.name)) {
    for (const item of custom) item.remove();
    for (const action of actions) {
      const item = document.createElement("li");
      item.textContent = action.name;
      menu.appendChild(item);
    }
  }
  Array.from(menu.children).forEach((item, index) => item.setAttribute("aria-current", String(selection === index)));
  const selected = selection === null ? undefined : menu.children[selection] as HTMLElement | undefined;
  if (selected) {
    if (selected.offsetTop < menu.scrollTop) menu.scrollTop = selected.offsetTop;
    const bottom = selected.offsetTop + selected.offsetHeight;
    if (bottom > menu.scrollTop + menu.clientHeight) menu.scrollTop = bottom - menu.clientHeight;
  }
}

export function remoteClassroomHelp(lateral: boolean, menuChangesLateral = false, nativeConfirm = false) {
  const motion = lateral
    ? "上、下键控制前后，按住左、右键侧移，松开即停。"
    : "上、下键控制前后，左右单击或长按转向，双击侧移。";
  if (nativeConfirm) return motion + "菜单键打开课堂菜单，上下选择，OK 或右键确认。桌宠可见时，菜单外按 OK 或回车停步并暂停或继续朗读。";
  return motion + (menuChangesLateral
    ? "短按菜单键切换转向或侧移，长按后松开打开动作菜单。"
    : "菜单键选择动作，确认键执行。");
}

export function createRemoteShield() {
  const dialog = document.getElementById("remote-shield") as HTMLDialogElement;
  const classroomPanel = document.getElementById("classroom-panel")!;
  let panelInShield = false;

  function render(status: string, remote: RemoteSession | null, remotePaused: boolean, classroomActive: boolean, lateral: boolean) {
    const visible = (remote?.drive === true && !remote.automatic) || remotePaused;
    const active = visible && remote?.drive === true && remote.ready;
    // Keep the classroom stop beside a running task, inside the remote modal,
    // and for camera-only work when the main movement stop is disabled.
    button("classroom-stop").hidden = !active && !classroomActive && !button("stop-move").disabled;
    if (panelInShield !== active) {
      panelInShield = active;
      const destination = document.getElementById(active ? "classroom-shield" : "classroom-home")!;
      destination.appendChild(classroomPanel);
      // Older WebViews pause an attached video when its parent is reinserted.
      const video = document.getElementById("vision-video") as HTMLVideoElement;
      if (video?.srcObject) void video.play().catch(() => {});
    }
    text("remote-shield-title", remotePaused ? "遥控已暂停" : "小米遥控器控制 Bumi");
    text("remote-shield-close", remotePaused ? "返回控制面板" : "关闭遥控");
    text("remote-shield-help", remote?.ready && !remote.gaitReady
      ? "保持此窗口在前台。按住语音键说指令，松开后执行。"
      : remote?.classroomKeys ? remoteClassroomHelp(lateral, false, remote.nativeConfirm) : "保持此窗口在前台。按住方向键移动或转向，松开即请求停止。");
    syncRemoteMenu("remote-shield-actions", active ? remote?.menuIndex ?? null : null,
      active ? remote?.menuTeachActions : undefined);
    document.getElementById("remote-shield-help")!.hidden = remotePaused;
    document.getElementById("remote-shield-voice")!.hidden = remotePaused;
    text("remote-shield-status", status);
    if (visible && !dialog.open) {
      dialog.showModal();
      dialog.focus();
    } else if (!visible && dialog.open) {
      dialog.close();
    }
  }

  return { dialog, render };
}

export function playRemoteGreeting() {
  const audio = document.getElementById("remote-greeting") as HTMLAudioElement;
  if (audio.paused) void audio.play().catch(() => {});
}

export function stopRemoteGreeting() {
  const audio = document.getElementById("remote-greeting") as HTMLAudioElement;
  if (audio.paused !== false) return;
  audio.pause();
  audio.currentTime = 0;
}

export function bindVolume(volume: HTMLInputElement, setVolume: (percent: number) => void) {
  volume.addEventListener("input", () => { text("volume-value", `${volume.value}%`); });
  button("set-volume").addEventListener("click", () => setVolume(Number(volume.value)));
}
export function bindSpeech(speech: HTMLInputElement, onInput: () => void, speak: (value: string) => void) {
  const submit = button("speak");
  speech.addEventListener("input", onInput);
  speech.addEventListener("keydown", event => {
    if (event.key === "Enter" && !submit.disabled) submit.click();
  });
  submit.addEventListener("click", () => speak(speech.value));
}
export function text(id: string, value: string) {
  const element = document.getElementById(id)!;
  if (element.textContent !== value) element.textContent = value;
}

export function pressControl(control: HTMLButtonElement | undefined, unavailable: string) {
  if (!control || control.disabled || control.hidden) {
    text("voice-status", unavailable);
    return false;
  }
  control.click();
  return true;
}

// Keep each panel mounted so switching views preserves live sessions, input
// and video elements. The native control window must retain its exact URL.
export function bindSectionShortcuts() {
  const toolbar = document.getElementById("control-toolbar")!;
  const sections = Array.from(document.querySelectorAll<HTMLButtonElement>("[data-bumi-target]"), control => ({
    control, target: document.getElementById(control.dataset.bumiTarget!)!,
  }));
  if (!sections.length) return;
  for (const section of sections) {
    section.control.addEventListener("click", () => {
      for (const { control, target } of sections) {
        target.hidden = target !== section.target;
        if (target.hidden) control.removeAttribute("aria-current");
        else control.setAttribute("aria-current", "location");
      }
      section.target.focus({ preventScroll: true });
      // Preserve the connection controls when starting from the top.
      if (window.scrollY > 0) section.target.scrollIntoView({ block: "start" });
    });
  }
  function updateToolbarHeight() {
    document.documentElement.style.setProperty("--toolbar-height", toolbar.offsetHeight + "px");
  }
  if (typeof ResizeObserver === "function") new ResizeObserver(updateToolbarHeight).observe(toolbar);
  else window.addEventListener("resize", updateToolbarHeight);
  updateToolbarHeight();
}

export function bindStickHorizontal(onChange: (previous: boolean) => void) {
  const fieldset = document.getElementById("stick-horizontal") as HTMLFieldSetElement;
  const yaw = document.getElementById("stick-yaw") as HTMLInputElement;
  const lateral = document.getElementById("stick-lateral") as HTMLInputElement;
  const status = document.getElementById("stick-status")!;
  let lateralSelected = false;

  for (const input of [yaw, lateral]) {
    input.addEventListener("change", () => {
      const previous = lateralSelected;
      if (!fieldset.disabled && input.checked) lateralSelected = input === lateral;
      onChange(previous);
    });
  }

  return {
    get lateral() { return lateralSelected; },
    restore(previous: boolean) { lateralSelected = previous; },
    sync({ connected, supportsLateral, gaitSelected, locked }: {
      connected: boolean; supportsLateral: boolean; gaitSelected: boolean; locked: boolean;
    }) {
      if (!connected || !supportsLateral) lateralSelected = false;
      fieldset.disabled = !supportsLateral || locked;
      yaw.checked = !lateralSelected;
      lateral.checked = lateralSelected;
      const hint = !connected ? ""
        : !supportsLateral ? "当前连接的左右操作仅支持转向。"
        : !gaitSelected ? "选择步态后可切换。" : "";
      if (status.textContent !== hint) status.textContent = hint;
    },
  };
}

export function bindManualSpeed(defaultAxis: number, updateRemote: (axis: number) => Promise<unknown> | undefined, render: () => void) {
  const select = document.getElementById("manual-speed") as HTMLSelectElement;
  const key = "keepwork.bumi.manual-speed.v2";
  let axis = defaultAxis;
  let pending = false;
  let error = "";
  try {
    const saved = Number(window.localStorage.getItem(key));
    if (saved === 64 || saved === 72 || saved === defaultAxis) axis = saved;
    else {
      const previous = Number(window.localStorage.getItem("keepwork.bumi.manual-speed.v1"));
      if (previous === 40 || previous === 64) axis = previous === 40 ? 64 : 72;
    }
  } catch { /* Storage may be unavailable. */ }

  select.addEventListener("change", async () => {
    const next = Number(select.value);
    if (select.disabled || (next !== 64 && next !== 72 && next !== defaultAxis) || next === axis) {
      render();
      return;
    }
    error = "";
    const updated = updateRemote(next);
    if (updated) {
      pending = true;
      render();
      try {
        await updated;
      } catch (cause) {
        error = `无法调整遥控速度：${String(cause)}`;
      } finally {
        pending = false;
      }
    }
    if (!error) {
      axis = next;
      try { window.localStorage.setItem(key, String(axis)); } catch { /* Storage may be unavailable. */ }
    }
    render();
  });

  return {
    get axis() { return axis; },
    get pending() { return pending; },
    sync(locked: boolean, hint: string) {
      select.disabled = locked || pending;
      select.value = String(axis);
      text("manual-speed-help", error || hint || "调节屏幕摇杆、方向按钮和小米遥控器方向键的速度。");
    },
  };
}

export const arrowDirections: Record<string, string> = {
  ArrowUp: "forward", ArrowDown: "backward", ArrowLeft: "left", ArrowRight: "right",
};

export function bindManualStick({ axis, defaultAxis, directions, lateral, moving, move, stop, render }: {
  axis: () => number; defaultAxis: number; directions: Record<string, Motion>;
  lateral: () => boolean; moving: () => boolean;
  move: (motion: Motion) => void; stop: () => void; render: () => void;
}) {
  const pad = document.getElementById("direction-pad")!;
  const stick = button("motion-stick");
  let grip: { pointerId: number; x: number; y: number; radius: number } | null = null;
  let stickKey: string | null = null;
  const vector = (vx: number, horizontal: number): Motion =>
    lateral() ? { vx, vyaw: 0, vy: horizontal } : { vx, vyaw: horizontal };
  function step(direction: string) {
    const { vx, vyaw } = directions[direction];
    return vector(Math.sign(vx) * axis(), Math.sign(vyaw) * axis());
  }
  function signedAxis(value: number) {
    const magnitude = Math.round(Math.abs(value) * 127 * axis() / defaultAxis);
    return value < 0 && magnitude > 0 ? -magnitude : magnitude;
  }
  stick.addEventListener("pointerdown", event => {
    if (event.button !== 0 || stick.disabled || grip || stickKey || moving()) return;
    const radius = (pad.getBoundingClientRect().width - stick.getBoundingClientRect().width) / 2;
    if (radius <= 0) return;
    event.preventDefault();
    stick.setPointerCapture(event.pointerId);
    grip = { pointerId: event.pointerId, x: event.clientX, y: event.clientY, radius };
    render();
  });
  stick.addEventListener("pointermove", event => {
    if (!grip || event.pointerId !== grip.pointerId) return;
    const dx = event.clientX - grip.x;
    const dy = event.clientY - grip.y;
    const scale = Math.max(grip.radius, Math.hypot(dx, dy));
    const x = dx / scale;
    const y = dy / scale;
    stick.style.transform = `translate(${x * grip.radius}px, ${y * grip.radius}px)`;
    move(vector(signedAxis(-y), signedAxis(-x)));
  });
  for (const type of ["pointerup", "pointercancel", "lostpointercapture"] as const) {
    stick.addEventListener(type, event => { if (grip?.pointerId === event.pointerId) stop(); });
  }
  stick.addEventListener("keydown", event => {
    const direction = arrowDirections[event.key];
    if (!direction) return;
    event.preventDefault();
    if (stick.disabled || grip || stickKey || event.repeat) return;
    stickKey = event.key;
    move(step(direction));
  });
  stick.addEventListener("keyup", event => { if (event.key === stickKey) stop(); });
  stick.addEventListener("blur", () => { if (grip || stickKey) stop(); });
  stick.addEventListener("contextmenu", event => event.preventDefault());
  return {
    get active() { return !!(grip || stickKey); },
    set disabled(disabled: boolean) { stick.disabled = disabled; },
    step,
    reset() {
      grip = null;
      stickKey = null;
      stick.style.transform = "";
    },
  };
}

export interface Device { id: string; name: string; rssi: number | null }

let deviceList = "";
function renderDevices(picker: HTMLSelectElement, devices: Device[]) {
  const selected = picker.value;
  const serialized = JSON.stringify(devices);
  if (serialized !== deviceList) {
    deviceList = serialized;
    const placeholder = document.createElement("option");
    placeholder.value = "";
    placeholder.textContent = devices.length ? "请选择机器人…" : "未发现 Bumi 设备";
    picker.replaceChildren(placeholder);
    for (const device of devices) {
      const option = document.createElement("option");
      option.value = device.id;
      option.textContent = `${device.name}${device.rssi === null ? "" : ` · ${device.rssi} dBm`}`;
      picker.appendChild(option);
    }
  }
  if (devices.some(device => device.id === selected)) picker.value = selected;
  const device = devices.find(item => item.id === picker.value);
  document.getElementById("device-id")!.textContent = device ? `设备 ID：${device.id}` : "";
}

export function renderConnectionPanel(picker: HTMLSelectElement, snapshot: Snapshot, {
  preferWifi, pending, connecting, disconnecting, moving, teaching,
}: {
  preferWifi: boolean; pending: boolean; connecting: boolean; disconnecting: boolean;
  moving: boolean; teaching: boolean;
}) {
  renderDevices(picker, snapshot.devices);
  const device = snapshot.connected;
  const connected = device !== null;
  const unavailable = !snapshot.available;
  const wifiSupported = snapshot.wifiControlVersion === 1;
  const connectionState = document.getElementById("connection-state")!;
  const onlineDevices = connected ? [] : snapshot.wifiDevices ?? [];
  const online = onlineDevices.length > 0;
  connectionState.dataset.state = connected ? "connected" : pending ? "working" : online ? "online" : "offline";
  const isWifi = snapshot.transport === "wifi";
  const linkKind = isWifi ? (snapshot.wifiIp ? `Wi-Fi（${snapshot.wifiIp}）` : "Wi-Fi") : "BLE";
  const bluetoothLabel = connected ? teaching ? `${linkKind} 已连接 · 示教录制中` : moving ? `${linkKind} 已连接 · 移动控制中` : `${linkKind} 已连接`
    : pending ? "处理中" : online ? `Wi-Fi 在线（${onlineDevices.length}）· 未连接` : "未连接";
  text("connection-state", bluetoothLabel);
  const metrics = document.getElementById("device-metrics")!;
  // Close the setup form on the transition only. Users can reopen it for the camera.
  if (connected && metrics.hidden) (document.getElementById("wifi-panel") as HTMLDetailsElement).open = false;
  metrics.hidden = !connected;
  text("wifi-caption", isWifi && connected && snapshot.robotCameraVersion === 1 ? "Wi-Fi 设置与内置摄像头" : "Wi-Fi 设置与配网");
  const connectHint = preferWifi
    ? wifiSupported ? "选「连接机器人」设置 Wi-Fi，或用蓝牙直连。" : "请用蓝牙直连。"
    : "点「连接机器人」搜索附近的蓝牙设备。";
  text("device-help", device ? `${linkKind} 已连接：${device.name || "Bumi"}`
    : online ? `发现 ${onlineDevices[0].name}${onlineDevices.length > 1 ? ` 等 ${onlineDevices.length} 台机器人` : ""}。展开 Wi-Fi 设置，选中设备后连接。`
      : `在平坦空地按说明书开机，断开手机 App。${connectHint}`);
  const showChoice = !connected && !pending && snapshot.devices.length > 1;
  document.getElementById("device-choice")!.hidden = !showChoice;
  picker.disabled = !showChoice || unavailable;
  const connectionLocked = pending || unavailable || disconnecting;
  const bleDisabled = connectionLocked || (showChoice && !picker.value);
  button("connect").disabled = preferWifi ? connectionLocked || !wifiSupported : bleDisabled;
  button("connect").hidden = connected;
  button("connect-ble").disabled = bleDisabled;
  button("connect-ble").hidden = connected || !preferWifi;
  button("cancel-connect").hidden = !connecting;
  text("connect", pending && !connected ? "请稍候…" : showChoice && !preferWifi ? "连接所选机器人" : "连接机器人");
  text("connect-ble", showChoice ? "蓝牙连接所选机器人" : "蓝牙直连");
  button("rescan").hidden = !showChoice;
  button("rescan").disabled = pending || unavailable;
  button("disconnect").hidden = !connected;
  button("disconnect").disabled = !connected || disconnecting;
  text("battery", snapshot.battery === null ? "—" : `${snapshot.battery}%`);
  const status = snapshot.status;
  text("robot-status", status === null ? "—" : `${bleStatusLabels[status] ?? "状态码"}（${status}）`);
}

export function createTeachPanel(
  name: HTMLInputElement,
  onPlay: (action: TeachAction) => Promise<void>,
  onDelete: (action: TeachAction) => Promise<void>,
) {
  let listKey = "";
  return {
    reset() { listKey = ""; },
    render(snapshot: Snapshot, { pending, disconnecting, controlsBusy, motionFailed, namingTeach, teachRemaining, teachNote }: {
      pending: boolean; disconnecting: boolean; controlsBusy: boolean; motionFailed: boolean;
      namingTeach: boolean; teachRemaining: number; teachNote: string;
    }) {
      const supported = snapshot.teachVersion === 1;
      document.getElementById("teach-panel")!.hidden = !supported;
      if (!supported) return;
      const connected = snapshot.connected !== null;
      const teaching = snapshot.teachRecording === true;
      const controlsLocked = pending || !connected || disconnecting;
      const disabled = controlsBusy || motionFailed;
      button("teach-start").hidden = teaching || namingTeach;
      button("teach-start").disabled = disabled;
      button("teach-stop").hidden = !teaching || namingTeach;
      button("teach-stop").disabled = controlsLocked;
      document.getElementById("teach-timer")!.hidden = !teaching;
      text("teach-timer", teaching ? `录制中 · 剩余 ${teachRemaining} 秒` : "");
      document.getElementById("teach-save-box")!.hidden = !connected || !namingTeach;
      name.disabled = controlsLocked;
      button("teach-save").disabled = controlsLocked || !name.value.trim();
      button("teach-discard").disabled = pending || disconnecting;
      button("teach-refresh").disabled = controlsBusy;
      text("teach-status", teachNote);
      const actions = snapshot.teachActions ?? [];
      const key = JSON.stringify({ connected, disabled, actions });
      if (listKey === key) return;
      listKey = key;
      renderTeachActions(document.getElementById("teach-list")!, actions, connected, disabled, onPlay, onDelete);
    },
  };
}

function renderTeachActions(
  container: HTMLElement,
  actions: TeachAction[],
  connected: boolean,
  disabled: boolean,
  onPlay: (action: TeachAction) => Promise<void>,
  onDelete: (action: TeachAction) => Promise<void>,
) {
  if (!actions.length) {
    const empty = document.createElement("p");
    empty.className = "teach-empty";
    empty.textContent = connected
      ? "暂无已加载的自定义动作。录制保存后或点“刷新动作库”查看。"
      : "连接机器人后自动读取自定义动作。";
    container.replaceChildren(empty);
    return;
  }
  const items: HTMLElement[] = [];
  for (const action of actions) {
    const item = document.createElement("div");
    item.className = "teach-item";
    item.setAttribute("role", "listitem");
    const info = document.createElement("div");
    info.className = "teach-item-info";
    const name = document.createElement("strong");
    name.className = "teach-item-name";
    name.textContent = action.name;
    const metaParts = [`#${action.id}`];
    if (action.duration) metaParts.push(`${action.duration} 秒`);
    if (action.time) metaParts.push(action.time);
    const meta = document.createElement("span");
    meta.className = "teach-item-meta";
    meta.textContent = metaParts.join(" · ");
    info.append(name, meta);
    const buttons = document.createElement("div");
    buttons.className = "teach-item-actions";
    const play = document.createElement("button");
    play.type = "button";
    play.className = "secondary";
    play.textContent = "回放";
    play.disabled = disabled;
    play.dataset.teachPlay = String(action.id);
    play.addEventListener("click", () => { void onPlay(action); });
    const remove = document.createElement("button");
    remove.type = "button";
    remove.className = "teach-delete";
    remove.textContent = "删除";
    remove.disabled = disabled;
    remove.dataset.teachDelete = String(action.id);
    remove.addEventListener("click", () => { void onDelete(action); });
    buttons.append(play, remove);
    item.append(info, buttons);
    items.push(item);
  }
  container.replaceChildren(...items);
}

export const commandLabels: Record<string, string> = {
  battery: "电量已更新", status: "状态已更新", dance: "跳舞指令已发送",
  wave: "挥手指令已发送", handshake: "握手指令已发送", cheer: "欢呼指令已发送",
  standUp: "一键起身指令已发送", standToFall: "一键收纳指令已发送，请在完成后扶稳机器人。",
  walk: "行走模式指令已发送。",
  run: "全身行走模式指令已发送。",
  startTeach: "示教录制已开始，请手动引导 Bumi 手臂摆动。",
  stopTeach: "示教录制已停止。",
  saveTeach: "示教动作保存指令已发送。",
  teachList: "示教动作库已刷新。",
  volume: "音量指令已发送",
  speak: "说话指令已发送（由机器人喇叭播放，无完成回执）。",
  stopSpeak: "停止说话指令（tts_stop）已发送。",
  audioList: "机器人音频列表已刷新。",
  playAudio: "音频播放指令（play_audio）已发送。",
  stopAudio: "停止播放指令（stop_play）已发送。",
  deleteAudio: "音频删除指令（delete_audio）已发送。",
  xmlyPlay: "喜马拉雅播放指令（xmly_play）已发送。",
  xmlyPause: "喜马拉雅暂停指令（xmly_pause）已发送。",
  xmlyStop: "喜马拉雅停止指令（xmly_stop）已发送。",
  xmlyNext: "喜马拉雅下一首指令（xmly_next）已发送。",
  xmlyPrev: "喜马拉雅上一首指令（xmly_prev）已发送。",
};

// BLE status labels used by NOETIX Run 3.2.2 for the gait and power states.
export const bleStatusLabels: Record<number, string> = {
  0: "未启动", 1: "准备", 2: "行走", 3: "全身行走", 26: "保护", 30: "失能",
};

export function bindControlButtons(
  actionButtons: HTMLButtonElement[], queryButtons: HTMLButtonElement[], moveButtons: HTMLButtonElement[],
  { sendPostureCommand, query, move, stop }: {
    sendPostureCommand(action: PostureAction): void;
    query(action: "battery" | "status"): void;
    move(direction: string): void;
    stop(): void;
  },
) {
  button("walk-mode").addEventListener("click", () => sendPostureCommand("walk"));
  button("run-mode").addEventListener("click", () => sendPostureCommand("run"));
  for (const control of actionButtons) {
    control.addEventListener("click", event => {
      const action = control.dataset.command!;
      // Only an actual click on the explicit inline confirmation can stand up
      // directly. Voice-triggered clicks and unknown posture still use a dialog.
      const confirmed = event.isTrusted && document.getElementById("posture-controls")!.dataset.phase === "down";
      if (!confirmed && action === "standUp" && !window.confirm("请确认 Bumi 已开机并正面朝上平躺，四肢自然放在腰部两侧、双腿伸直；地面平坦不打滑，脚底无异物，周围 3m × 3m 内没有杂物或行人。\n\n确定执行一键起身吗？")) return;
      if (action === "standToFall" && !window.confirm("请确认 Bumi 当前处于站立姿态，地面平坦不打滑，周围没有杂物或行人。收纳完成后需要立即将机器人扶稳并坐于地面。\n\n确定执行一键收纳吗？")) return;
      sendPostureCommand(action as PostureAction);
    });
  }
  for (const control of queryButtons) {
    control.addEventListener("click", () => {
      const action = control.dataset.query as "battery" | "status";
      query(action);
    });
  }
  for (const control of moveButtons) {
    const start = () => {
      if (!control.disabled) move(control.dataset.move!);
    };
    control.addEventListener("pointerdown", event => {
      if (event.button !== 0) return;
      event.preventDefault();
      control.setPointerCapture(event.pointerId);
      start();
    });
    for (const event of ["pointerup", "pointercancel", "lostpointercapture"]) control.addEventListener(event, stop);
    control.addEventListener("keydown", event => {
      if ((event.key === " " || event.key === "Enter") && !event.repeat) {
        event.preventDefault();
        start();
      }
    });
    control.addEventListener("keyup", event => {
      if (event.key === " " || event.key === "Enter") stop();
    });
    control.addEventListener("blur", stop);
    control.addEventListener("contextmenu", event => event.preventDefault());
  }
}
