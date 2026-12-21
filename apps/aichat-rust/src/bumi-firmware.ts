import type { FirmwareState, Request, Snapshot } from "./bumi-control-types";
import { listen } from "@tauri-apps/api/event";

type Update = Extract<Request, { operation: "firmwareUpdate" }>;
const labels: Record<FirmwareState["phase"], string> = {
  idle: "", requested: "等待机器人回报", downloading: "正在下载", downloaded: "下载完成，等待安装",
  installing: "正在安装", succeeded: "机器人已报告更新成功", failed: "机器人已报告更新失败",
};

export function firmwareBusy(s: Snapshot) {
  return !!s.connected && s.transport === "wifi" && !!s.firmware &&
    ["requested", "downloading", "downloaded", "installing"].includes(s.firmware.phase);
}

export function bindFirmware(get: () => Snapshot, onReport: (state: FirmwareState) => void,
    submit: (request: Update | { operation: "firmwareCheck"; connectionId: string }) => void) {
  const element = (id: string) => document.getElementById("firmware-" + id)!;
  const panel = element("panel") as HTMLDetailsElement;
  const dialog = element("confirm") as HTMLDialogElement;
  const check = element("check") as HTMLButtonElement;
  const update = element("update") as HTMLButtonElement;
  const progress = element("progress") as HTMLProgressElement;
  let confirmation: Update | undefined;
  let listening = false;
  let waiting = false;
  let stalled = false;
  let timer: number | undefined;
  let lastReport = "";

  function matches(s: Snapshot, request: Update) {
    return s.connectionId === request.connectionId && s.transport === "wifi" &&
      s.firmware?.hasUpdate === true && s.firmware.phase === "idle" &&
      s.firmware.currentVersion === request.currentVersion && s.firmware.serverVersion === request.targetVersion;
  }

  function monitor() {
    if (listening || waiting) return;
    waiting = true;
    void listen<{ connectionId: string; firmware: FirmwareState }>("bumi:firmware", ({ payload }) => {
      const s = get();
      if (s.connectionId === payload.connectionId && s.transport === "wifi" && s.firmwareUpdateVersion === 1 &&
          !(s.firmware && payload.firmware.revision < s.firmware.revision)) {
        onReport(payload.firmware);
      }
    }, { target: "bumi-control" }).then(() => {
      listening = true;
      render(blocked);
    }).catch(() => {
      waiting = false;
      element("hint").textContent = "无法监听更新进度，请重新打开控制台后再试。";
    });
  }

  // A confirmation is always scoped to the exact offer shown to the operator.
  check.addEventListener("click", () => {
    const { connectionId } = get();
    if (!check.disabled && connectionId) submit({ operation: "firmwareCheck", connectionId });
  });
  update.addEventListener("click", () => {
    const { connected, connectionId, firmware: info } = get();
    if (update.disabled || !connected || !connectionId || !info?.currentVersion || !info.serverVersion) return;
    confirmation = { operation: "firmwareUpdate", connectionId,
      currentVersion: info.currentVersion, targetVersion: info.serverVersion };
    element("target").textContent = `${connected.name}　${info.currentVersion} → ${info.serverVersion}`;
    dialog.showModal();
  });
  element("cancel").addEventListener("click", () => dialog.close());
  element("start").addEventListener("click", () => {
    const request = confirmation;
    if (!dialog.open || !request || update.disabled || !matches(get(), request)) return;
    confirmation = undefined;
    dialog.close();
    submit(request);
  });

  let blocked = true;
  function render(controlsBusy: boolean) {
    blocked = controlsBusy;
    const s = get();
    const info = s.firmware;
    const wifi = s.transport === "wifi";
    const busy = firmwareBusy(s);
    panel.hidden = s.firmwareUpdateVersion !== 1 || !s.connected;
    check.disabled = panel.hidden || !wifi || !s.connectionId || controlsBusy || busy;
    const offer = info?.hasUpdate === true && !!info.currentVersion && !!info.serverVersion &&
      info.currentVersion !== info.serverVersion && info.phase === "idle";
    update.hidden = !offer || !wifi;
    update.disabled = update.hidden || check.disabled || !listening;
    if (dialog.open && (!confirmation || !matches(s, confirmation) || update.disabled)) dialog.close();
    const key = busy ? `${s.connectionId}/${info?.phase}/${info?.progress}` : "";
    if (lastReport !== key) {
      lastReport = key;
      window.clearTimeout(timer);
      stalled = false;
      if (busy) {
        panel.open = true;
        timer = window.setTimeout(() => { stalled = true; render(blocked); }, 30000);
      }
    }
    if (panel.hidden) return;
    if (wifi) monitor();
    element("version").textContent = wifi ? info?.currentVersion ?? "" : "";
    const badge = element("badge");
    const phase = info?.phase ?? "idle";
    const percent = typeof info?.progress === "number" ? info.progress : undefined;
    const stage = labels[phase] + (busy && percent !== undefined ? ` · ${Math.min(99, percent)}%` : "");
    badge.dataset.phase = phase;
    badge.textContent = !wifi ? "需 Wi-Fi" : stage || (offer ? "可更新至 " + info.serverVersion : "");
    element("status").textContent = !wifi ? "请通过 Wi-Fi 连接 Bumi" :
      stage || (offer ? `当前版本 ${info.currentVersion} → 新版本 ${info.serverVersion}` :
        info?.hasUpdate === false ? "已是最新版本" : "未获取到完整的更新信息");
    progress.hidden = !busy;
    if (percent === undefined) progress.removeAttribute("value");
    else progress.value = Math.min(99, percent);
    element("notes").hidden = !offer || !info.description;
    element("notes").textContent = offer ? info.description : "";
    element("hint").textContent = !wifi ? "蓝牙连接无法更新固件。" :
      stalled ? "暂未收到新的进度。请保持供电，不要重复更新。若机器人已重启，请重新连接核对版本。" :
      busy ? "请保持供电和 Wi-Fi 连接。更新期间请勿操作机器人或关闭控制台。" :
      phase === "succeeded" ? "请在机器人重启后重新连接，核对当前版本。" :
      phase === "failed" ? "请确认机器人已停止更新，检查电量和网络后重新检查版本。" :
      offer ? "机器人将自行下载并安装。请先停稳机器人，确保电量至少为 30%。" :
      info?.hasUpdate === false ? "" : "请检查机器人联网状态，再点「检查更新」。";
  }
  return { render };
}
