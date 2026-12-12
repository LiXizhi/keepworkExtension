import type { DesktopPetBridge } from "./types";

export interface TeacherKeys {
  active: boolean;
  capturing?: boolean;
  robot: boolean;
  canDrive: boolean;
  warning: boolean;
  direction?: "up" | "down" | "left" | "right";
  menuIndex: number | null;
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
  canSubmit(): boolean;
  playback(): "playing" | "paused" | undefined;
  togglePlayback(): boolean;
  submit(prompt: string): Promise<boolean>;
  onError(message: string): void;
}) {
  const draft = element("draft") as HTMLTextAreaElement;
  const tools = element("teacher-tools");
  const badge = element("teacher-drive");
  const menu = element("teacher-menu");
  let composing = false;
  let pending = false;
  let lastEdit = "";
  let lastMenu = "";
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
      const playback = host.playback();
      button("teacher-playback").disabled = !playback;
      button("teacher-playback").textContent = playback === "paused" ? "继续讲解" : "暂停讲解";
      element("teacher-device").hidden = !keys;
      button("teacher-robot").title = "打开小布米控制台";
      button("teacher-stop").hidden = !keys?.robot;
      button("teacher-stop").title = "停止小布米移动，请确认机器人已停稳";
    }
    if (!keys?.active) lastEdit = "";
    else interaction();
    const visible = keys?.robot && !protectedView();
    const selection = keys?.menuIndex ?? -1;
    const selecting = !!(visible && keys?.active) && Number.isSafeInteger(selection) && selection >= 0;
    const editing = composing || host.editing();
    element("teacher-tv").hidden = !keys?.capturing || !keys.active || editing || selecting || protectedView();
    badge.hidden = !visible || (!keys?.warning && (editing || !keys?.active || !(keys.canDrive || selecting)));
    if (!badge.hidden && keys) {
      const anchor = element(element("panel").hidden || selecting ? "pet" : "teacher-drive-slot");
      if (badge.parentElement !== anchor) anchor.appendChild(badge);
      badge.dataset.warning = String(keys.warning);
      badge.dataset.direction = keys.direction || "";
      badge.title = keys.warning ? "停止状态未确认，请现场核对小布米" : selecting ? "正在选择小布米动作"
        : "方向键控制小布米 · 菜单选动作 · OK 停步 · TV 收起互动";
      badge.setAttribute("aria-label", badge.title);
    }
    menu.hidden = !selecting;
    if (!selecting) return;
    const actions = ["跳舞", "挥手", "握手", "欢呼", ...(keys?.teachActions || [])];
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
