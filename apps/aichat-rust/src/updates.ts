import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { UpdateComponentStatus, UpdatesSnapshot, UpdatesWindowBridge } from "./types";

function ensureUpdatesBridge(): UpdatesWindowBridge {
  if (window.updates) return window.updates;
  const listeners = new Set<(snapshot: UpdatesSnapshot) => void>();
  const listening = listen<UpdatesSnapshot>("aichat-desktop:update-status", (event) => {
    for (const cb of listeners) {
      try {
        cb(event.payload);
      } catch {
        // Ignore listener error
      }
    }
  });
  const api: UpdatesWindowBridge = Object.freeze({
    status(): Promise<UpdatesSnapshot> {
      return listening.then(() => invoke<UpdatesSnapshot>("updates_window_status"));
    },
    check(): Promise<UpdatesSnapshot> {
      return invoke<UpdatesSnapshot>("updates_window_check");
    },
    mcp(): Promise<UpdatesSnapshot> {
      return invoke<UpdatesSnapshot>("updates_window_apply_mcp");
    },
    desktop(): Promise<UpdatesSnapshot> {
      return invoke<UpdatesSnapshot>("updates_window_apply_desktop");
    },
    subscribe(callback: (snapshot: UpdatesSnapshot) => void): () => void {
      if (typeof callback !== "function") return () => {};
      listeners.add(callback);
      return () => {
        listeners.delete(callback);
      };
    },
  });
  Object.defineProperty(window, "updates", {
    value: api,
    writable: false,
    configurable: false,
  });
  return api;
}

const api = ensureUpdatesBridge();
const checkBtn = document.getElementById("check") as HTMLButtonElement;
const componentsContainer = document.getElementById("components") as HTMLElement;
const checkStatus = document.getElementById("check-status") as HTMLElement;
const activeStates = new Set(["checking", "downloading", "verifying", "unpacking", "installing", "restarting"]);
let current: UpdatesSnapshot | undefined;
let pending: { id: "check" | "mcp" | "desktop"; observed: boolean } | null = null;
let checkError = "";
const actionErrors: Partial<Record<"mcp" | "desktop", string>> = {};

function percentage(item: UpdateComponentStatus): number | undefined {
  return typeof item.progress === "number" && Number.isFinite(item.progress)
    ? Math.round(Math.max(0, Math.min(100, item.progress))) : undefined;
}

function describeComponentStatus(item: UpdateComponentStatus): string {
  const parts: string[] = [];
  if (item.state === "checking") parts.push("正在检查更新…");
  else if (item.state === "downloading") {
    const value = percentage(item);
    const pct = value === undefined ? "" : ` ${value}%`;
    parts.push(`正在下载更新${pct}…`);
  } else if (item.state === "verifying") {
    parts.push("正在校验更新包…");
  } else if (item.state === "unpacking") {
    parts.push("正在解压更新包…");
  } else if (item.state === "installing") {
    parts.push(item.id === "desktop" ? "正在准备安装，请确认更新提示；应用将退出并重新打开…" : "正在安装 MCP 更新…");
  } else if (item.state === "restarting") {
    parts.push("正在重启 MCP 服务并检查是否可用…");
  } else if (item.state === "ready") {
    parts.push(item.id === "desktop" ? "已下载并校验" : "已下载，可以更新");
  } else if (item.state === "up-to-date") {
    parts.push("当前无需更新");
  } else if (item.state === "error") {
    parts.push("更新未完成");
  } else {
    parts.push("等待检查");
  }
  if (item.stale) {
    parts.push("（显示上次检查结果）");
  }
  if (item.error) {
    parts.push(`\n${item.error}`);
  }
  return parts.join("");
}

function renderCard(
  item: UpdateComponentStatus,
  buttonLabel: string,
  dateLabel: string,
  onApply: () => void
): HTMLElement {
  if (pending && !pending.observed && (pending.id === "check" || pending.id === item.id)
      && !activeStates.has(item.state)) {
    item = { ...item, state: pending.id === "check" ? "checking" : "installing", progress: null, error: "" };
  }
  const active = activeStates.has(item.state);
  const section = document.createElement("section");
  section.setAttribute("aria-busy", String(active));
  const h2 = document.createElement("h2");
  h2.textContent = item.title;
  section.appendChild(h2);

  const dl = document.createElement("dl");
  const addRow = (dtText: string, ddText: string, suffix?: string): void => {
    const dt = document.createElement("dt");
    dt.textContent = dtText;
    const dd = document.createElement("dd");
    dd.textContent = ddText || "—";
    if (suffix) dd.append(document.createElement("wbr"), suffix);
    dl.append(dt, dd);
  };

  addRow("当前安装版本", item.installedVersion || "未知");
  if (item.id === "mcp" && item.owner && item.owner !== "desktop") {
    addRow("正在运行", item.runningVersion || item.installedVersion || "未知", `（${item.owner}）`);
  }
  addRow("远端最新版本", item.latestVersion || "未知");
  addRow(dateLabel, item.publishedAt || "—");
  if (item.pendingVersion) addRow("待安装版本", item.pendingVersion);
  section.appendChild(dl);

  if (active) {
    const progress = document.createElement("progress");
    progress.max = 100;
    progress.setAttribute("aria-label", `${item.title} ${describeComponentStatus(item).split("\n")[0]}`);
    const value = percentage(item);
    if (item.state === "downloading" && value !== undefined) {
      progress.value = value;
    }
    section.appendChild(progress);
  }

  const actions = document.createElement("div");
  actions.className = "actions";
  const statusEl = document.createElement("div");
  statusEl.className = "status";
  statusEl.setAttribute("role", "status");
  statusEl.textContent = actionErrors[item.id]
    ? `更新未完成\n${actionErrors[item.id]}` : describeComponentStatus(item);

  const btn = document.createElement("button");
  btn.type = "button";
  btn.textContent = active ? ({ checking: "检查中…", downloading: "下载中…", verifying: "校验中…",
    unpacking: "解压中…", installing: "安装中…", restarting: "重启中…" } as Record<string, string>)[item.state] : buttonLabel;
  btn.disabled = !item.canApply || active || !!pending || !!current &&
    [current.mcp, current.desktop].some(component => activeStates.has(component.state));
  btn.addEventListener("click", onApply);

  actions.append(statusEl, btn);
  section.appendChild(actions);
  return section;
}

function render(snapshot: UpdatesSnapshot): void {
  if (!snapshot) return;
  current = snapshot;
  if (pending && (pending.id === "check"
      ? [snapshot.mcp, snapshot.desktop].some(item => activeStates.has(item.state))
      : activeStates.has(snapshot[pending.id].state))) pending.observed = true;
  const busy = !!pending || snapshot.checking || [snapshot.mcp, snapshot.desktop].some(item => activeStates.has(item.state));
  checkBtn.disabled = busy;
  checkBtn.textContent = pending?.id === "check" || snapshot.checking ? "检查中…" : "再次检查";
  checkStatus.textContent = checkError ? `检查未完成：${checkError}` : busy ? "更新正在进行，关闭此窗口不会取消后台下载。" : "";
  componentsContainer.replaceChildren(
    renderCard(snapshot.mcp, "更新 MCP", "构建日期", () => {
      void runAction("mcp", () => api.mcp());
    }),
    renderCard(snapshot.desktop, "重启并更新", "发布日期", () => {
      void runAction("desktop", () => api.desktop());
    })
  );
}

async function runAction(id: "check" | "mcp" | "desktop", action: () => Promise<UpdatesSnapshot>): Promise<void> {
  if (pending || (current && [current.mcp, current.desktop].some(item => activeStates.has(item.state)))) return;
  pending = { id, observed: false };
  checkError = "";
  if (id === "check") { delete actionErrors.mcp; delete actionErrors.desktop; }
  else delete actionErrors[id];
  if (current) render(current);
  else { checkBtn.disabled = true; checkBtn.textContent = "检查中…"; checkStatus.textContent = "正在检查更新…"; }
  try {
    const snapshot = await action();
    pending = null;
    render(snapshot);
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    pending = null;
    if (id === "check") checkError = message;
    else actionErrors[id] = message;
    if (current) {
      const failed = (item: UpdateComponentStatus): UpdateComponentStatus =>
        (id === "check" || id === item.id) && activeStates.has(item.state)
          ? { ...item, state: "error", progress: null } : item;
      render({ ...current, checking: false, mcp: failed(current.mcp), desktop: failed(current.desktop) });
    } else {
      checkBtn.disabled = false;
      checkBtn.textContent = "再次检查";
      checkStatus.textContent = `无法读取更新状态：${message}`;
    }
  }
}

checkBtn.addEventListener("click", () => { void runAction("check", () => api.check()); });

api.subscribe(render);
void api.status().then(render).catch((error: unknown) => {
  checkBtn.disabled = false;
  checkStatus.textContent = `无法读取更新状态：${error instanceof Error ? error.message : String(error)}，请点击再次检查。`;
});
