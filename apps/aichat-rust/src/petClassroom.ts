import type { DesktopPetBridge } from "./types";

export interface TeacherKeys {
  active: boolean;
  capturing?: boolean;
  robot: boolean;
  canDrive: boolean;
  robotStatus?: number | null;
  gaitConfirmed?: boolean;
  gesturePending?: boolean;
  warning: boolean;
  direction?: "up" | "down" | "left" | "right";
  menuIndex: number | null;
  quickMenu?: boolean;
  teachActions?: string[];
}

interface Lesson {
  teacherKeys?: TeacherKeys;
  classroomTeaching?: boolean;
  context?: string;
  target?: string;
  ready?: boolean;
  busy?: boolean;
  richDraft?: boolean;
  dictating?: boolean;
  draft?: string;
  exitPrompt?: unknown;
  permission?: unknown;
}

function gaitLabel(keys: TeacherKeys) {
  if (keys.warning) return "核对停步";
  if (keys.gesturePending && [1, 2, 3].includes(keys.robotStatus ?? -1)) return "恢复中";
  switch (keys.robotStatus) {
    case 0: return "未起身";
    case 1: return "已起身";
    case 2: return keys.gaitConfirmed ? "行走" : "行走未就绪";
    case 3: return keys.gaitConfirmed ? "全身行走" : "全身行走未就绪";
    case 26: return "保护中";
    case 30: return "失能";
    default: return "状态未知";
  }
}

const lessonActions = ["讲解这页内容", "大家安静"];
const explainPage = "请讲解这一页。每次讲解前必须先截屏，取得本轮主屏幕的新截图后才能开讲。请先核对画面中的课件标题和要点。没有本轮截图或看不清课件时，请告诉老师并停止，不要根据上次讲解猜测。只讲本页可见的内容，可参考本次对话中与本页相符的教学设计和学生年级。直接面向同学们点明重点，结合画面举一个简短易懂的例子，最后用一个短句总结。不要朗读操作步骤、桌面通知或无关的个人信息。";
const quietLines = [
  "同学们，请先停下讨论，眼睛看向老师，我们继续上课。",
  "谢谢大家的分享。现在请安静下来，听听接下来的重点。",
  "同学们，请把声音收一收，抬头看屏幕。",
  "请大家先把手里的事情放一放，安静地听老师讲。",
  "小耳朵准备好了吗？请大家安静下来，我们一起听。",
];
const prompts = {
  "teacher-explain": "讲解这页",
  "teacher-question": "看当前屏幕，向学生提一个问题，说完等我继续。",
  "teacher-roleplay": "看当前屏幕，扮演本页的小布米角色，向学生提一个问题，说完等我继续。",
  "teacher-end": "下课",
};
const element = (id: string) => document.getElementById(id)!;
const button = (id: string) => element(id) as HTMLButtonElement;

export function installPetClassroom(api: DesktopPetBridge, host: {
  state(): Lesson;
  editing(): boolean;
  canSubmit(shortcut?: boolean): boolean;
  playback(): "playing" | "paused" | undefined;
  togglePlayback(): boolean;
  submit(prompt: string, shortcut?: { lessonTicket: number; lessonAction: "explain-page" | "quiet" }): Promise<boolean>;
  onError(message: string): void;
  positionLayers(): void;
}) {
  const draft = element("draft") as HTMLTextAreaElement;
  const tools = element("teacher-tools");
  const badge = element("teacher-drive");
  const menu = element("teacher-menu");
  let composing = false;
  let pending = false;
  let lastEdit = "";
  let lastMenu = "";
  let lastQuiet = -1;
  let lastTicket = 0;
  const feedback = element("teacher-feedback");
  let timer = 0;
  function clearFeedback() {
    window.clearTimeout(timer);
    feedback.hidden = true;
    feedback.textContent = "";
  }
  function showFeedback(message: string) {
    clearFeedback();
    if (protectedView() || document.hidden) return;
    feedback.textContent = message.slice(0, 100);
    feedback.hidden = false;
    host.positionLayers();
    timer = window.setTimeout(() => { clearFeedback(); host.positionLayers(); }, 3600);
  }
  window.addEventListener("aichat:pet-hidden", clearFeedback);
  window.addEventListener("aichat:menu-feedback", event => {
    const d = (event as CustomEvent).detail;
    if (!d || !Number.isSafeInteger(d.ticket) || d.ticket < lastTicket ||
        typeof d.text !== "string" || !host.state().teacherKeys?.robot) return;
    lastTicket = d.ticket;
    showFeedback(d.text);
  });
  function quietPrompt() {
    const count = quietLines.length;
    lastQuiet = lastQuiet < 0 ? Math.floor(Math.random() * count) :
      (lastQuiet + 1 + Math.floor(Math.random() * (count - 1))) % count;
    return "请直接对全班同学说下面这句话。只回复原句，不加引号、解释或其他内容，不使用工具。\\n" + quietLines[lastQuiet];
  }
  const protectedView = () => !!host.state().permission || !!host.state().exitPrompt;

  // An edit report never opens a session. In particular, a late draft echo
  // after TV must not reclaim arrow keys from the slide show.
  function interaction(active?: boolean) {
    const { context, teacherKeys } = host.state();
    if (!context || !teacherKeys || (active && protectedView())) return;
    const editing = active !== false && (composing || host.editing());
    const stamp = JSON.stringify([context, editing]);
    if (active === undefined && (lastEdit === stamp || !teacherKeys.active)) return;
    lastEdit = stamp;
    void api.action("teacher-interaction", { context, editing, ...(active !== undefined && { active }) })
      .catch(() => {
        if (host.state().context !== context) return;
        lastEdit = "";
        host.onError("无法确认遥控状态，请检查桌宠与机器人连接。");
      });
  }
  draft.addEventListener("compositionstart", () => { composing = true; render(); });
  draft.addEventListener("compositionend", () => { composing = false; render(); });
  draft.addEventListener("input", render);

  function shortcutBlock() {
    const s = host.state();
    if (!s.ready || !s.context) return "请先在 AIChat 中连接服务";
    if (s.draft || draft.value || s.richDraft || composing) return "请先处理输入框里的草稿";
    if (s.dictating || s.busy || pending || !host.canSubmit(true)) return "请等当前对话结束";
    return "";
  }

  window.addEventListener("aichat:lesson-shortcut", async event => {
    const d = (event as CustomEvent).detail;
    const s = host.state();
    if (!s.teacherKeys?.quickMenu || !d || d.context !== s.context ||
        !Number.isSafeInteger(d.ticket) || d.ticket <= lastTicket || (d.index !== 0 && d.index !== 1)) return;
    lastTicket = d.ticket;
    if (protectedView()) return;
    const issue = shortcutBlock();
    if (issue) { showFeedback(issue); return; }
    pending = true;
    try {
      showFeedback(d.index === 0 ? "正在请求讲解这页内容…" : "正在发送课堂提醒…");
      const sent = await host.submit(d.index === 0 ? explainPage : quietPrompt(), {
        lessonTicket: d.ticket, lessonAction: d.index === 0 ? "explain-page" : "quiet",
      });
      if (lastTicket === d.ticket && d.context === host.state().context) {
        if (sent) clearFeedback();
        else showFeedback("发送未确认，请检查 AIChat 会话和草稿。");
      }
    } catch (error) {
      if (d.context === host.state().context) {
        host.onError(String(error));
        showFeedback("无法发送课堂请求，请检查 AIChat 连接。");
      }
    } finally {
      pending = false;
      render();
    }
  });

  function canSubmit() {
    const s = host.state();
    return !pending && !composing && !!s.classroomTeaching && !!s.ready && s.target !== "persona" &&
      !!s.context && !s.draft && !draft.value && !s.richDraft && !s.dictating && !s.busy &&
      !protectedView() && host.canSubmit();
  }
  for (const [id, prompt] of Object.entries(prompts)) {
    button(id).onclick = async () => {
      if (!canSubmit()) return;
      const context = host.state().context;
      pending = true;
      render();
      try {
        if (await host.submit(prompt) && id === "teacher-end" && context === host.state().context) {
          if (host.state().teacherKeys?.active) interaction(false);
          await api.action("open");
        }
      } catch (error) {
        if (context === host.state().context) host.onError(String(error));
      } finally {
        pending = false;
        render();
      }
    };
  }
  button("teacher-playback").onclick = () => { if (!protectedView()) host.togglePlayback(); };
  button("teacher-stop").onclick = () => {
    if (host.state().teacherKeys?.robot) {
      void api.action("teacher-stop", {}).catch(() => host.onError("停止请求未送达，请现场核对小布米。"));
    }
  };
  button("teacher-robot").onclick = () => {
    if (!protectedView() && host.state().teacherKeys) {
      void api.action("open-bumi", { context: host.state().context }).catch(error => host.onError(String(error)));
    }
  };

  function render() {
    const s = host.state();
    const keys = s.teacherKeys;
    tools.hidden = !s.classroomTeaching || s.target === "persona" || protectedView();
    if (!tools.hidden) {
      const disabled = !canSubmit();
      for (const id of Object.keys(prompts)) {
        const control = button(id);
        control.disabled = disabled;
        control.title = draft.value || s.richDraft ? "请先处理当前草稿" : "";
      }
      const connected = keys?.robot === true;
      button("teacher-roleplay").hidden = !connected;
      button("teacher-playback").hidden = !connected;
      const playback = host.playback();
      button("teacher-playback").disabled = !playback;
      button("teacher-playback").textContent = playback === "paused" ? "继续讲解" : "暂停讲解";
      element("teacher-device").hidden = !connected;
      button("teacher-robot").title = "打开小布米控制台";
      button("teacher-stop").hidden = !connected;
      button("teacher-stop").title = "停止小布米移动，请确认机器人已停稳";
    }
    if (!keys?.active) lastEdit = "";
    else interaction();
    const visible = keys?.robot && !protectedView();
    const selection = keys?.menuIndex ?? -1;
    const liveStatus = keys?.robotStatus !== undefined;
    const quick = !!keys?.quickMenu;
    const selecting = (quick ? !protectedView() : !!(visible && (liveStatus || keys?.active))) &&
      Number.isSafeInteger(selection) && selection >= 0;
    const editing = composing || host.editing();
    if (selecting || protectedView()) clearFeedback();
    badge.hidden = !visible || (!liveStatus && !keys?.warning && (editing || !keys?.active || !(keys.canDrive || selecting)));
    if (!badge.hidden && keys) {
      const label = element("teacher-gait");
      label.hidden = !liveStatus;
      label.textContent = liveStatus ? gaitLabel(keys) : "";
      badge.dataset.gait = String(liveStatus);
      badge.dataset.ready = String(!!keys.gaitConfirmed);
      const anchor = element(liveStatus || element("panel").hidden || selecting ? "pet" : "teacher-drive-slot");
      if (badge.parentElement !== anchor) anchor.appendChild(badge);
      badge.dataset.warning = String(keys.warning);
      badge.dataset.direction = keys.direction || "";
      badge.title = keys.warning ? "停止状态未确认，请现场核对小布米" : selecting ? "正在选择小布米动作"
        : liveStatus ? "小布米 · " + label.textContent + (keys.canDrive ? " · 方向键移动" : "") + " · 菜单选动作 · OK 停步并暂停或继续朗读"
        : "方向键控制小布米 · 菜单选动作 · OK 停步并暂停或继续朗读";
      badge.setAttribute("aria-label", badge.title);
    }
    menu.hidden = !selecting;
    if (!selecting) return;
    const robotActions = keys?.robot ? ["挥手", "握手", "欢呼", ...(keys.teachActions || []), "跳舞"] : [];
    const actions = quick ? [...lessonActions, ...robotActions] : robotActions;
    element("teacher-menu-title").textContent = quick ? (keys?.robot ? "课堂与小布米" : "课堂快捷菜单") : "小布米动作";
    const hint = element("teacher-menu-hint");
    const issue = quick && selection < lessonActions.length ? shortcutBlock() : "";
    hint.textContent = issue || (quick ? "↑↓ 选择　OK 确认　菜单返回" : "动作请到动作库执行　OK 停步");
    if (selection >= actions.length) { menu.hidden = true; return; }
    const signature = JSON.stringify([selection, actions]);
    if (lastMenu === signature) return;
    lastMenu = signature;
    element("teacher-choice-position").textContent = (selection + 1) + " / " + actions.length;
    const start = Math.max(0, Math.min(actions.length - 4, selection - 1));
    element("teacher-choices").replaceChildren(...actions.slice(start, start + 4).map((label, index) => {
      const row = document.createElement("div");
      row.textContent = label;
      row.className = index + start === selection ? "selected" : "";
      return row;
    }));
  }
  return { interaction, render };
}
