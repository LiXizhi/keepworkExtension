import type { FirmwareState, Request, Snapshot } from "./bumi-control-types";
import { button, text } from "./bumi-workspace";
import { bindFirmware } from "./bumi-firmware";
import { bindUnbind } from "./bumi-unbind";

export function bindDeviceSettings(get: () => Snapshot,
    request: (action: Request, success: string, activity: string) => Promise<void>,
    onFirmware: (state: FirmwareState) => void) {
  const unbind = bindUnbind();
  const firmware = bindFirmware(get, onFirmware, action => {
    if (action.operation === "firmwareCheck") {
      void request(action, "已检查机器人固件。", "正在检查固件…");
    } else {
      void request(action, "请查看「机器人固件」中的更新进度。", "正在核对版本、机器人状态和电量…");
    }
  });

  function requestRobotVoice(enabled?: boolean) {
    const snapshot = get();
    const connectionId = snapshot.connectionId;
    if (snapshot.robotVoiceVersion !== 1 || !snapshot.connected || !connectionId) return;
    if (snapshot.robotVoiceWriteOnly && enabled === undefined) return;
    void request({ operation: "robotVoice", connectionId, enabled },
      "已读取 Bumi 的语音交互状态。", enabled === undefined ? "正在读取语音交互状态…" :
        snapshot.robotVoiceWriteOnly ? "正在发送语音开关指令…" : "正在发送语音开关指令并等待 Bumi 回报…");
  }

  button("robot-voice-off")?.addEventListener("click", () => requestRobotVoice(false));
  button("robot-voice-on")?.addEventListener("click", () => requestRobotVoice(true));
  button("robot-voice-read")?.addEventListener("click", () => requestRobotVoice());

  function render({ updating, unbindBlocked, voiceBlocked, firmwareBlocked }: {
    updating: boolean; unbindBlocked: boolean; voiceBlocked: boolean; firmwareBlocked: boolean;
  }) {
    const snapshot = get();
    const connected = !!snapshot.connected;
    const unavailable = !snapshot.available;
    unbind.render(snapshot.robotUnbindVersion === 1, unbindBlocked);
    firmware.render(firmwareBlocked);
    for (const id of ["manual-controls", "classroom-home", "robot-actions", "wifi-panel"]) {
      const section = document.getElementById(id);
      if (section) section.inert = updating;
    }
    const robotVoicePanel = document.getElementById("robot-voice-panel");
    if (robotVoicePanel) {
      robotVoicePanel.hidden = snapshot.robotVoiceVersion !== 1;
      const voiceReady = connected && !!snapshot.connectionId && !unavailable && !voiceBlocked;
      const writeOnly = snapshot.robotVoiceWriteOnly === true;
      const enabled = connected && !writeOnly ? snapshot.robotVoiceEnabled : undefined;
      const sent = snapshot.robotVoiceSent;
      text("robot-voice-status", !connected ? "请先连接 Bumi" :
        writeOnly ? "Windows 蓝牙只能发送开关指令，请通过 Wi-Fi 读取状态。" :
        enabled === undefined && typeof sent === "boolean" ? (sent ? "开启" : "关闭") + "指令已发送，状态未确认" :
        enabled === undefined ? "状态未确认" : enabled ? "已开启" : "已关闭");
      button("robot-voice-off").disabled = !voiceReady || enabled === false;
      button("robot-voice-on").disabled = !voiceReady || enabled === true;
      button("robot-voice-read").disabled = !voiceReady || writeOnly;
    }
  }

  return { render };
}

export function robotVoiceResult(request: Extract<Request, { operation: "robotVoice" }>, snapshot: Snapshot, success: string) {
  if (snapshot.connectionId !== request.connectionId) throw new Error("Bumi 连接已改变。");
  if (snapshot.robotVoiceWriteOnly && request.enabled !== undefined) {
    success = (request.enabled ? "开启" : "关闭") + "指令已发送，无法通过蓝牙确认结果。";
  } else if (snapshot.transport === "wifi" && request.enabled !== undefined &&
      snapshot.robotVoiceSent === request.enabled && snapshot.robotVoiceEnabled === undefined) {
    success = (request.enabled ? "开启" : "关闭") + "指令已发送，Bumi 未回报语音状态。请在 NOETIX Run 中核对语音开关和固件更新。";
  } else if (typeof snapshot.robotVoiceEnabled !== "boolean") {
    throw new Error("未能确认原 Bumi 的语音交互状态。");
  } else if (request.enabled !== undefined && request.enabled !== snapshot.robotVoiceEnabled) {
    throw new Error("Bumi 回报的语音交互状态与设置不同。");
  }
  return success;
}

export function requestFailure(request: Request, snapshot: Snapshot) {
  if (request.operation === "firmwareUpdate" || request.operation === "firmwareCheck") {
    return request.operation === "firmwareUpdate" ? "固件更新请求未获确认。" : "未能检查固件。";
  } else if (request.operation === "robotVoice") {
    return "本次语音交互操作未获确认。";
  } else if (request.operation === "send" && request.command.action === "battery") {
    return "本次电量查询未完成。";
  } else {
    return snapshot.transport === "wifi"
      ? "操作未完成，请检查机器人与 Wi-Fi 状态后重试。"
      : "操作未完成，请检查机器人与蓝牙状态后重试。";
  }
}
