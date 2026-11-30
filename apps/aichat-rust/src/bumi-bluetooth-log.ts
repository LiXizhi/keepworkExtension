import type { BluetoothMessage } from "./bumi-control-types";
import { listen } from "@tauri-apps/api/event";

export function bindBluetoothLog(listening: () => boolean, onListening: (active: boolean) => void) {
  const clear = document.getElementById("clear-messages") as HTMLButtonElement;
  let messages: BluetoothMessage[] = [];
  let sentFrames = 0;
  let receivedFrames = 0;
  let eventsRegistered = false;

  function renderLogStatus() {
    const status = document.getElementById("listener-status")!;
    status.textContent = listening() && eventsRegistered
      ? `监听中 · 发送 ${sentFrames} 条 · 接收 ${receivedFrames} 条`
      : messages.length ? `监听已停止 · 保留 ${messages.length} 条` : "未开启监听";
    clear.disabled = !messages.length;
  }

  function clearMessages() {
    messages = [];
    sentFrames = receivedFrames = 0;
    const empty = document.createElement("p");
    empty.className = "log-empty";
    empty.textContent = "开启监听后，点“查询电量”可检查蓝牙收发。";
    document.getElementById("message-log")!.replaceChildren(empty);
    renderLogStatus();
  }

  function appendMessage(message: BluetoothMessage) {
    const log = document.getElementById("message-log")!;
    const follow = log.scrollHeight - log.scrollTop - log.clientHeight < 48;
    if (!messages.length) log.replaceChildren();
    messages.push(message);
    if (message.direction === "tx") sentFrames++;
    else receivedFrames++;
    const received = new Date(message.receivedAt);
    const item = document.createElement("article");
    item.className = "message-item";
    const heading = document.createElement("div");
    heading.className = "message-heading";
    const time = document.createElement("time");
    time.textContent = `${received.toLocaleTimeString("zh-CN", { hour12: false })}.${String(received.getMilliseconds()).padStart(3, "0")}`;
    const summary = document.createElement("strong");
    summary.textContent = `${message.direction === "tx" ? "发送" : "接收"} · ${message.summary}`;
    heading.append(time, summary);
    const hex = document.createElement("code");
    hex.className = "message-hex";
    hex.textContent = message.hex.trim();
    const meta = document.createElement("span");
    meta.className = "message-meta";
    meta.textContent = `${message.size} 字节${message.truncated ? " · 显示已截断" : ""}`;
    item.append(heading, hex, meta);
    if (message.text) {
      const content = document.createElement("p");
      content.className = "message-text";
      content.textContent = message.text;
      item.appendChild(content);
    }
    log.appendChild(item);
    if (messages.length > 200) {
      messages.shift();
      log.firstElementChild?.remove();
    }
    renderLogStatus();
    if (follow) log.scrollTop = log.scrollHeight;
  }

  async function register() {
    if (eventsRegistered) return;
    const options = { target: "bumi-control" };
    const unlisten = await listen<BluetoothMessage>("bumi:message", event => appendMessage(event.payload), options);
    try {
      await listen<{ active: boolean }>("bumi:listener", event => {
        onListening(event.payload.active);
      }, options);
      eventsRegistered = true;
    } catch (cause) {
      await unlisten();
      throw cause;
    }
  }

  clear.addEventListener("click", clearMessages);
  return { render: renderLogStatus, register, clear: clearMessages, get active() { return listening() && eventsRegistered; } };
}
