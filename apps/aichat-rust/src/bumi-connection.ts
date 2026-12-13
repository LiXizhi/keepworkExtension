import { invoke } from "@tauri-apps/api/core";
import type { Request, Snapshot } from "./bumi-control-types";
import { button, commandLabels } from "./bumi-workspace";

export const connectionHint = "每轮搜索约 20 秒，未发现设备会再搜一轮。连接失败后最多自动重试 3 次。";
const CONNECT_RETRY_MS = 20_000;
const MAX_CONNECT_RETRIES = 3;
const STATUS_RETRY_MS = 1_000;
const MAX_STATUS_RETRIES = 3;

// Background reads never replace a newer snapshot, reset the current operation
// or claim the manual control panel while the remote is being prepared.
export function bindBatteryRefresh(current: () => Snapshot, busy: () => boolean, render: () => void) {
  const period = 10 * 60_000;
  let timer: number | undefined;
  let reading: string | undefined;
  let closed = false;
  let generation = 0;
  function schedule(delay = 250) {
    window.clearTimeout(timer);
    const link = current().connectionId;
    if (closed || !link || !current().connected) return;
    timer = window.setTimeout(async () => {
      if (closed || current().connectionId !== link || !current().connected) return;
      if (reading === link) return;
      if (busy()) { schedule(2000); return; }
      reading = link;
      const stamp = ++generation;
      try {
        const request: Request = { operation: "send", command: { action: "battery" }, connectionId: link };
        const next = await invoke<Snapshot>("bumi_control", { request });
        if (stamp === generation && next.connectionId === link && current().connectionId === link
          && current().connected && next.battery != null) {
          current().battery = next.battery;
          render();
        }
      } catch {
        // A stopped or busy link should not replace the operator's feedback.
      } finally {
        if (reading === link) reading = undefined;
        if (stamp === generation && current().connectionId === link) schedule(period);
      }
    }, delay);
  }
  window.addEventListener("bumi:console-hidden", () => schedule());
  window.addEventListener("bumi:console-shown", () => schedule());
  window.addEventListener("pagehide", () => { closed = true; generation++; window.clearTimeout(timer); });
  return {
    connected() {
      generation++;
      // Windows BLE already tries a bounded prefetch before exposing the link.
      schedule(current().transport === "ble" && current().battery != null ? period : 250);
    },
    queried() { generation++; schedule(period); },
  };
}

export function createPostureMonitor() {
  type Change = "standUp" | "standToFall";
  let active: { action: Change } | null = null;
  async function run(action: Change, { state, request, render, confirmedWalk }: Pick<ConnectionOptions, "state" | "request" | "render" | "confirmedWalk">,
    moving: () => boolean) {
    const link = state.snapshot.connectionId;
    const wait = active = { action };
    const sameLink = () => active === wait && !state.leaving && !state.disconnecting && state.snapshot.connected && state.snapshot.connectionId === link;
    const owner = link ? { connectionId: link } : {};
    try {
      await request({ operation: "send", command: { action }, ...owner }, commandLabels[action]);
      if (!sameLink() || state.error) return false;
      for (let n = 0; n < 10; n++) {
        await new Promise<void>(resolve => window.setTimeout(resolve, 1200));
        if (!sameLink()) return false;
        if (state.pending || moving()) continue;
        await request({ operation: "send", command: { action: "status" }, ...owner }, "", "正在确认机器人姿态…");
        if (!sameLink() || state.error) return false;
        const status = state.snapshot.status;
        if (action === "standUp" ? status === 1 || status === 2 || status === 3 : status === 0) {
          if (action === "standUp" && link && state.snapshot.remoteAutoRoute === true) {
            // One mode request per confirmed rise. Never replay a failed write
            // or queue a direction that was pressed while waiting for posture.
            if (state.pending || moving()) return false;
            await request({ operation: "send", command: { action: "walk" }, ...owner }, "", "正在进入普通行走模式…");
            if (!sameLink() || state.error) return false;
            await request({ operation: "send", command: { action: "status" }, ...owner }, "", "正在确认行走模式…", "walk");
            if (!sameLink() || state.error) return false;
            state.operation = confirmedWalk() ? "已进入普通行走模式，按方向键移动，松开即停。"
              : "已起身，行走模式尚未确认。请查询状态后重试。";
            return confirmedWalk();
          }
          state.operation = action === "standUp" ? "已起身。请确认站稳后选择行走模式。" : "已收纳，请扶稳机器人。";
          return true;
        }
        if (status === 26 || status === 30) break;
      }
      state.operation = "尚未确认姿态，请查看机器人并查询状态。";
      return false;
    } finally {
      if (active === wait) { active = null; render(); }
    }
  }
  return { run, action: () => active?.action ?? null, cancel() { active = null; } };
}

interface ConnectionAttempt { id: string; retryTimer?: number }
interface ConnectionOptions {
  pageId: string;
  picker: HTMLSelectElement;
  render(): void;
  request(request: Request, success?: string, activity?: string, confirmingGait?: "walk" | "run"): Promise<void>;
  acceptSnapshot(snapshot: Snapshot): void;
  watchRobotDisconnect(): Promise<void>;
  tryAutomaticRemote(): Promise<void> | undefined;
  onStatus?(): Promise<unknown> | undefined;
  confirmedWalk(): boolean;
  remoteDriving(): boolean;
  isLost(id: string): boolean;
  onConnected(): Promise<unknown> | undefined;
  state: {
    readonly snapshot: Snapshot;
    readonly disconnecting: boolean;
    readonly leaving: boolean;
    pending: boolean;
    error: string;
    operation: string;
  };
}

export function createBumiConnection(options: ConnectionOptions) {
  const { pageId, picker, render, request, acceptSnapshot, watchRobotDisconnect, tryAutomaticRemote,
    confirmedWalk, remoteDriving, isLost, onConnected, onStatus, state } = options;
  let nextAttempt = 0;
  let connectionAttempt: ConnectionAttempt | null = null;
  let toolbarConnectionId: string | undefined;

  async function readConnectedRobot() {
    if (!state.snapshot.connected || state.disconnecting) return;
    const name = state.snapshot.connected.name || "Bumi";
    const link = state.snapshot.connectionId;
    let batteryError = "";
    if (state.snapshot.battery == null) {
      await request(
        { operation: "send", command: { action: "battery" } },
        `已连接 ${name}。电量已更新。`,
        `已连接 ${name}。正在查询电量和状态…`,
      );
      batteryError = state.error;
    }
    if (!state.snapshot.connected || state.snapshot.connectionId !== link || state.disconnecting || remoteDriving()) return;
    if (confirmedWalk() && state.snapshot.status != null) return;
    await request(
      { operation: "send", command: { action: "status" } },
      batteryError ? `已连接 ${name}。状态已更新。` : `已连接 ${name}。电量和状态已更新。`,
      `已连接 ${name}。正在查询状态…`,
    );
    if (!batteryError || !state.snapshot.connected || state.snapshot.connectionId !== link || state.disconnecting) return;
    if (state.error) {
      state.error = `${batteryError} ${state.error}`;
      render();
      return;
    }
    state.error = batteryError;
    state.operation = `已连接 ${name}。状态已更新，电量查询未完成。`;
    render();
  }
  async function tryConnection(selectedId: string, retry = 0) {
    const attempt: ConnectionAttempt = { id: `${pageId}-${++nextAttempt}` };
    const started = Date.now();
    const prefix = retry ? `第 ${retry}/${MAX_CONNECT_RETRIES} 次重试。` : "";
    connectionAttempt = attempt;
    state.pending = true;
    state.error = "";
    let id = selectedId;
    let diagnosticStop: Promise<unknown> | undefined;
    try {
      if (!id) {
        state.operation = prefix + "正在查找附近的 Bumi，请等待约 20 秒。未发现时会再搜一轮。";
        render();
        const found = await invoke<Snapshot>("bumi_control", { request: { operation: "scan", attemptId: attempt.id } });
        if (connectionAttempt !== attempt) return;
        acceptSnapshot(found);
        if (state.snapshot.devices.length > 1) {
          state.operation = `发现 ${state.snapshot.devices.length} 台设备，请选择要连接的一台。`;
          return;
        }
        id = state.snapshot.devices[0]?.id;
        if (!id) throw "未发现 Bumi。请确认机器人已开机，且未连接手机 App。";
      }
      state.operation = prefix + "正在连接机器人并检查步态…";
      render();
      if (state.snapshot.remoteAutoRoute === true) await watchRobotDisconnect().catch(() => {});
      if (connectionAttempt !== attempt) return;
      const result = await invoke<Snapshot>("bumi_control", { request: { operation: "connect", id, attemptId: attempt.id } });
      if (connectionAttempt !== attempt) return;
      acceptSnapshot(result);
      if (!state.snapshot.connected) throw "未能连接 Bumi。";
      diagnosticStop = onConnected();
      state.operation = `已连接 ${state.snapshot.connected.name || "Bumi"}。${confirmedWalk() ? "已进入行走模式。" : ""}`;
    } catch (cause) {
      if (connectionAttempt !== attempt) return;
      state.error = String(cause);
      if (retry === MAX_CONNECT_RETRIES) {
        state.operation = `已重试 ${MAX_CONNECT_RETRIES} 次，仍未连接。请检查机器人和系统蓝牙后重新连接。`;
        return;
      }
      // Native discovery needs its full scan window. Wait only the remainder
      // after a fast failure, and never overlap two Bluetooth operations.
      const remaining = Math.max(0, CONNECT_RETRY_MS - (Date.now() - started));
      state.operation = remaining
        ? `将在 ${Math.ceil(remaining / 1000)} 秒后进行第 ${retry + 1}/${MAX_CONNECT_RETRIES} 次重试。`
        : `即将进行第 ${retry + 1}/${MAX_CONNECT_RETRIES} 次重试。`;
      attempt.retryTimer = window.setTimeout(() => {
        if (connectionAttempt === attempt) void tryConnection(selectedId, retry + 1);
      }, remaining);
      render();
      return;
    } finally {
      if (connectionAttempt === attempt && attempt.retryTimer === undefined) {
        connectionAttempt = null;
        state.pending = false;
        render();
      }
    }
    const link = state.snapshot.connectionId;
    await diagnosticStop;
    if (state.snapshot.connectionId !== link || state.disconnecting) return;
    await tryAutomaticRemote();
    // The BLE queries share the command channel with motion and may stop it.
    if (!remoteDriving() && state.snapshot.connectionId === link) await readConnectedRobot();
  }

  async function cancelConnection() {
    const attempt = connectionAttempt;
    if (!attempt) return;
    connectionAttempt = null;
    state.operation = "正在取消连接…";
    state.error = "";
    render();
    try {
      if (attempt.retryTimer !== undefined) {
        window.clearTimeout(attempt.retryTimer);
      } else {
        acceptSnapshot(await invoke<Snapshot>("bumi_control", {
          request: { operation: "cancelConnection", attemptId: attempt.id },
        }));
      }
      state.operation = "已取消连接。";
    } catch (cause) {
      state.error = String(cause);
      state.operation = "已停止重试，未能确认蓝牙连接状态。";
    } finally {
      state.pending = false;
      render();
    }
  }

  function connectRobot() {
    if (state.pending || state.disconnecting || state.snapshot.connected || !state.snapshot.available) return;
    if (state.snapshot.devices.length > 1) {
      if (picker.value) void tryConnection(picker.value);
      return;
    }
    void tryConnection("");
  }
  function rescanRobots() {
    if (state.pending || state.disconnecting || state.snapshot.connected || !state.snapshot.available) return;
    picker.value = "";
    void tryConnection("");
  }

  async function syncToolbarConnection(id: string, retries = MAX_STATUS_RETRIES) {
    if (state.leaving || state.disconnecting || toolbarConnectionId !== id || id === state.snapshot.connectionId || isLost(id)) return;
    if (retries < MAX_STATUS_RETRIES && state.snapshot.connected) return;
    if (state.pending) {
      window.setTimeout(() => void syncToolbarConnection(id, retries), STATUS_RETRY_MS);
      return;
    }
    await request({ operation: "status" });
    if (toolbarConnectionId !== id || state.leaving || state.disconnecting || isLost(id)) return;
    if (state.snapshot.connectionId !== id) {
      // A failed BLE status probe leaves the previous snapshot in place.
      // Retry the read for this notification before arming either input path.
      if (!state.snapshot.connected && state.error.startsWith("蓝牙操作超时，") && retries > 0) {
        window.setTimeout(() => void syncToolbarConnection(id, retries - 1), STATUS_RETRY_MS);
      }
      return;
    }
    await onConnected();
    render();
    await tryAutomaticRemote();
  }

  function handleVoiceCommand(phrase: string, note: (message: string) => void) {
    if (phrase === "连接" || phrase === "连接机器人") {
      if (state.snapshot.connected) {
        note("已经连上了。");
        return true;
      }
      if (state.snapshot.devices.length > 1 && !picker.value) {
        note("发现多台设备，请先在列表里选择一台。");
        return true;
      }
      note(state.snapshot.devices.length > 1 ? "正在连接所选机器人…" : "正在查找机器人，请等待约 20 秒。");
      connectRobot();
      return true;
    }
    if (phrase === "重新查找") {
      note("正在重新查找，请等待约 20 秒。");
      rescanRobots();
      return true;
    }
    return false;
  }

  function initialize() {
    render();
    picker.addEventListener("change", () => {
      state.error = "";
      if (!state.snapshot.connected && !state.pending && state.snapshot.devices.length > 1 && picker.value) {
        connectRobot();
        return;
      }
      render();
    });
    button("cancel-connect").addEventListener("click", () => { void cancelConnection(); });
    button("rescan").addEventListener("click", () => { void rescanRobots(); });
    const initialStatus = request({ operation: "status" }).then(() => onStatus?.()).then(tryAutomaticRemote);
    window.addEventListener("bumi:toolbar-connected", event => {
      const id = (event as CustomEvent<string>).detail;
      toolbarConnectionId = id;
      void initialStatus.then(() => syncToolbarConnection(id));
    });
    window.addEventListener("aichat:device-connect", () => {
      void initialStatus.then(() => {
        if (state.leaving || connectionAttempt || state.snapshot.connected) return;
        if (!picker.disabled && !picker.value) picker.focus();
        else connectRobot();
      });
    });
  }

  return {
    initialize, connectRobot, connecting: () => connectionAttempt !== null,
    handleVoiceCommand, cancel: cancelConnection,
  };
}
