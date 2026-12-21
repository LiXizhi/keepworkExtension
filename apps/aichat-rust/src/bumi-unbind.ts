import { invoke } from "@tauri-apps/api/core";

type Robot = { robotId: string; model: string; shareCount: number | null };
type Request =
  | { operation: "sendCode"; account: string }
  | { operation: "login"; account: string; code: string }
  | { operation: "confirm"; ticket: string; robotId: string }
  | { operation: "clear" };
type Reply = { robots: Robot[]; ticket: string | null };

export function bindUnbind() {
  const el = (name: string) => document.getElementById("unbind-" + name)!;
  const button = (name: string) => el(name) as HTMLButtonElement;
  const panel = el("panel") as HTMLDetailsElement;
  const account = el("account") as HTMLInputElement;
  const code = el("code") as HTMLInputElement;
  const picker = el("robot") as HTMLSelectElement;
  const dialog = el("confirm") as HTMLDialogElement;
  const status = el("status");
  const send = (request: Request) => invoke<Reply>("bumi_unbind", { request });
  let session: Reply | undefined;
  let confirmation: Extract<Request, { operation: "confirm" }> | undefined;
  let pending: Request["operation"] | undefined;
  let blocked = true;
  let generation = 0;
  let expires: number | undefined;
  let cooldown = 0;

  function note(message = "", error = false) {
    status.textContent = message;
    status.dataset.error = String(error);
  }

  function sync() {
    const busy = !!pending;
    account.disabled = code.disabled = picker.disabled = busy;
    button("send").disabled = busy || !account.value.trim() || cooldown > 0;
    const label = cooldown ? `重新获取（${cooldown}s）` : "获取验证码";
    if (button("send").textContent !== label) button("send").textContent = label;
    button("check").disabled = busy || !account.value.trim() || !/^\d{4,8}$/.test(code.value);
    el("login").hidden = !!session;
    el("list").hidden = !session;
    el("blocked").hidden = !blocked;
    button("reset").disabled = busy;
    button("open").disabled = busy || blocked || !session?.ticket || !picker.value;
    if (dialog.open && (button("open").disabled || picker.value !== confirmation?.robotId)) {
      confirmation = undefined;
      dialog.close();
    }
  }

  function reset(message = "", error = false) {
    window.clearTimeout(expires);
    generation++;
    session = confirmation = pending = undefined;
    account.value = code.value = "";
    picker.replaceChildren();
    note(message, error);
    sync();
  }

  function clear() {
    if (pending === "confirm") return;
    if (pending || session) void send({ operation: "clear" }).catch(() => {});
    reset();
  }

  async function run(request: Exclude<Request, { operation: "clear" }>) {
    if (pending || panel.hidden || !panel.open) return;
    const current = generation;
    pending = request.operation;
    code.value = "";
    sync();
    note(request.operation === "sendCode" ? "正在获取验证码…" :
      request.operation === "login" ? "正在核对账号和机器人…" : "正在解绑，请勿重复操作…");
    try {
      const reply = await send(request);
      if (generation !== current) return;
      if (request.operation === "sendCode") {
        cooldown = 60;
        const timer = window.setInterval(() => {
          if (--cooldown === 0) window.clearInterval(timer);
          sync();
        }, 1000);
        note("验证码已发送，请查看短信或邮箱。");
      } else if (request.operation === "login") {
        if (!reply.ticket || !reply.robots.length) {
          reset("此账号下没有可解绑的小布米。共享设备请联系所有者。");
          return;
        }
        session = reply;
        account.value = "";
        picker.replaceChildren(new Option("请选择要解绑的机器人…", ""),
          ...reply.robots.map(robot => new Option([robot.model, robot.robotId].filter(Boolean).join(" · "), robot.robotId)));
        note("请核对机器人 ID。验证有效期为 5 分钟。");
        expires = window.setTimeout(() => {
          if (pending !== "confirm") reset("验证已过期，请重新登录。");
        }, 300000);
      } else {
        reset(`已成功解绑 ${request.robotId}。`);
      }
    } catch (error) {
      if (generation !== current) return;
      if (request.operation === "confirm") reset(String(error), true);
      else note(String(error), true);
    } finally {
      if (current === generation) {
        pending = undefined;
        sync();
        if (request.operation === "sendCode") code.focus();
      }
    }
  }

  account.addEventListener("input", () => { code.value = ""; note(); sync(); });
  code.addEventListener("input", sync);
  picker.addEventListener("change", sync);
  button("reset").addEventListener("click", clear);
  button("send").addEventListener("click", () => void run({ operation: "sendCode", account: account.value.trim() }));
  button("check").addEventListener("click", () => void run({ operation: "login", account: account.value.trim(), code: code.value }));
  button("open").addEventListener("click", () => {
    const robot = session?.robots.find(r => r.robotId === picker.value);
    if (!robot || !session?.ticket || button("open").disabled) return;
    confirmation = { operation: "confirm", ticket: session.ticket, robotId: robot.robotId };
    el("target").textContent = [robot.model, robot.robotId].filter(Boolean).join(" · ");
    el("shares").textContent = robot.shareCount
      ? `这台机器人已分享给 ${robot.shareCount} 人。解绑将同时收回他们的使用权限。`
      : "解绑将同时收回所有共享用户的使用权限。";
    dialog.showModal();
  });
  button("cancel").addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => {
    if (dialog.open) return;
    confirmation = undefined;
    el("target").textContent = el("shares").textContent = "";
  });
  button("submit").addEventListener("click", () => {
    if (!dialog.open || !confirmation || button("open").disabled || picker.value !== confirmation.robotId) return;
    const request = confirmation;
    confirmation = undefined;
    dialog.close();
    void run(request);
  });
  panel.addEventListener("toggle", () => { if (!panel.open) clear(); });
  window.addEventListener("bumi:console-hidden", clear);
  return {
    render(supported: boolean, busy: boolean) {
      if (!supported && !panel.hidden) clear();
      panel.hidden = !supported;
      blocked = busy;
      sync();
    },
  };
}
