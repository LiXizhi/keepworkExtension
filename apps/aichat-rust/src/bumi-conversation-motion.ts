import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Request, Snapshot } from "./bumi-control-types";

function label(level: number) {
  return level === 0 ? "关闭" : level === 100 ? "100% · 转身、小步和挥手" :
    level >= 70 ? level + "% · 轻转身和前后小步" : level + "% · 轻转身回正";
}

export function bindConversationMotion(report: (kind: string, note?: string) => void,
  syncGait: (next: Snapshot) => void, menuWave: (ticket: number) => void) {
  const slider = document.getElementById("conversation-motion") as HTMLInputElement;
  const output = document.getElementById("conversation-motion-value")!;
  const status = document.getElementById("conversation-motion-status")!;
  let link: string | null | undefined;
  let saved: number | undefined;
  let writing = false, subscribed = false, ready = false, busy = false;
  let kind = "", error = "", lastMotion = "";
  const receipts = new Map([
    ["turn", "已发送轻转身指令"],
    ["step", "已发送向前小步指令"],
    ["wave", "已请求挥手"],
    ["busy", "蓝牙正忙，未发出本次指令"],
    ["recovering", "动作结束后仍在等待步态确认"],
    ["no-gait", "行走步态未确认，本次未移动"],
    ["blocked", "对话状态或控制权已变化，本次动作已中止"],
    ["write-failed", "动作发送未确认，请检查蓝牙连接和机器人状态"],
  ]);
  slider.disabled = true;
  let teacherRevision = 0, generation = 0, lastWave = 0;
  async function readGait(id: string, expected: number) {
    try {
      // Read the native snapshot. Do not send a second command to the robot.
      const next = await invoke<Snapshot>("bumi_control", { request: { operation: "status" } });
      if (generation === expected && id === link && next.connectionId === id && next.connected) syncGait(next);
    } catch {
      if (generation === expected && id === link) {
        error = "未能读取步态，请查询机器人状态。";
        paint();
      }
    }
  }
  void listen<{ connectionId: string; revision: number; kind: string; note: string; ticket?: number }>(
    "bumi:teacher-control", ({ payload }) => {
      if (!link || link !== payload.connectionId || payload.revision < teacherRevision) return;
      if (payload.kind === "menu-wave") {
        const ticket = payload.ticket;
        if (ticket === undefined || !Number.isSafeInteger(ticket) || ticket <= lastWave) return;
        lastWave = ticket;
        teacherRevision = payload.revision;
        generation++;
        menuWave(ticket);
        return;
      }
      teacherRevision = payload.revision;
      generation++;
      if (payload.kind !== "gait") report(payload.kind, payload.note);
      if (payload.kind === "gait" || (payload.kind === "written" && !ready)) {
        void readGait(payload.connectionId, generation);
      }
    }, { target: "bumi-control" }).catch(cause => report("error", String(cause)));
  function paint() {
    const value = Number(slider.value);
    if (!value) lastMotion = "";
    output.textContent = slider.disabled ? "不可用" : label(value);
    slider.setAttribute("aria-valuetext", output.textContent);
    status.textContent = error || (slider.disabled ? "当前桌面端未提供对话动作设置" :
      writing ? "正在保存…" : !value ? "已关闭自主动作，仍可手动控制" :
      !link ? "连接真机并确认行走步态后生效" :
      kind === "failed" ? "停步未确认，请立即现场核对" :
      kind === "write-failed" || kind === "no-gait" ? receipts.get(kind)! :
      kind === "recovering" || (kind === "wave" && !ready) ? "等待动作结束并重新确认步态" :
      !ready ? "请等机器人站稳并确认行走模式" :
      busy ? "课堂任务或示教期间暂停" :
      kind === "manual" ? "已手动接管，本轮不再自主动作" :
      kind === "active" ? "正在对话，按方向键可接管" :
      kind === "idle" && lastMotion ? `上次对话 · ${lastMotion}` :
      receipts.get(kind) || "已开启，等待下一轮对话");
  }
  // Coalesce rapid input without allowing a delayed save to overwrite zero.
  async function save() {
    if (writing || saved === undefined) return;
    writing = true;
    error = "";
    try {
      while (Number(slider.value) !== saved) {
        const level = Number(slider.value);
        paint();
        const result = await invoke<{ conversationMotion: number }>("bumi_control", {
          request: { operation: "conversationMotion", level } satisfies Request,
        });
        if (result.conversationMotion !== level) throw new Error("未确认设置");
        saved = level;
      }
    } catch {
      slider.value = String(saved);
      error = "设置未保存，请重新检查档位或断开连接";
    } finally {
      writing = false;
      paint();
    }
  }
  slider.addEventListener("input", () => { paint(); void save(); });
  return {
    initialize(value?: number) {
      if (writing) return;
      saved = value != null && Number.isInteger(value) && value >= 0 && value <= 100 ? value : undefined;
      slider.disabled = saved === undefined;
      if (saved !== undefined) {
        slider.value = String(saved);
        if (!subscribed) {
          subscribed = true;
          void listen<{ connectionId: string; kind: string }>("bumi:conversation-motion", ({ payload }) => {
            if (!link || payload.connectionId !== link || slider.disabled) return;
            kind = payload.kind;
            if (kind === "active" || kind === "manual") lastMotion = "";
            else if (kind !== "idle") lastMotion = receipts.get(kind) || "";
            if (kind === "wave") generation++;
            report(kind);
          }, { target: "bumi-control" }).catch(() => {
            subscribed = false;
            error = "未收到对话动作状态，请重新打开控制台";
            paint();
          });
        }
      }
      paint();
    },
    sync(connection: typeof link, gait: boolean, occupied: boolean) {
      if (link !== connection) { kind = lastMotion = ""; teacherRevision = 0; generation++; }
      link = connection;
      ready = gait;
      busy = occupied;
      paint();
    },
  };
}
