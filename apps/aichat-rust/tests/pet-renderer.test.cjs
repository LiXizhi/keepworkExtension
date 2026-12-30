const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");

const source = fs.readFileSync(process.env.AICHAT_PET_RENDERER_BASELINE || path.join(__dirname, "../src/pet.ts"), "utf8");
const javascript = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
}).outputText;
const settle = async () => {
  for (let i = 0; i < 4; i++) await new Promise(setImmediate);
};
const snapshot = (extra = {}) => ({
  version: 1,
  context: "persona:alice",
  target: "persona",
  expanded: true,
  ready: false,
  draft: "",
  attention: "请在 AIChat 中连接本机服务和第二大脑。",
  ...extra,
});

async function renderer(initial = snapshot(), { speech, readiness = () => "", windowsNative = false, macNative = false, startupState } = {}) {
  const elements = new Map();
  const documentListeners = new Map();
  const windowListeners = new Map();
  const frames = new Map();
  const resizeObservers = [];
  const surfaceIds = ["pet", "panel", "bubble", "exit-bubble", "permission-bubble"];
  const defaultRects = {
    pet: { left: 800, top: 650, width: 112, height: 128 },
    panel: { left: 560, top: 430, width: 348, height: 190 },
    bubble: { left: 550, top: 200, width: 348, height: 100 },
    "exit-bubble": { left: 550, top: 300, width: 348, height: 220 },
    "permission-bubble": { left: 500, top: 250, width: 348, height: 210 },
  };
  let frameId = 0;
  let elapsed = 0;
  let current = initial;
  let publish;
  let handler;
  const calls = [];
  const regionCalls = [];
  const pointerHolds = [];
  const captures = [];
  const releasedCaptures = [];
  const bodyClasses = new Set();
  function addListener(listeners, type, callback) {
    if (!listeners.has(type)) listeners.set(type, new Set());
    listeners.get(type).add(callback);
  }
  function dispatch(listeners, type, event = {}) {
    for (const callback of listeners.get(type) || []) callback({ type, preventDefault() {}, stopPropagation() {}, ...event });
  }
  function visible(element) {
    for (let ancestor = element; ancestor; ancestor = ancestor.parentElement) {
      if (ancestor.hidden) return false;
    }
    return true;
  }
  class ResizeObserver {
    constructor(callback) { this.callback = callback; this.observed = new Set(); resizeObservers.push(this); }
    observe(element) { this.observed.add(element); }
    unobserve(element) { this.observed.delete(element); }
    disconnect() { this.observed.clear(); }
  }
  const document = {
    hasFocus() { return !this.hidden; },
    hidden: false,
    visibilityState: "visible",
    querySelectorAll: () => [],
    createTreeWalker: () => ({ nextNode: () => null }),
    addEventListener(type, callback) { addListener(documentListeners, type, callback); },
    body: { style: { setProperty() {} }, classList: {
      add(...names) { for (const name of names) bodyClasses.add(name); },
      remove(...names) { for (const name of names) bodyClasses.delete(name); },
    } },
    getElementById(id) {
      if (!elements.has(id)) {
        const listeners = new Map();
        const classes = new Set();
        elements.set(id, {
          get innerHTML() { return this.html || ""; },
          set innerHTML(html) {
            this.html = html;
            this.textContent = html.replace(/<[^>]+>/g, "").trimEnd();
          },
          id, style: {}, dataset: {}, children: [], value: "", textContent: "", disabled: false,
          hidden: ["remote-voice-indicator", "remote-voice-preview"].includes(id) || (surfaceIds.includes(id) && id !== "pet"),
          rect: { left: 0, top: 0, width: 0, height: 0, ...defaultRects[id] },
          scrollTop: 0, scrollHeight: 100, clientHeight: 100,
          classList: {
            contains(name) { return classes.has(name); },
            add(...names) { names.forEach(name => classes.add(name)); },
            remove(...names) { names.forEach(name => classes.delete(name)); },
            toggle(name, force = !classes.has(name)) {
              if (force) classes.add(name); else classes.delete(name);
              return force;
            },
          },
          setAttribute(key, value) { this[key] = value; },
          addEventListener(type, callback) { addListener(listeners, type, callback); },
          replaceChildren(...children) { this.children = children; },
          appendChild(child) { child.parentElement = this; },
          setPointerCapture(id) { captures.push(id); },
          releasePointerCapture(id) { releasedCaptures.push(id); },
          focus() { document.activeElement = this; },
          click() { if (!this.disabled) return this.onclick?.({ preventDefault() {}, stopPropagation() {} }); },
          fire(type, event = {}) { return dispatch(listeners, type, { target: this, ...event }); },
          dispatchEvent(event) { return this.fire(event.type, event); },
          getBoundingClientRect() {
            return { ...this.rect, x: this.rect.left, y: this.rect.top,
              right: this.rect.left + this.rect.width, bottom: this.rect.top + this.rect.height };
          },
          getClientRects() { return visible(this) ? [this.getBoundingClientRect()] : []; },
          closest(selector) {
            if (selector.split(",").some(part => part.trim() === `#${this.id}`)) return this;
            return this.parentElement?.closest(selector) || null;
          },
        });
        if (surfaceIds.includes(id) && id !== "pet") {
          elements.get(id).parentElement = document.getElementById("stack");
        }
        if (["draft", "send", "target", "dictation", "call"].includes(id)) {
          elements.get(id).parentElement = document.getElementById("panel");
        }
      }
      return elements.get(id);
    },
    createElement() { return { textContent: "", disabled: false }; },
  };
  const api = {
    subscribe(callback) { publish = callback; },
    async action(name, args = {}) {
      if (name === "state") return startupState ?? current;
      if (name === "remote-voice-readiness") return { readiness: readiness() };
      if (name === "hit-regions") { regionCalls.push(JSON.parse(JSON.stringify(args))); return { ok: true }; }
      if (name === "pointer-hold") { pointerHolds.push(JSON.parse(JSON.stringify(args))); return { ok: true }; }
      calls.push({ name, args: JSON.parse(JSON.stringify(args)) });
      if (handler) return handler(name, args);
      if (name === "expand") {
        current = { ...current, expanded: args.expanded };
        publish(current);
      }
      if (name === "input") current = { ...current, draft: args.text };
      if (name === "send") current = { ...current, draft: "" };
      return current;
    },
  };
  const window = {
    desktopPet: api, innerWidth: 1000, innerHeight: 800,
    addEventListener(type, callback) { addListener(windowListeners, type, callback); },
    matchMedia: () => ({ matches: true }),
    getSelection: () => null, clearTimeout, ...speech?.browser,
    setTimeout(callback, delay) {
      const timer = setTimeout(callback, delay);
      timer.unref?.();
      return timer;
    },
  };
  const modules = new Map();
  const nativeCalls = [];
  const sandbox = {
    exports: {},
    require(name) {
      if (name === "@tauri-apps/api/core") return {
        isTauri: () => windowsNative || macNative,
        async invoke(command, args) { nativeCalls.push({ command, args: JSON.parse(JSON.stringify(args)) }); },
      };
      if (name === "./petAudio") return { installPetAudioCapture() {} };
      if ((windowsNative || macNative) && name === "./petBumiCamera") return { installPetBumiCamera() {} };
      if (name === "markdown-it") return require(name);
      if (!name.startsWith("./")) return {};
      if (!modules.has(name)) {
        const moduleSource = fs.readFileSync(path.join(__dirname, "../src", name + ".ts"), "utf8");
        const code = ts.transpileModule(moduleSource, {
          compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
        }).outputText;
        const exports = {};
        vm.runInNewContext(code, { ...sandbox, exports });
        modules.set(name, exports);
      }
      return modules.get(name);
    },
    window, setTimeout, clearTimeout, Date, Event, ...speech?.browser,
    document, NodeFilter: { SHOW_TEXT: 4 },
    navigator: { userAgent: windowsNative ? "Windows NT 10.0" : macNative ? "Macintosh" : "" },
    HTMLButtonElement: class { static [Symbol.hasInstance](target) { return target?.id === "send"; } },
    performance: { timeOrigin: performance.timeOrigin, now: () => performance.now() + elapsed },
    ResizeObserver,
    getComputedStyle: element => ({ display: visible(element) ? "block" : "none", visibility: "visible" }),
    requestAnimationFrame(callback) { const id = ++frameId; frames.set(id, callback); return id; },
    cancelAnimationFrame(id) { frames.delete(id); },
  };
  vm.runInNewContext(javascript, sandbox);
  await settle();
  async function flushFrame() {
    await settle();
    const pending = [...frames.values()];
    frames.clear();
    for (const callback of pending) callback(performance.now());
    await settle();
  }
  async function flushLayout() {
    for (let i = 0; frames.size && i < 10; i++) {
      await flushFrame();
    }
  }
  await flushLayout();
  return {
    element: id => document.getElementById(id),
    calls,
    regionCalls,
    nativeCalls,
    pointerHolds,
    captures,
    releasedCaptures,
    bodyHasClass: name => bodyClasses.has(name),
    flushFrame,
    frameCount: () => frames.size,
    advanceClock(ms) { elapsed += ms; },
    flushLayout,
    focusedId() { return document.activeElement?.id; },
    documentEvent(type, event) { dispatch(documentListeners, type, event); },
    setHidden(hidden) {
      document.hidden = hidden;
      document.visibilityState = hidden ? "hidden" : "visible";
      dispatch(documentListeners, "visibilitychange");
    },
    windowEvent(type, event) { dispatch(windowListeners, type, event); },
    resizeObserved() {
      for (const observer of resizeObservers) observer.callback([...observer.observed].map(target => ({ target })));
    },
    setRect(id, rect) { Object.assign(document.getElementById(id).rect, rect); },
    publish(extra) { current = { ...current, ...extra }; publish(current); },
    handle(callback) { handler = callback; },
    input(text) {
      const draft = document.getElementById("draft");
      assert.equal(draft.disabled, false, "plain-text composer must accept input");
      draft.value = text;
      draft.fire("input");
    },
  };
}

const classroomKeys = { active: true, robot: true, canDrive: true, warning: false, menuIndex: null };
const classroomState = (overrides = {}) => snapshot({
  target: "session", context: "classroom-one", ready: true, classroomTeaching: true, attention: "",
  teacherKeys: classroomKeys, ...overrides,
});

test("lesson menu works with a collapsed pet outside teaching mode and never needs a robot", async () => {
  const keys = { ...classroomKeys, quickMenu: true, robot: false, active: false, menuIndex: 0 };
  const pet = await renderer(classroomState({ classroomTeaching: false, expanded: false, teacherKeys: keys }), { windowsNative: true });
  const show = (index, ticket) => pet.windowEvent("aichat:lesson-shortcut", {
    detail: { context: "classroom-one", ticket, index },
  });
  assert.equal(pet.element("teacher-menu").hidden, false);
  assert.equal(pet.element("teacher-drive").hidden, true);
  assert.match(pet.element("teacher-menu-hint").textContent, /OK 确认/);
  assert.equal(pet.element("teacher-choices").children.map(c => c.textContent).join("|"), "讲解这页内容|大家安静");
  pet.publish({ teacherKeys: { ...keys, menuIndex: null } });
  show(0, 1);
  await settle();
  const sends = () => pet.calls.filter(c => c.name === "send");
  assert.equal(sends().length, 1);
  assert.equal(sends()[0].args.lessonTicket, 1);
  assert.equal(sends()[0].args.lessonAction, "explain-page");
  assert.match(sends()[0].args.expectedDraft, /讲解前必须先截屏.*本轮.*截图.*停止.*教学设计和学生年级/);
  show(0, 1);
  await settle();
  assert.equal(sends().length, 1);
  for (const ticket of [2, 3]) {
    show(1, ticket);
    await settle();
    assert.equal(sends().at(-1).args.lessonAction, "quiet");
    assert.match(sends().at(-1).args.expectedDraft, /只回复原句/);
  }
  assert.equal(sends().length, 3);
  assert.notEqual(sends()[1].args.expectedDraft, sends()[2].args.expectedDraft);
  assert.equal(pet.calls.some(c => c.name === "expand"), false);
});

test("connected Bumi prepends classroom shortcuts, keeps actions and protects drafts and prompts", async () => {
  const keys = { ...classroomKeys, quickMenu: true, robotStatus: 2, active: false, menuIndex: 0, teachActions: ["致敬"] };
  const pet = await renderer(classroomState({ expanded: false, teacherKeys: keys }), { windowsNative: true });
  const menu = pet.element("teacher-choices");
  assert.equal(menu.children.map(c => c.textContent).join("|"), "讲解这页内容|大家安静|挥手|握手");
  assert.match(pet.element("teacher-menu-hint").textContent, /OK 确认/);
  pet.publish({ teacherKeys: { ...keys, menuIndex: 6 } });
  assert.equal(menu.children.map(c => c.textContent).join("|"), "握手|欢呼|致敬|跳舞");
  assert.equal(menu.children.at(-1).className, "selected");
  assert.equal(pet.element("teacher-choice-position").textContent, "7 / 7");
  let ticket = 0;
  for (const extra of [{ draft: "备课中" }, { busy: true }, { permission: { id: "p" } },
    { richDraft: true }, { dictating: true }, { context: "other" }]) {
    pet.publish(classroomState({ teacherKeys: keys, ...extra }));
    pet.windowEvent("aichat:lesson-shortcut", { detail: { context: "classroom-one", ticket: ++ticket, index: 0 } });
    await settle();
  }
  assert.equal(pet.calls.some(c => c.name === "send" || c.name === "input"), false);
});

test("connected Bumi confirms a lesson once, protects drafts and shows action feedback", async () => {
  const keys = { ...classroomKeys, quickMenu: true, active: false, robotStatus: 2, menuIndex: 0 };
  const pet = await renderer(classroomState({ expanded: false, classroomTeaching: false, teacherKeys: keys }), { windowsNative: true });
  const feedback = pet.element("teacher-feedback");
  const confirm = ticket => pet.windowEvent("aichat:lesson-shortcut", {
    detail: { context: "classroom-one", ticket, index: 0 },
  });
  pet.publish({ teacherKeys: { ...keys, menuIndex: null } });
  confirm(21);
  await settle();
  confirm(21);
  await settle();
  const sends = () => pet.calls.filter(c => c.name === "send");
  assert.equal(sends().length, 1);
  assert.equal(sends()[0].args.lessonTicket, 21);
  assert.equal(sends()[0].args.lessonAction, "explain-page");
  assert.match(sends()[0].args.expectedDraft, /讲解前必须先截屏.*看不清课件.*停止/);
  const report = (ticket, text) => pet.windowEvent("aichat:menu-feedback", { detail: { ticket, text } });
  report(22, "正在确认小布米状态…");
  report(22, "已发送「挥手」指令。");
  report(21, "过期提示");
  assert.equal(feedback.hidden, false);
  assert.equal(feedback.textContent, "已发送「挥手」指令。");
  pet.publish({ teacherKeys: keys });
  assert.equal(feedback.hidden, true);
  pet.publish({ teacherKeys: { ...keys, menuIndex: null }, draft: "备课中" });
  confirm(23);
  await settle();
  assert.equal(sends().length, 1);
  assert.match(feedback.textContent, /草稿/);
  pet.windowEvent("aichat:pet-hidden", {});
  assert.equal(feedback.hidden, true);
});

test("visible Bumi shows live gait and the action menu without taking chat focus", async () => {
  const keys = { ...classroomKeys, active: false, canDrive: false, robotStatus: 0, gaitConfirmed: false };
  const pet = await renderer(classroomState({ expanded: false, classroomTeaching: false, teacherKeys: keys }), { windowsNative: true });
  const badge = pet.element("teacher-drive");
  const menu = pet.element("teacher-menu");
  assert.equal(badge.hidden, false);
  assert.equal(badge.parentElement.id, "pet");
  assert.equal(pet.element("teacher-gait").textContent, "未起身");
  assert.equal(badge.dataset.ready, "false");
  pet.publish({ teacherKeys: { ...keys, menuIndex: 0 } });
  assert.equal(menu.hidden, false);
  assert.equal(pet.element("teacher-choices").children[0].textContent, "挥手");
  pet.publish({ teacherKeys: { ...keys, menuIndex: 1 } });
  assert.equal(pet.element("teacher-choices").children[1].className, "selected");
  pet.publish({ teacherKeys: { ...keys, robotStatus: 2, gaitConfirmed: false } });
  assert.equal(pet.element("teacher-gait").textContent, "行走未就绪");
  assert.equal(badge.dataset.ready, "false");
  for (const robotStatus of [2, 1, 3]) {
    pet.publish({ teacherKeys: { ...keys, robotStatus, gesturePending: true } });
    assert.equal(pet.element("teacher-gait").textContent, "恢复中");
    assert.equal(badge.dataset.ready, "false");
  }
  pet.publish({ teacherKeys: { ...keys, robotStatus: 26, gesturePending: true } });
  assert.equal(pet.element("teacher-gait").textContent, "保护中");
  for (const [robotStatus, label] of [[2, "行走"], [3, "全身行走"]]) {
    pet.publish({ teacherKeys: { ...keys, robotStatus, gaitConfirmed: true, canDrive: true } });
    assert.equal(menu.hidden, true);
    assert.equal(badge.dataset.ready, "true");
    assert.equal(pet.element("teacher-gait").textContent, label);
  }
  pet.publish({ teacherKeys: { ...keys, robot: false } });
  assert.equal(badge.hidden, true);
});

test("handoff requires a responsive classroom in the same context and a usable return control", async () => {
  const pet = await renderer(classroomState(), { windowsNative: true });
  function ready(detail) {
    let accepted = false;
    pet.windowEvent("aichat:classroom-ready", { detail, preventDefault() { accepted = true; } });
    return accepted;
  }
  assert.equal(ready("previous"), false);
  assert.equal(ready("classroom-one"), true);
  pet.publish({ permission: {id:"p"} });
  assert.equal(ready("classroom-one"), false);
  pet.publish({ permission: null, teacherKeys: { ...classroomKeys, capturing: true, robot: false } });
  assert.doesNotMatch(fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8"), /teacher-tv|TV 收起/);
  pet.publish({ teacherKeys: { ...classroomKeys, capturing: false } });
  pet.element("open").onclick = undefined;
  assert.equal(ready("classroom-one"), false);
});

test("classroom control persists through caption changes, waiting and WPS occlusion until TV", async () => {
  const pet = await renderer(classroomState({ expanded: false }), { windowsNative: true });
  const badge = pet.element("teacher-drive");
  for (const phoneState of ["listening", "thinking", "speaking", "paused", ""]) {
    pet.publish({ phoneState });
    assert.equal(badge.hidden, false);
  }
  pet.publish({ reply: { text: "请同学们举手。" } });
  pet.publish({ reply: null });
  pet.advanceClock(60000);
  pet.setHidden(true);
  pet.publish({ teacherKeys: { ...classroomKeys, direction: "left" } });
  assert.equal(badge.dataset.direction, "left");
  assert.equal(badge.hidden, false);
  assert.equal(pet.calls.some(c => c.args.active !== undefined), false);
  pet.setHidden(false);
  pet.publish({ teacherKeys: { ...classroomKeys, active: false } });
  pet.publish({ reply: { text: "迟到的回复" } });
  assert.equal(badge.hidden, true);
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(pet.calls.some(c => c.args.active === true), false);
});

test("connected Bumi can show its menu without chat focus or a confirmed gait", async () => {
  const keys = { ...classroomKeys, active: false, robotStatus: 0, gaitConfirmed: false,
    capturing: false, canDrive: false, menuIndex: 0 };
  const pet = await renderer(classroomState({ expanded: false, classroomTeaching: false,
    teacherKeys: keys }), { windowsNative: true });
  const menu = pet.element("teacher-menu");
  assert.equal(menu.hidden, false);
  assert.equal(pet.element("teacher-choices").children[0].textContent, "挥手");
  pet.publish({ expanded: true, draft: "备课", phoneState: "speaking",
    teacherKeys: { ...keys, menuIndex: 1 } });
  assert.equal(menu.hidden, false);
  assert.equal(pet.element("teacher-choices").children[1].className, "selected");
  pet.publish({ teacherKeys: { ...keys, menuIndex: null } });
  assert.equal(menu.hidden, true);
  assert.equal(pet.calls.some(c => c.name === "send"), false);
});

test("native robot menu beside pet follows current selection without executing an action", async () => {
  const pet = await renderer(classroomState({ expanded: false }), { windowsNative: true });
  const menu = pet.element("teacher-menu");
  const selected = () => pet.element("teacher-choices").children.find(row => row.className === "selected").textContent;
  pet.publish({ teacherKeys: { ...classroomKeys, menuIndex: 0 }, phoneState: "speaking" });
  assert.equal(menu.hidden, false);
  assert.equal(selected(), "挥手");
  pet.publish({ teacherKeys: { ...classroomKeys, menuIndex: 3 } });
  assert.equal(selected(), "跳舞");
  pet.publish({ teacherKeys: { ...classroomKeys, menuIndex: 3, teachActions: ["课堂示范"] } });
  assert.equal(selected(), "课堂示范");
  pet.publish({ teacherKeys: { ...classroomKeys, warning: true } });
  assert.equal(menu.hidden, true);
  assert.equal(pet.element("teacher-drive").dataset.warning, "true");
  assert.equal(pet.calls.some(c => c.name === "send"), false);
});

test("classroom panel shows Bumi controls only while the robot is connected", async () => {
  const disconnected = { ...classroomKeys, robot: false, canDrive: false };
  const pet = await renderer(classroomState({ teacherKeys: disconnected }), { windowsNative: true });
  function check(connected) {
    assert.equal(pet.element("teacher-tools").hidden, false);
    for (const id of ["teacher-explain", "teacher-question", "teacher-end"]) {
      assert.equal(pet.element(id).hidden, false, id);
    }
    for (const id of ["teacher-roleplay", "teacher-playback", "teacher-device", "teacher-stop"]) {
      assert.equal(pet.element(id).hidden, !connected, id);
    }
  }
  check(false);
  pet.publish({ teacherKeys: { ...classroomKeys, canDrive: false } });
  check(true);
  pet.publish({ teacherKeys: disconnected });
  check(false);
  pet.publish({ teacherKeys: classroomKeys });
  check(true);
  pet.publish({ teacherKeys: undefined });
  check(false);
});

test("the classroom stop button works during a busy turn without touching the draft", async () => {
  const pet = await renderer(classroomState({ draft: "上课笔记", busy: true }), { windowsNative: true });
  const stop = pet.element("teacher-stop");
  assert.equal(stop.hidden, false);
  stop.click();
  assert.equal(pet.calls.at(-1).name, "teacher-stop");
  assert.equal(pet.element("draft").value, "上课笔记");
  pet.publish({ teacherKeys: { ...classroomKeys, robot: false, canDrive: false } });
  assert.equal(stop.hidden, true);
});

test("classroom shortcuts preserve drafts and send only the selected prompt to the active lesson", async () => {
  const pet = await renderer(classroomState({ draft: "保留这条草稿" }), { windowsNative: true });
  assert.equal(pet.element("teacher-tools").hidden, false);
  assert.equal(pet.element("teacher-roleplay").disabled, true);
  assert.equal(pet.element("teacher-drive").hidden, true);
  pet.element("teacher-roleplay").click();
  assert.equal(pet.calls.some(c => c.name === "send"), false);
  pet.input("");
  await settle();
  await pet.element("teacher-roleplay").click();
  const sent = pet.calls.filter(c => c.name === "send");
  assert.equal(sent.length, 1);
  assert.equal(pet.calls.find(c => c.name === "input" && c.args.text).args.expectedDraft, "");
  assert.match(sent[0].args.expectedDraft, /看当前屏幕.*小布米角色.*等我继续/);
  assert.equal(sent[0].args.context, "classroom-one");
  pet.publish({ classroomTeaching: false });
  assert.equal(pet.element("teacher-tools").hidden, true);
});

test("classroom shortcuts never submit after concurrent teacher edits or when permission is pending", async () => {
  const pet = await renderer(classroomState(), { windowsNative: true });
  let acknowledge;
  pet.handle((name, args) => {
    if (name === "input" && args.text === "讲解这页") return new Promise(resolve => { acknowledge = resolve; });
    return classroomState({ draft: args.text || "" });
  });
  const shortcut = pet.element("teacher-explain").click();
  await settle();
  pet.input("先说一个例子");
  acknowledge(classroomState({ draft: "讲解这页" }));
  await shortcut;
  await settle();
  assert.equal(pet.element("draft").value, "先说一个例子");
  pet.publish({ permission: { id:"q", client:"课堂" }, draft: "" });
  assert.equal(pet.element("teacher-tools").hidden, true);
  pet.element("teacher-end").click();
  await settle();
  assert.equal(pet.calls.some(c => c.name === "send" || c.name === "open"), false);
});

test("classroom panel and sprite share one control indicator and end class opens the main window", async () => {
  const pet = await renderer(classroomState(), { windowsNative: true });
  const badge = pet.element("teacher-drive");
  assert.equal(badge.parentElement.id, "teacher-drive-slot");
  pet.element("teacher-robot").click();
  assert.equal(pet.calls.at(-1).name, "open-bumi");
  pet.publish({ teacherKeys: { ...classroomKeys, canDrive: false } });
  assert.equal(badge.hidden, true);
  pet.publish({ teacherKeys: classroomKeys, phoneState: "speaking" });
  assert.equal(badge.parentElement.id, "pet");
  pet.publish({ phoneState: "" });
  await pet.element("teacher-end").click();
  assert.equal(pet.calls.find(c => c.name === "send").args.expectedDraft, "下课");
  assert.equal(pet.calls.at(-1).name, "open");
});

test("classroom panel keeps active narration available until deliberately closed", async () => {
  const pet = await renderer(classroomState({ expanded: false }), { windowsNative: true });
  pet.publish({ busy:true, reply:{ thinking:true, text:"正在思考" } });
  pet.publish({ busy:false, reply:{ text:"我们来想一想" }, remoteNarrationToken:"reply:lesson" });
  pet.publish({ expanded:true });
  assert.equal(pet.element("bubble").hidden, false);
  pet.element("teacher-playback").click();
  await settle();
  assert.equal(pet.calls.find(c => c.name === "toggle-reply-narration").args.token, "reply:lesson");
  pet.element("collapse").click();
  assert.equal(pet.calls.find(c => c.name === "teacher-interaction" && c.args.active === false).args.context, "classroom-one");
});

test("Windows TV clears a mixed draft before releasing classroom control on the next press", async () => {
  const pet = await renderer(classroomState({ draft: "哈喽哈喽。·hello，能听见吗？·" }), { windowsNative: true });
  const tv = () => pet.windowEvent("aichat:remote-back", { detail: { context: "classroom-one" } });
  const releases = () => pet.calls.filter(c => c.name === "teacher-interaction" && c.args.active === false);
  pet.element("draft").focus();
  tv();
  await settle();
  assert.equal(pet.element("draft").value, "");
  assert.equal(pet.focusedId(), "draft");
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(releases().length, 0);
  assert.deepEqual(pet.calls.filter(c => c.name === "input").map(c => c.args.text), [""]);
  tv();
  await settle();
  assert.equal(releases().length, 1);
  assert.equal(pet.element("panel").hidden, true);
});

test("classroom IME editing and queued acknowledgements never re-arm an inactive classroom", async () => {
  const pet = await renderer(classroomState(), { windowsNative: true });
  pet.element("draft").fire("compositionstart");
  assert.equal(pet.calls.at(-1).args.editing, true);
  pet.publish({ teacherKeys: { ...classroomKeys, active: false } });
  pet.element("draft").fire("compositionend");
  pet.input("草稿");
  await settle();
  assert.equal(pet.calls.some(c => c.args.active === true), false);
});

function speechBrowser() {
  const utterances = [];
  const actions = [];
  const systemVoice = { name: "Fixture voice", lang: "en-US", localService: true, default: true };
  const synth = {
    speaking: false,
    paused: false,
    getVoices: () => [systemVoice],
    speak(utterance) {
      utterances.push(utterance);
      this.speaking = true;
      queueMicrotask(() => utterance.onstart?.({ type: "start" }));
    },
    pause() { this.paused = true; actions.push("pause"); },
    resume() { this.paused = false; actions.push("resume"); },
    cancel() { this.speaking = false; this.paused = false; actions.push("cancel"); },
  };
  return {
    browser: {
      speechSynthesis: synth,
      SpeechSynthesisUtterance: class { constructor(text) { this.text = text; } },
    },
    actions, utterances,
    finish() {
      synth.speaking = false;
      utterances.at(-1)?.onend?.({ type: "end" });
    },
  };
}

const petTurn = (extra = {}) => snapshot({
  target: "session", context: "session:fixture", petReplyPresentationVersion: 1,
  ready: true, draft: "A question", attention: "", ...extra,
});

async function beginPetTurn(pet, extra = {}) {
  pet.handle(name => {
    if (name === "release-reply-focus") return null;
    assert.equal(name, "send");
    return petTurn({ expanded: false, draft: "", sentRequestId: "pet-turn-1", ...extra });
  });
  pet.element("send").click();
  await settle();
  pet.publish({ expanded: false, busy: true, draft: "", reply: { thinking: true, text: "Reasoning preview" } });
}

const finalPetReply = (text, extra = {}) => ({
  draft: "", expanded: false, busy: false,
  reply: { requestId: "pet-turn-1", thinking: false, text, speechText: text, options: [], ...extra },
});

test("Bumi replaces the followed artwork, tracks its mood and restores the latest pet when deselected", async () => {
  const followed = {
    name: "小绿", imageData: "data:image/png;base64,AA==", bgSize: "400% 400%", bgPos: "0% 0%",
  };
  const pet = await renderer(snapshot({ pet: followed }));
  const art = pet.element("art");
  assert.ok(art.style.backgroundImage.includes(followed.imageData));

  pet.publish({ preferences: { appearance: "bumi" } });
  assert.equal(art.dataset.appearance, "bumi");
  assert.doesNotMatch(art.style.backgroundImage, /data:image\/png/);
  assert.match(pet.element("pet").title, /Bumi/i);
  pet.publish({ pet: { ...followed, name: "新宠物", bgPos: "100% 66.667%" } });
  assert.equal(art.dataset.appearance, "bumi");
  assert.equal(art.style.backgroundPosition, "100% 66.667%");
  assert.match(pet.element("pet").title, /Bumi/i);

  pet.publish({ preferences: { appearance: "follow" } });
  assert.notEqual(art.dataset.appearance, "bumi");
  assert.ok(art.style.backgroundImage.includes(followed.imageData));
  assert.equal(art.style.backgroundPosition, "100% 66.667%");
  assert.match(pet.element("pet").title, /新宠物/);
});

test("restored quick replies stay in the composer and leave the collapsed pet alone", async () => {
  const speech = speechBrowser();
  const reply = { text: "An answer from before this pet session.", options: [{ icon: "🆕", text: "从零制作" }] };
  const pet = await renderer(petTurn({ expanded: false, draft: "", reply }), { speech });
  assert.equal(pet.element("bubble").hidden, true);
  assert.deepEqual(surfaceIds(pet), []);
  pet.publish({ expanded: true, reply });
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(pet.element("options").children[0].textContent, "🆕 从零制作");
  pet.publish({ expanded: false });
  await pet.flushLayout();
  assert.deepEqual(surfaceIds(pet), []);
  assert.deepEqual(speech.utterances, []);
  assert.equal(pet.calls.some(call => call.name === "send"), false);
});

test("dismissing a sent reply keeps its untagged history copy quiet after closing the draft", async () => {
  const pet = await renderer(petTurn());
  await beginPetTurn(pet);
  pet.publish(finalPetReply("The previous answer", { speechText: "" }));
  assert.equal(pet.element("reply").hidden, false);
  pet.publish({ expanded: true });
  assert.equal(pet.element("bubble").hidden, true);
  pet.publish({ expanded: false, reply: null });
  pet.publish({ reply: { text: "The previous answer", options: [], immediate: true } });
  assert.equal(pet.element("bubble").hidden, true);
  pet.publish({ reply: { text: "A fresh incoming answer" } });
  assert.equal(pet.element("reply").textContent, "A fresh incoming answer");
  assert.equal(pet.element("bubble").hidden, false);
});

for (const mode of ["typing", "remote dictation"]) {
  test(`a restored reply during ${mode} stays hidden until the new pet send gets an answer`, async () => {
    const speech = speechBrowser();
    const pet = await renderer(petTurn({ draft: "", reply: null }), { speech });
    if (mode === "typing") {
      pet.input("My new question");
      await settle();
    } else {
      assert.equal(remoteVoiceFocus(pet, 51), true);
      pet.windowEvent("aichat:remote-voice-recording", { detail: 51 });
      pet.windowEvent("aichat:remote-voice-preview", { detail: { press: 51, text: "My new" } });
    }

    // Main chat finishes hydrating history after the user has started composing.
    pet.publish({ reply: { text: "Unrelated old answer" } });
    assert.equal(pet.element("panel").hidden, false);
    assert.equal(pet.element("bubble").hidden, true);
    assert.deepEqual(speech.utterances, []);
    assert.equal(pet.calls.some(call => call.name === "send"), false);

    if (mode === "remote dictation") {
      assert.equal(pet.element("remote-voice-preview").textContent, "My new");
      pet.windowEvent("aichat:remote-voice-end", { detail: 51 });
      pet.input("My new question");
      await settle();
    }
    assert.equal(pet.element("draft").value, "My new question");
    await beginPetTurn(pet);
    assert.equal(pet.element("thinking").hidden, false);
    pet.publish(finalPetReply("An answer to my new question."));
    assert.equal(pet.element("bubble").hidden, false);
    assert.equal(pet.element("reply").textContent, "An answer to my new question.");
    assert.equal(pet.calls.filter(call => call.name === "send").length, 1);
  });
}

test("pet send collapses and starts waiting before its command acknowledgement", async () => {
  const pet = await renderer(petTurn({ reply: { text: "Previous reply" } }));
  let acknowledge;
  pet.handle(name => {
    assert.equal(name, "send");
    return new Promise(resolve => { acknowledge = resolve; });
  });
  pet.element("send").click();
  // The UI must react before the host, including when the desktop bridge is slow.
  await settle();
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("bubble").hidden, false);
  assert.equal(pet.element("thinking").hidden, false);
  assert.equal(pet.element("bubble").classList.contains("thinking"), true);
  pet.publish({ expanded: true, reply: { text: "Previous reply" } });
  assert.equal(pet.element("panel").hidden, true, "a queued pre-send snapshot cannot reopen the composer");
  assert.equal(pet.element("bubble").classList.contains("thinking"), true);
  acknowledge(petTurn({ draft: "", expanded: false, sentRequestId: "pet-turn-1" }));
  await settle();
  assert.equal(pet.element("bubble").classList.contains("thinking"), true);
  assert.equal(pet.calls.filter(call => call.name === "send").length, 1);
});

test("iframe handoff sends the draft once and replaces the waiting line with its matching reply", async () => {
  const pet = await renderer(petTurn({ expanded: false, draft: "Explain this slide" }));
  pet.handle(() => petTurn({ expanded: false, draft: "", sentRequestId: "pet-turn-1" }));
  const detail = petTurn({ expanded: false, draft: "Explain this slide" });
  pet.windowEvent("aichat:iframe-pet-send", { detail });
  pet.windowEvent("aichat:iframe-pet-send", { detail });
  await settle();
  assert.deepEqual(pet.calls.filter(call => call.name === "send"), [{
    name: "send",
    args: { context: "session:fixture", iframeHandoff: true, text: "Explain this slide" },
  }]);
  assert.equal(pet.element("reply").hidden, true);
  assert.equal(pet.element("thinking").hidden, false);
  pet.publish(finalPetReply("This slide introduces the lesson.", { speechText: "" }));
  assert.equal(pet.element("thinking").hidden, true);
  assert.equal(pet.element("reply").hidden, false);
  assert.equal(pet.element("reply").textContent, "This slide introduces the lesson.");
});

test("clicking a local reply pauses silently, resumes at the last boundary and returns focus on completion", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const speech = speechBrowser();
  speech.browser.getSelection = () => ({ toString: () => "Selected text" });
  const pet = await renderer(petTurn({ reply: { text: "An older answer" } }), { speech });
  await beginPetTurn(pet);
  pet.publish({ busy: true, reply: { text: "Partial response", requestId: "pet-turn-1" } });
  assert.equal(speech.utterances.length, 0, "old, reasoning, and partial replies must stay silent");
  const final = finalPetReply("这页用**小圆片**。\n\n- 12 个\n- [说明](https://example.test) ![图](https://example.test/chart.png) <img src=x>", { speechText: "Hello!" });
  pet.publish(final);
  await settle();
  const reply = pet.element("reply");
  assert.equal(reply.textContent, "Hello!");
  assert.doesNotMatch(reply.innerHTML, /<(?:a|img|li|strong)\b/);
  assert.deepEqual(speech.utterances.map(u => u.text), ["Hello!"]);
  assert.equal(pet.element("bubble").hidden, false);
  assert.equal(pet.element("bubble").classList.contains("thinking"), false);
  pet.publish({ ...final, attention: "another snapshot" });
  await settle();
  assert.equal(speech.utterances.length, 1);
  speech.utterances[0].onboundary({ charIndex: 3 });
  const staleEnd = speech.utterances[0].onend;
  reply.click();
  assert.equal(reply.textContent, "暂停中");
  pet.publish(final);
  staleEnd();
  assert.deepEqual(speech.utterances.map(u => u.text), ["Hello!"]);
  t.mock.timers.tick(60_000);
  assert.equal(pet.element("bubble").hidden, false, "paused audio keeps its reply visible");
  assert.equal(reply.textContent, "暂停中");
  assert.equal(pet.calls.some(call => call.name === "release-reply-focus"), false);
  reply.click();
  assert.equal(reply.textContent, "Hello!");
  assert.deepEqual(speech.utterances.map(u => u.text), ["Hello!", "lo!"]);
  assert.equal(pet.calls.some(call => call.name === "open"), false);
  speech.finish();
  await settle();
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(reply.classList.contains("speech-control"), false);
  pet.publish(final);
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(speech.utterances.length, 2);
  assert.deepEqual(pet.calls.filter(call => call.name === "release-reply-focus"), [
    { name: "release-reply-focus", args: { context: "session:fixture" } },
  ]);
});

test("main chat thinking clears on streamed prose and the answer remains after settlement", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const speech = speechBrowser();
  const pet = await renderer(petTurn({ expanded: false, draft: "" }), { speech });
  pet.publish({ busy: true, reply: { thinking: true, text: "Thinking" } });
  assert.equal(pet.element("thinking").hidden, false);
  const reply = { thinking: false, text: "Answer" };
  pet.publish({ reply });
  assert.equal(pet.element("thinking").hidden, true);
  assert.equal(pet.element("reply").textContent, "Answer");
  t.mock.timers.tick(30_000);
  assert.equal(pet.element("bubble").hidden, false);
  pet.publish({ busy: false, reply });
  assert.equal(pet.element("thinking").hidden, true);
  assert.equal(pet.element("bubble").hidden, false);
  t.mock.timers.tick(15_000);
  assert.equal(pet.element("bubble").hidden, false);
  assert.equal(speech.utterances.length, 0);
});

test("clicking the reply or its bubble controls narration owned by the main chat", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const speech = speechBrowser();
  const pet = await renderer(petTurn({ expanded: false, draft: "" }), { speech });
  const token = "reply:fixture";
  pet.publish({ busy: true, reply: { thinking: true, text: "Thinking" } });
  pet.publish({ busy: false, reply: { text: "Read by main chat" }, remoteNarrationToken: token });
  assert.equal(pet.element("reply").classList.contains("speech-control"), true);
  pet.element("reply").click();
  await settle();
  t.mock.timers.tick(60_000);
  assert.equal(pet.element("bubble").hidden, false);
  const bubble = pet.element("bubble");
  bubble.onclick({ target: bubble });
  await settle();
  assert.deepEqual(pet.calls, Array.from({ length: 2 }, () => ({
    name: "toggle-reply-narration", args: { context: "session:fixture", token },
  })));
  assert.equal(speech.utterances.length, 0);
  pet.publish({ remoteNarrationToken: null });
  assert.equal(bubble.hidden, true);
  assert.equal(pet.calls.at(-1).name, "release-reply-focus");
  assert.equal(pet.element("reply").classList.contains("speech-control"), false);
});

test("main chat pause and resume affect only the current caption", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn({ expanded: false, draft: "" }), { speech });
  pet.publish({ busy: true, reply: { thinking: true, text: "Thinking" } });
  pet.publish({ busy: false, reply: { text: "讲到这一页" }, remoteNarrationToken: "reply:fixture" });
  for (let i = 0; i < 2; ++i) pet.publish({ remoteNarrationPaused: true });
  assert.equal(pet.element("reply").textContent, "暂停中");
  assert.equal(speech.utterances.length, 0);
  pet.publish({ remoteNarrationPaused: false });
  assert.equal(pet.element("reply").textContent, "讲到这一页");
  pet.publish({ remoteNarrationToken: null });
  assert.equal(pet.element("bubble").hidden, true);
});

test("thinking clears when a main chat stops or repeats a recently displayed reply", async () => {
  const pet = await renderer(petTurn({ expanded: false, draft: "" }));
  const reply = { thinking: false, text: "Previous answer" };
  const thinking = { thinking: true, text: "Thinking" };
  pet.publish({ busy: false, reply });
  pet.publish({ busy: true, reply: thinking });
  assert.equal(pet.element("thinking").hidden, false);
  pet.publish({ busy: false, reply });
  assert.equal(pet.element("thinking").hidden, true);
  pet.publish({ busy: true, reply: thinking });
  assert.equal(pet.element("thinking").hidden, false);
  pet.publish({ busy: false, reply: thinking });
  assert.equal(pet.element("bubble").hidden, true);
});

test("silent pet replies stay visible until the composer opens", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  async function timedReply(text, options = []) {
    const pet = await renderer(petTurn());
    await beginPetTurn(pet);
    pet.publish(finalPetReply(text, { options }));
    await settle();
    assert.equal(pet.element("reply").hidden, false);
    return pet;
  }
  const short = await timedReply("Yes.");
  const long = await timedReply("A longer answer for the reader to finish. ".repeat(12), [{ text: "Continue" }]);
  t.mock.timers.tick(20_000);
  assert.equal(short.element("bubble").hidden, false);
  assert.equal(long.element("bubble").hidden, false);
  long.publish({ expanded: true });
  assert.equal(long.element("bubble").hidden, true);
  assert.equal(long.element("options").children[0].disabled, false);
});

test("pet reply binds a fast final to the acknowledged send and respects empty spoken text", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  for (const speechText of ["Matched answer", ""]) {
    const speech = speechBrowser();
    const pet = await renderer(petTurn(), { speech });
    let acknowledge;
    pet.handle(() => new Promise(resolve => { acknowledge = resolve; }));
    pet.element("send").click();
    await settle();
    pet.publish(finalPetReply("Another turn", { requestId: "other-request" }));
    assert.equal(speech.utterances.length, 0);
    const final = finalPetReply(speechText || "![image](https://example.test/photo.jpg)", { speechText });
    pet.publish(final);
    acknowledge(petTurn({ ...final, sentRequestId: "pet-turn-1" }));
    await settle();
    assert.deepEqual(speech.utterances.map(u => u.text), speechText ? [speechText] : []);
    assert.equal(pet.element("bubble").classList.contains("thinking"), false);
    speech.finish();
  }
});

test("pet reply from a legacy page uses the sent turn's busy transition before speaking", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const speech = speechBrowser();
  const initial = snapshot({ ready: true, draft: "Hello", reply: { text: "Previous turn" } });
  const pet = await renderer(initial, { speech });
  pet.handle(() => ({ ...initial, draft: "", expanded: false }));
  pet.element("send").click();
  await settle();
  pet.publish({ expanded: false, draft: "", busy: false });
  assert.equal(speech.utterances.length, 0);
  pet.publish({ busy: true, reply: { thinking: true, text: "private reasoning" } });
  pet.publish({ busy: false, reply: { text: "Final words ![picture](https://example.test/x.png)" } });
  await settle();
  assert.deepEqual(speech.utterances.map(u => u.text.trim()), ["Final words"]);
  speech.finish();
});

for (const elapsed of [0, 180_001]) {
  test(`pet thinking clears on idle after ${elapsed} ms and still accepts a late tagged reply`, async t => {
    t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
    const speech = speechBrowser();
    const pet = await renderer(petTurn(), { speech });
    await beginPetTurn(pet);
    t.mock.timers.tick(elapsed);
    assert.equal(pet.element("thinking").hidden, false, "the page is still actively generating");
    pet.publish({ busy: false, reply: null });
    assert.equal(pet.element("thinking").hidden, true);
    pet.publish(finalPetReply("A late result"));
    await settle();
    assert.equal(pet.element("reply").hidden, false);
    assert.deepEqual(speech.utterances.map(u => u.text), ["A late result"]);
    speech.finish();
  });
}

test("pet reply shows untagged coalesced or external answers silently without reviving superseded text", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const speech = speechBrowser();
  const initial = snapshot({ ready: true, draft: "Hello", reply: { text: "Previous" } });
  const pet = await renderer(initial, { speech });
  pet.handle(() => ({ ...initial, draft: "", expanded: false }));
  pet.element("send").click();
  await settle();
  const first = { text: "An answer without a busy transition" };
  pet.publish({ expanded: false, draft: "", reply: first, busy: false });
  assert.equal(pet.element("reply").textContent, first.text);
  assert.equal(pet.element("reply").hidden, false);
  t.mock.timers.tick(16_000);
  const external = { text: "What next?", options: [{ text: "Continue" }] };
  pet.publish({ reply: external });
  assert.equal(pet.element("reply").textContent, external.text);
  pet.publish({ reply: first });
  assert.ok(pet.element("reply").hidden || pet.element("reply").textContent !== first.text);
  assert.deepEqual(speech.utterances, []);
});

test("pet send failure restores the composer and draft without speaking or retrying", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech });
  pet.handle((name, args) => {
    if (name === "expand") return petTurn({ expanded: args.expanded });
    assert.equal(name, "send");
    throw Error("Send rejected");
  });
  pet.element("send").click();
  await settle();
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(pet.element("draft").value, "A question");
  assert.match(pet.element("error").textContent, /Send rejected/);
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(speech.utterances.length, 0);
  assert.equal(pet.calls.filter(call => call.name === "send").length, 1);
});

test("the open pet composer supports both immediate and editable quick replies", async () => {
  const html = fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8");
  const panel = html.match(/<section id="panel"[^>]*>([\s\S]*?)<\/section>/)?.[1];
  assert.match(panel || "", /id="options"/, "the choices must be reachable inside the composer");
  for (const immediate of [true, false]) {
    const initial = petTurn({ expanded: false, draft: "", reply: { text: "Choose", immediate, options: [{ text: "Continue" }] } });
    const pet = await renderer(initial);
    pet.publish({ expanded: true });
    assert.equal(pet.element("bubble").hidden, true);
    assert.equal(pet.element("options").children[0].disabled, false);
    await pet.element("options").children[0].onclick();
    await settle();
    assert.deepEqual(pet.calls.filter(call => ["input", "send"].includes(call.name)).map(call => call.name),
      immediate ? ["input", "send"] : ["input"]);
    assert.equal(pet.element("panel").hidden, immediate);
    if (immediate) assert.equal(pet.element("bubble").classList.contains("thinking"), true);
    else assert.equal(pet.element("draft").value, "Continue");
  }
});

test("pet reply stops narration on native hide or context change and ignores a late speech event", async () => {
  for (const leave of ["native-hide", "document-hide", "context"]) {
    const speech = speechBrowser();
    const pet = await renderer(petTurn(), { speech });
    await beginPetTurn(pet);
    const final = finalPetReply("Read this answer");
    pet.publish(final);
    await settle();
    assert.equal(speech.utterances.length, 1);
    if (leave === "native-hide") pet.windowEvent("aichat:pet-hidden");
    else if (leave === "document-hide") pet.setHidden(true);
    else pet.publish({ context: "session:other", busy: false, reply: null });
    await settle();
    assert.ok(speech.actions.includes("cancel"), `speech must stop on ${leave}`);
    speech.finish();
    await settle();
    assert.equal(speech.utterances.length, 1);
    assert.equal(pet.element("bubble").hidden, true);
  }
});

const sharedTurn = (extra = {}) => petTurn({ petStreamingSpeechVersion: 1, ...extra });
const sharedSpeech = (state, text = "", requestId = "pet-turn-1") => ({ requestId, state, text });

async function sharedPet() {
  const system = speechBrowser();
  const pet = await renderer(sharedTurn(), { speech: system });
  pet.handle(name => name === "send"
    ? sharedTurn({ expanded: false, draft: "", sentRequestId: "pet-turn-1" }) : null);
  pet.element("send").click();
  await settle();
  return { pet, system };
}

test("giving the keyboard back to the slides keeps the ongoing explanation playing", async () => {
  const { pet } = await sharedPet();
  pet.publish({ classroomTeaching: true, teacherKeys: classroomKeys, expanded: false, draft: "",
    busy: true, petSpeech: sharedSpeech("speaking", "第一句。") });
  pet.publish({ teacherKeys: { ...classroomKeys, active: false } });
  assert.equal(pet.calls.some(c => c.name === "cancel-speech"), false);
  assert.equal(pet.element("bubble").hidden, false);
  pet.publish({ petSpeech: sharedSpeech("speaking", "第一句。第二句。") });
  assert.equal(pet.element("reply").textContent, "第一句。第二句。");
  pet.publish({ ...finalPetReply("第一句。第二句。"), petSpeech: sharedSpeech("ended") });
  assert.equal(pet.element("bubble").hidden, true);
});

test("shared pet speech displays live prose before the final reply and controls that same turn", async () => {
  const { pet, system } = await sharedPet();
  const first = "A full sentence is available now.";
  const more = first + " The answer continues.";
  pet.publish({ expanded: false, busy: true, reply: null, petSpeech: sharedSpeech("waiting") });
  assert.equal(pet.element("thinking").hidden, false);
  pet.publish({ busy: true, reply: null, petSpeech: sharedSpeech("speaking", first) });
  assert.equal(pet.element("thinking").hidden, true);
  assert.equal(pet.element("reply").hidden, false);
  assert.equal(pet.element("reply").textContent, first);
  assert.match(pet.element("reply").title, /暂停/);
  let releasePause;
  pet.handle(name => name === "pause-speech" ? new Promise(resolve => { releasePause = resolve; }) : null);
  pet.element("reply").click();
  pet.element("reply").click();
  await settle();
  assert.equal(pet.calls.filter(c => c.name === "pause-speech").length, 1);
  pet.publish({ busy: true, petSpeech: sharedSpeech("paused", more) });
  releasePause(null);
  await settle();
  assert.match(pet.element("reply").title, /继续|恢复/);
  assert.equal(pet.element("reply").textContent, "暂停中");
  pet.publish({ petSpeech: sharedSpeech("paused", more) });
  assert.equal(system.utterances.length, 0);
  pet.element("reply").click();
  await settle();
  const controls = pet.calls.filter(call => call.name.endsWith("-speech"));
  assert.deepEqual(controls.map(call => call.name), ["pause-speech", "resume-speech"]);
  assert.ok(controls.every(call => call.args.context === "session:fixture" && call.args.speechRequestId === "pet-turn-1"));
  assert.equal(pet.calls.some(call => call.name === "open"), false);
  pet.publish({ ...finalPetReply(more), petSpeech: sharedSpeech("speaking", more) });
  assert.equal(pet.element("reply").hidden, false, "receiving the final text must keep ongoing playback visible");
  pet.publish({ petSpeech: sharedSpeech("ended", more) });
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(system.utterances.length, 0, "never replay shared speech through the system voice");
  assert.deepEqual(pet.calls.at(-1), { name: "release-reply-focus", args: { context: "session:fixture" } });
});

test("a finishing reply cannot release the focus of a newly opened draft", async () => {
  const { pet } = await sharedPet();
  pet.publish({ expanded: false, busy: true, draft: "", petSpeech: sharedSpeech("speaking", "上一页") });
  assert.equal(pet.element("reply").hidden, false);
  pet.publish({ expanded: true, draft: "下一页" });
  pet.publish({ busy: false, petSpeech: sharedSpeech("ended") });
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(pet.element("draft").value, "下一页");
  assert.equal(pet.calls.some(call => call.name === "release-reply-focus"), false);
});

test("Windows pet waits for keyboard Enter provenance before sending from the draft or toolbar", async () => {
  for (const id of ["draft", "send"]) {
    const pet = await renderer(snapshot({ ready: true, expanded: true, draft: "Keep this draft" }), { windowsNative: true });
    const target = pet.element(id);
    target.focus();
    let allowed = false;
    pet.handle(async name => name === "keyboard-enter" ? { allowed } : {});
    const enter = () => {
      let cancelled = false;
      pet.element("panel").fire("keydown", { target, key: "Enter", isTrusted: true, timeStamp: 125,
        preventDefault() { cancelled = true; }, stopImmediatePropagation() {} });
      assert.equal(cancelled, true);
    };
    enter();
    await settle();
    assert.equal(pet.calls.some(call => call.name === "send"), false);
    assert.equal(pet.element("draft").value, "Keep this draft");
    allowed = true;
    enter();
    await settle();
    assert.equal(pet.calls.filter(call => call.name === "send").length, 1);
  }
});

test("Windows remote OK pauses and resumes a busy narrated reply with the composer closed", async () => {
  const { pet } = await sharedPet();
  const ok = context => pet.windowEvent("aichat:remote-ok", { detail: { context, voiceDraftOnly: true } });
  pet.publish({ expanded: false, busy: true, draft: "", petSpeech: sharedSpeech("speaking", "讲解内容") });
  assert.equal(pet.element("panel").hidden, true);
  ok("old");
  assert.deepEqual(pet.calls.map(call => call.name), ["send"]);
  ok("session:fixture");
  ok("session:fixture");
  await settle();
  pet.publish({ busy: false, draft: "retain", petSpeech: sharedSpeech("paused", "讲解内容") });
  ok("session:fixture");
  await settle();
  assert.deepEqual(pet.calls.filter(call => ["pause-speech", "resume-speech", "open", "send", "stop"].includes(call.name))
    .map(call => call.name), ["send", "pause-speech", "resume-speech"]);
  assert.equal(pet.calls.find(call => call.name === "pause-speech").args.speechRequestId, "pet-turn-1");
  assert.equal(pet.calls.at(-1).args.speechRequestId, "pet-turn-1");
});

test("Windows remote OK in the foreground chat pauses the pet's local speech", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech });
  await beginPetTurn(pet);
  pet.publish(finalPetReply("讲解内容"));
  await settle();
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("reply").textContent, "讲解内容");
  const ok = () => pet.windowEvent("aichat:remote-ok", {
    detail: { context: "session:fixture", voiceDraftOnly: true, narrationOnly: true },
  });
  ok();
  assert.equal(pet.element("reply").textContent, "暂停中");
  assert.equal(pet.element("reply").hidden, false);
  ok();
  assert.deepEqual(speech.utterances.map(item => item.text), ["讲解内容", "讲解内容"]);
  speech.finish();
  ok();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["send", "release-reply-focus"]);
});

test("Bumi OK toggles the current lesson narration without sending or opening a draft", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech, windowsNative: true });
  await beginPetTurn(pet);
  pet.handle(() => null);
  pet.publish({ ...finalPetReply("开始讲解。"), teacherKeys: { ...classroomKeys, quickMenu: true } });
  const claim = pet.calls.find(c => c.name === "reply-narration-keys" && c.args.eligible).args;
  const count = pet.calls.length;
  const ok = () => pet.windowEvent("aichat:remote-ok", { detail: { ...claim, narrationOnly: true } });
  ok();
  assert.deepEqual(speech.utterances.map(x => x.text), ["开始讲解。"]);
  ok();
  assert.equal(speech.utterances.at(-1).text, "开始讲解。");
  speech.finish();
  ok();
  await settle();
  assert.equal(pet.calls.slice(count).some(c => ["send", "expand", "input"].includes(c.name)), false);
});

test("foreground AIChat can pause an occluded Windows pet reply until the pet is explicitly hidden", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech, windowsNative: true });
  await beginPetTurn(pet);
  pet.handle(() => null);
  pet.publish(finalPetReply("Keep reading this reply."));
  const claim = pet.calls.find(call => call.name === "reply-narration-keys" && call.args.eligible).args;
  pet.setHidden(true); // WebView2 occlusion while the main chat is active
  const ok = owner => pet.windowEvent("aichat:remote-ok", { detail: { context: claim.context, owner, narrationOnly: true } });
  ok("local:stale");
  ok(claim.owner);
  ok(claim.owner);
  assert.deepEqual(speech.utterances.map(item => item.text), ["Keep reading this reply.", "Keep reading this reply."]);
  const actions = speech.actions.length;
  pet.windowEvent("aichat:pet-hidden");
  assert.equal(pet.calls.filter(call => call.name === "reply-narration-keys").at(-1).args.eligible, false);
  ok(claim.owner);
  assert.deepEqual(speech.actions.slice(actions), ["cancel"]);
});

test("plain keyboard Enter toggles the collapsed reply from outside the reply element", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech, windowsNative: true });
  await beginPetTurn(pet);
  let allow = true;
  pet.handle(name => name === "keyboard-enter" ? { allowed: allow } : null);
  pet.publish(finalPetReply("First sentence."));
  const claim = pet.calls.find(call => call.name === "reply-narration-keys")?.args;
  assert.equal(claim?.eligible, true);
  assert.match(claim.owner, /^local:/);
  const enter = (extra = {}) => pet.windowEvent("keydown", { key: "Enter", isTrusted: true, timeStamp: 1,
    stopImmediatePropagation() {}, ...extra });
  const ok = owner => pet.windowEvent("aichat:remote-ok", { detail: { context: claim.context, owner, narrationOnly: true } });
  enter();
  enter({ repeat: true });
  enter({ shiftKey: true });
  enter({ isComposing: true });
  await settle();
  assert.deepEqual(speech.utterances.map(item => item.text), ["First sentence."]);
  allow = false;
  enter(); // The native remote owns this Enter.
  await settle();
  ok("local:old");
  assert.equal(speech.utterances.length, 1);
  ok(claim.owner);
  assert.equal(speech.utterances[1].text, "First sentence.");
  allow = true;
  enter();
  await settle();
  enter();
  await settle();
  assert.deepEqual(speech.utterances.slice(2).map(item => item.text), ["First sentence."]);
  speech.finish();
  assert.deepEqual(pet.calls.filter(call => call.name === "reply-narration-keys").map(call => call.args),
    [claim, { ...claim, eligible: false }]);
  ok(claim.owner);
  enter();
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "send").length, 1);
  assert.equal(pet.element("panel").hidden, true);
});

test("shared pet speech binds pre-ack snapshots to the originating request and ignores foreign IDs", async () => {
  const system = speechBrowser();
  const pet = await renderer(sharedTurn(), { speech: system });
  let acknowledge;
  pet.handle(() => new Promise(resolve => { acknowledge = resolve; }));
  pet.element("send").click();
  await settle();
  pet.publish({ expanded: false, busy: true, petSpeech: sharedSpeech("speaking", "Someone else's turn", "other") });
  assert.equal(pet.element("reply").hidden, true);
  pet.publish({ petSpeech: sharedSpeech("speaking", "The first phrase") });
  assert.equal(pet.element("reply").hidden, true);
  acknowledge(sharedTurn({ expanded: false, draft: "", busy: true, sentRequestId: "pet-turn-1" }));
  await settle();
  assert.equal(pet.element("reply").textContent, "The first phrase");
  assert.equal(pet.element("reply").hidden, false);
  pet.publish({ petSpeech: sharedSpeech("ended", "Stale completion", "other") });
  assert.equal(pet.element("reply").textContent, "The first phrase");
  assert.equal(pet.element("reply").hidden, false);
  pet.windowEvent("aichat:pet-hidden");
  assert.deepEqual(system.utterances, []);
});

test("a delayed final answer never revives the caption after speech ends, hide or context change", async () => {
  for (const finish of ["ended", "native-hide", "context-change"]) {
    const { pet, system } = await sharedPet();
    pet.publish({ expanded: false, busy: true, reply: null, petSpeech: sharedSpeech("speaking", "Audio first.") });
    assert.equal(pet.element("reply").hidden, false);
    if (finish === "ended") {
      pet.publish({ busy: true, petSpeech: sharedSpeech("ended") });
      assert.equal(pet.element("bubble").hidden, true);
    }
    if (finish === "native-hide") pet.windowEvent("aichat:pet-hidden");
    if (finish === "context-change") pet.publish({ context: "session:next", busy: false, reply: null, petSpeech: null });
    const oldTurn = { ...finalPetReply("Audio first. **Complete answer.**"), petSpeech: sharedSpeech("ended", "Audio first.") };
    pet.publish(oldTurn);
    await settle();
    assert.equal(pet.element("bubble").hidden, true);
    assert.equal(pet.calls.filter(call => call.name === "release-reply-focus").length, finish === "ended" ? 1 : 0);
    assert.deepEqual(system.utterances, []);
  }
});

test("shared pet speech cancels the original send if its acknowledgment arrives after switching conversations", async () => {
  const system = speechBrowser();
  const pet = await renderer(sharedTurn(), { speech: system });
  let acknowledge;
  pet.handle(name => name === "send" ? new Promise(resolve => { acknowledge = resolve; }) : null);
  pet.element("send").click();
  await settle();
  pet.publish({ context: "session:next", busy: false, reply: null, petSpeech: null });
  assert.equal(pet.calls.some(call => call.name === "cancel-speech"), false);
  acknowledge(sharedTurn({ expanded: false, draft: "", sentRequestId: "pet-turn-1" }));
  await settle();
  const cancels = pet.calls.filter(call => call.name === "cancel-speech");
  assert.equal(cancels.length, 1);
  assert.equal(cancels[0].args.context, "session:fixture");
  assert.equal(cancels[0].args.speechRequestId, "pet-turn-1");
  assert.equal(pet.element("bubble").hidden, true);
  assert.deepEqual(system.utterances, []);
});

test("shared pet speech keeps text visible if the configured voice is unavailable", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const { pet, system } = await sharedPet();
  pet.publish({ busy: true, petSpeech: sharedSpeech("unavailable") });
  pet.publish({ ...finalPetReply("The written answer"), petSpeech: sharedSpeech("unavailable") });
  assert.equal(pet.element("reply").textContent, "The written answer");
  assert.equal(pet.element("reply").hidden, false);
  assert.deepEqual(system.utterances, []);
  t.mock.timers.tick(16_000);
  assert.equal(pet.element("bubble").hidden, false);
});

test("offline and legacy pet snapshots allow typing while remote actions stay unavailable", async () => {
  for (const ready of [false, undefined]) {
    const pet = await renderer(snapshot({ ready }));
    assert.equal(pet.element("draft").disabled, false);
    for (const id of ["send", "dictation", "call"]) assert.equal(pet.element(id).disabled, true);
    pet.input("离线记录，稍后发送");
    await settle();
    pet.publish({ draft: "", attention: "等待本机服务" });
    assert.equal(pet.element("draft").value, "离线记录，稍后发送");
    assert.deepEqual(pet.calls, [], "offline edits must stay local");
  }
});

test("ready pet voice buttons forward the current persona or session context", async () => {
  for (const [context, target] of [["persona:alice", "persona"], ["session:legacy", "session"]]) {
    const pet = await renderer(snapshot({ context, target, ready: true, canCall: true, attention: "" }));
    assert.equal(pet.element("dictation").disabled, false);
    assert.equal(pet.element("call").disabled, false);
    assert.equal(pet.element("dictation-label").textContent, "语音输入");
    assert.equal(pet.element("call-label").textContent, "通话");
    pet.element("dictation").click();
    await settle();
    pet.element("call").click();
    await settle();
    assert.deepEqual(pet.calls, [
      { name: "dictation", args: { context } },
      { name: "call", args: { context } },
    ]);
  }
});

test("recovering pet readiness enables voice without starting capture automatically", async () => {
  const pet = await renderer(snapshot({ canCall: true }));
  pet.element("dictation").click();
  pet.element("call").click();
  await settle();
  assert.deepEqual(pet.calls, []);
  pet.publish({ ready: true, attention: "" });
  await settle();
  assert.equal(pet.element("dictation").disabled, false);
  assert.equal(pet.element("call").disabled, false);
  assert.deepEqual(pet.calls, [], "a restored page snapshot must not replay media actions");
  pet.element("dictation").click();
  await settle();
  assert.deepEqual(pet.calls, [{ name: "dictation", args: { context: "persona:alice" } }]);
});

test("dictation excludes calls and rich drafts while remaining stoppable", async () => {
  const pet = await renderer(snapshot({ ready: true, canCall: true, dictating: true, attention: "" }));
  assert.equal(pet.element("dictation-label").textContent, "停止输入");
  assert.equal(pet.element("dictation").disabled, false);
  assert.equal(pet.element("call").disabled, true);
  pet.element("call").click();
  pet.element("dictation").click();
  await settle();
  assert.deepEqual(pet.calls, [{ name: "dictation", args: { context: "persona:alice" } }]);
  pet.publish({ dictating: false, richDraft: true });
  assert.equal(pet.element("dictation").disabled, true);
  pet.element("dictation").click();
  await settle();
  assert.equal(pet.calls.length, 1);
});

test("missing call capability permits dictation and still allows an active call to stop", async () => {
  for (const [canCall, callUnavailableReason] of [[false, "当前 SDK 无可用的实时通话模型。"], [undefined, undefined]]) {
    const pet = await renderer(snapshot({ ready: true, canCall, callUnavailableReason, attention: "" }));
    assert.equal(pet.element("dictation").disabled, false);
    assert.equal(pet.element("call").disabled, true);
    const hint = pet.element("call").title;
    if (callUnavailableReason) assert.equal(hint, callUnavailableReason);
    else assert.match(hint, /AIChat.*语音/);
    assert.equal(pet.element("call")["aria-description"], hint);
    assert.equal(pet.element("status").textContent, hint);
    pet.element("call").click();
    await settle();
    assert.deepEqual(pet.calls, []);

    pet.publish({ voice: { active: true, muted: false, state: "listening" } });
    assert.equal(pet.element("dictation").disabled, true);
    assert.equal(pet.element("call").disabled, false);
    assert.equal(pet.element("call-label").textContent, "结束通话");
    assert.equal(pet.element("call").title, "结束通话");
    assert.equal(pet.element("mute").hidden, false);
    pet.element("dictation").click();
    pet.element("mute").click();
    await settle();
    pet.element("call").click();
    await settle();
    assert.deepEqual(pet.calls, [
      { name: "mute", args: { context: "persona:alice" } },
      { name: "call", args: { context: "persona:alice" } },
    ]);
  }
});

test("microphone permission failures stay visible without replaying the request", async () => {
  const pet = await renderer(snapshot({ ready: true, canCall: true, attention: "" }));
  pet.handle(async () => { throw new Error("麦克风权限被拒绝，请在系统设置中允许访问"); });
  pet.element("dictation").click();
  await settle();
  assert.equal(pet.calls.length, 1);
  assert.match(pet.element("error").textContent, /麦克风权限被拒绝/);
  pet.publish({ ready: true });
  await settle();
  assert.equal(pet.calls.length, 1);
  assert.match(pet.element("error").textContent, /麦克风权限被拒绝/);
});

test("reconnect retains the offline draft and only explicit send synchronizes then sends it", async () => {
  const pet = await renderer();
  pet.input("重连后保留的草稿");
  await settle();
  pet.publish({ ready: true, draft: "", attention: "" });
  await settle();
  assert.equal(pet.element("draft").value, "重连后保留的草稿");
  assert.deepEqual(pet.calls, [], "reconnect must not replay edits or send automatically");
  pet.element("send").click();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input", "send"]);
  assert.equal(pet.calls[0].args.text, "重连后保留的草稿");
  assert.equal(pet.calls[0].args.context, "persona:alice");
});

test("failed draft synchronization retains text and does not send", async () => {
  const pet = await renderer();
  pet.input("不能丢失的内容");
  pet.publish({ ready: true, draft: "", attention: "" });
  pet.handle(async name => {
    if (name === "input") throw new Error("本机服务已断开");
    throw new Error(`unexpected action ${name}`);
  });
  pet.element("send").click();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input"]);
  assert.equal(pet.element("draft").value, "不能丢失的内容");
  assert.match(pet.element("error").textContent, /本机服务已断开/);
});

test("pending online input survives stale snapshots and send waits for its acknowledgement", async () => {
  const pet = await renderer(snapshot({ ready: true, attention: "" }));
  let acknowledge;
  pet.handle((name, args) => {
    if (name === "input") return new Promise(resolve => { acknowledge = resolve; });
    return snapshot({ ready: true, draft: "", attention: "" });
  });
  pet.input("等待确认的输入");
  await settle();
  pet.publish({ draft: "" });
  assert.equal(pet.element("draft").value, "等待确认的输入");
  pet.element("send").click();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input"]);
  acknowledge(snapshot({ ready: true, draft: "等待确认的输入", attention: "" }));
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input", "send"]);
});

test("changing context discards the old local draft without sending it to the new owner", async () => {
  const pet = await renderer();
  pet.input("Alice 的离线草稿");
  await settle();
  pet.publish({ context: "persona:bob", ready: true, draft: "Bob 的草稿", attention: "" });
  assert.equal(pet.element("draft").value, "Bob 的草稿");
  assert.deepEqual(pet.calls, []);
  pet.element("send").click();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["send"]);
  assert.equal(pet.calls[0].args.context, "persona:bob");
});

test("a late acknowledgement from a previous context cannot restore or send its draft", async () => {
  const pet = await renderer(snapshot({ ready: true, attention: "" }));
  let acknowledge;
  pet.handle(() => new Promise(resolve => { acknowledge = resolve; }));
  pet.input("Alice 的待确认输入");
  await settle();
  pet.element("send").click();
  await settle();
  pet.publish({ context: "persona:bob", ready: true, draft: "Bob 的草稿", attention: "" });
  acknowledge(snapshot({ ready: true, draft: "Alice 的待确认输入", attention: "" }));
  await settle();
  assert.equal(pet.element("draft").value, "Bob 的草稿");
  assert.deepEqual(pet.calls.map(call => call.name), ["input"]);
});

test("an earlier online acknowledgement cannot discard edits made after disconnect", async () => {
  const pet = await renderer(snapshot({ ready: true, attention: "" }));
  let acknowledge;
  let count = 0;
  pet.handle((name, args) => {
    if (name === "input" && count++ === 0) return new Promise(resolve => { acknowledge = resolve; });
    return snapshot({ ready: true, draft: name === "input" ? args.text : "", attention: "" });
  });
  pet.input("在线输入");
  await settle();
  pet.publish({ ready: false, draft: "" });
  pet.input("断开后继续编辑的新内容");
  acknowledge(snapshot({ ready: false, draft: "在线输入" }));
  await settle();
  assert.equal(pet.element("draft").value, "断开后继续编辑的新内容");
  pet.publish({ ready: true, draft: "在线输入", attention: "" });
  pet.element("send").click();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input", "input", "send"]);
  assert.equal(pet.calls[1].args.text, "断开后继续编辑的新内容");
});

test("editing while send synchronizes a draft requires another explicit send", async () => {
  const pet = await renderer();
  let acknowledge;
  let count = 0;
  pet.handle((name, args) => {
    if (name === "input" && count++ === 0) return new Promise(resolve => { acknowledge = resolve; });
    return snapshot({ ready: true, draft: args.text, attention: "" });
  });
  pet.input("点击发送前的草稿");
  pet.publish({ ready: true, draft: "", attention: "" });
  pet.element("send").click();
  await settle();
  pet.input("点击发送后继续编辑的内容");
  acknowledge(snapshot({ ready: true, draft: "点击发送前的草稿", attention: "" }));
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input", "input"]);
  assert.equal(pet.element("draft").value, "点击发送后继续编辑的内容");
});

test("rich drafts and active dictation still prevent text editing", async () => {
  const pet = await renderer();
  for (const extra of [
    { ready: false, richDraft: true, dictating: false },
    { ready: true, richDraft: true, dictating: false },
    { ready: false, richDraft: false, dictating: true },
    { ready: true, richDraft: false, dictating: true },
  ]) {
    pet.publish(extra);
    assert.equal(pet.element("draft").disabled, true);
  }
});

test("IME composition and Shift+Enter never submit the draft", async () => {
  const pet = await renderer(snapshot({ ready: true, attention: "" }));
  let prevented = 0;
  for (const event of [{ isComposing: true }, { shiftKey: true }]) {
    pet.element("draft").fire("keydown", {
      key: "Enter", preventDefault() { prevented++; }, ...event,
    });
  }
  await settle();
  assert.equal(prevented, 0);
  assert.deepEqual(pet.calls, []);
});

function remoteBack(pet, context = "persona:alice") {
  pet.windowEvent("aichat:remote-back", { detail: { context } });
}

for (const windowsNative of [true, false]) test((windowsNative ? "Windows TV" : "Mac TV / Back") + " collapses blank and dot-only drafts in one press without timing metadata", async () => {
  for (const draft of ["·", "·".repeat(24), "·· ·", "  ", "...", "…"]) {
    const pet = await renderer(snapshot({ ready: true, draft }), { windowsNative, macNative: !windowsNative });
    remoteBack(pet);
    await settle();
    assert.equal(pet.element("draft").value, "");
    assert.equal(pet.element("panel").hidden, true, draft);
    assert.deepEqual(pet.calls.map(call => call.name).sort(), ["expand", "input"]);
  }
});

test("Windows TV recognizes middle dots and matching keyboard echoes", async () => {
  for (const { code, key, inserted = key, initial = "", offset = 10, echo } of [
    { code: "Backquote", key: "Process", inserted: "·", echo: true },
    { code: "Backquote", key: "`", inserted: "···", echo: true },
    { code: "Backquote", key: "Process", initial: "·", inserted: "·", echo: true },
    { code: "Backquote", key: "Process", inserted: "··a", echo: false },
    { code: "Comma", key: ",", echo: true },
    { code: "Backquote", key: "`", echo: true },
    { code: "Backquote", key: "`", inserted: ",", echo: true },
    { code: "Comma", key: ",", inserted: "，", echo: true },
    { code: "Backquote", key: "Process", inserted: "，", echo: true },
    { code: "Backquote", key: "`", offset: 600, echo: false },
    { code: "Comma", key: ",", offset: 600, echo: false },
    { code: "Comma", key: ",", initial: ",", echo: false },
    { code: "Comma", key: ",", inserted: "a", echo: false },
    { code: "Comma", key: ",", inserted: ",more", echo: false },
    { code: "Backquote", key: "`", initial: "real", echo: false },
  ]) {
    const pet = await renderer(snapshot({ ready: true, draft: initial }), { windowsNative: true });
    const field = pet.element("draft");
    field.fire("keydown", { code, key, timeStamp: 150, isTrusted: true });
    pet.input(initial + inserted);
    await settle();
    assert.equal(field.value, initial + inserted, "keyboard punctuation alone is ordinary text");
    assert.equal(pet.element("panel").hidden, false);
    pet.windowEvent("aichat:remote-back", { detail: {
      context: "persona:alice", tvMakeMs: Math.round(performance.timeOrigin + 150 + offset),
    } });
    await settle();
    assert.equal(field.value, "");
    assert.equal(pet.element("panel").hidden, echo, JSON.stringify({ code, key, inserted, initial, offset }));
  }
});

test("Windows TV closes a middle-dot-only draft regardless of how the dots arrived", async () => {
  for (const mode of ["repeat", "composition", "no keydown", "keyboard", "paste"]) {
    const pet = await renderer(snapshot({ ready: true }), { windowsNative: true });
    const field = pet.element("draft");
    for (let i = 0; i < 18; i++) {
      const event = { isTrusted: true, timeStamp: 150 + i * 30, isComposing: mode === "composition" };
      if (mode !== "no keydown" && mode !== "paste") {
        field.fire("keydown", { ...event, code: "Backquote", key: "Process", repeat: i > 0 });
      }
      field.fire("beforeinput", { ...event, data: "·", inputType: mode === "paste" ? "insertFromPaste" :
        event.isComposing ? "insertCompositionText" : "insertText" });
      pet.input(field.value + "·");
    }
    await settle();
    assert.equal(field.value, "·".repeat(18), "punctuation alone must never trigger Back");
    pet.windowEvent("aichat:remote-back", { detail: {
      context: "persona:alice", tvMakeMs: Math.round(performance.timeOrigin + (mode === "keyboard" ? 900 : 150)),
    } });
    await settle();
    assert.equal(field.value, "");
    assert.equal(pet.element("panel").hidden, true, mode);
  }
});

test("a verified TV hold removes dots without closing, and late checks cannot erase edits", async () => {
  for (const mode of ["held", "keyboard", "changed", "switched"]) {
    const pet = await renderer(snapshot({ ready: true }), { windowsNative: true });
    const field = pet.element("draft");
    let respond;
    pet.handle((name, args) => name === "tv-held" ? new Promise(resolve => { respond = resolve; }) :
      snapshot({ ready: true, draft: args.text }));
    const event = { isTrusted: true, timeStamp: 150, inputType: "insertText", data: "·" };
    field.fire("beforeinput", event);
    field.value = "·";
    field.fire("input", event);
    await settle();
    if (mode === "changed") pet.input("·my edit");
    if (mode === "switched") pet.publish({ context: "persona:bob", draft: "·" });
    respond({ held: mode !== "keyboard" });
    await settle();
    assert.equal(field.value, mode === "changed" ? "·my edit" : mode === "held" ? "" : "·", mode);
    assert.equal(pet.element("panel").hidden, false);
    if (mode === "held") assert.equal(pet.calls.at(-1).args.text, "");
  }
});

test("one Windows TV press collapses an empty editor despite WebView2 occlusion, never a hidden pet", async () => {
  const pet = await renderer(snapshot({ ready: true }), { windowsNative: true });
  pet.setHidden(true);
  pet.windowEvent("aichat:pet-hidden", {});
  remoteBack(pet);
  await settle();
  assert.deepEqual(pet.calls, []);
  pet.windowEvent("aichat:pet-shown", {});
  remoteBack(pet);
  await settle();
  assert.equal(pet.element("panel").hidden, true);
  assert.deepEqual(pet.calls, [{ name: "expand", args: { expanded: false, context: "persona:alice" } }]);
});

test("Windows TV collapses an empty editor without waiting for a pending draft update", async () => {
  const pet = await renderer(snapshot({ ready: true, draft: "old" }), { windowsNative: true });
  let acknowledge;
  pet.handle(name => name === "input" ? new Promise(resolve => { acknowledge = resolve; }) :
    snapshot({ ready: true, expanded: false }));
  pet.input("");
  await settle();
  remoteBack(pet);
  await settle();
  assert.equal(pet.element("panel").hidden, true);
  assert.deepEqual(pet.calls.map(c => c.name), ["input", "expand"]);
  acknowledge(snapshot({ ready: true, expanded: true }));
  await settle();
  assert.equal(pet.element("panel").hidden, true);
});

test("legacy non-native Back collapses the composer without discarding whitespace or a ready draft", async () => {
  for (const draft of ["", "  ", "···", "准备继续的草稿"]) {
    const pet = await renderer(snapshot({ ready: true, draft }));
    remoteBack(pet);
    await settle();
    assert.equal(pet.element("draft").value, draft);
    assert.equal(pet.element("panel").hidden, true);
    assert.deepEqual(pet.calls, [
      { name: "expand", args: { expanded: false, context: "persona:alice" } },
    ]);
    pet.publish({ expanded: true });
    assert.equal(pet.element("draft").value, draft);
  }
});

test("remote Back retains offline edits and leaves an already collapsed draft alone", async () => {
  const pet = await renderer();
  pet.input("本地草稿");
  remoteBack(pet);
  await settle();
  pet.publish({ draft: "旧草稿" });
  assert.equal(pet.element("draft").value, "本地草稿");
  assert.equal(pet.element("panel").hidden, true);
  assert.deepEqual(pet.calls.map(call => call.name), ["expand"]);
  remoteBack(pet);
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["expand"]);
  pet.publish({ expanded: true });
  assert.equal(pet.element("draft").value, "本地草稿");
});

test("Windows TV and Mac TV or Back clear then collapse during a pending write", async () => {
  for (const windowsNative of [true, false]) {
    const pet = await renderer(snapshot({ ready: true }), { windowsNative, macNative: !windowsNative });
    let acknowledge;
    pet.handle((name, args) => name === "input" && args.text
      ? new Promise(resolve => { acknowledge = resolve; }) : snapshot({ ready: true, expanded: true }));
    pet.input("新输入");
    await settle();
    remoteBack(pet);
    remoteBack(pet);
    await settle();
    assert.equal(pet.element("panel").hidden, true);
    assert.equal(pet.element("draft").value, "");
    assert.deepEqual(pet.calls.map(call => call.name), ["input", "expand"]);
    acknowledge(snapshot({ ready: true, expanded: true, draft: "新输入" }));
    await settle();
    assert.equal(pet.element("panel").hidden, true);
    assert.equal(pet.element("draft").value, "");
    assert.deepEqual(pet.calls.filter(c => c.name === "input").map(c => c.args.text),
      ["新输入", ""]);
  }
});

test("Back never applies queued presses to a different conversation", async () => {
  const pet = await renderer(snapshot({ ready: true, draft: "Alice" }));
  let acknowledge;
  pet.handle(() => new Promise(resolve => { acknowledge = resolve; }));
  remoteBack(pet);
  remoteBack(pet);
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["expand"]);
  pet.publish({ context: "persona:bob", draft: "Bob", expanded: true });
  acknowledge(snapshot({ ready: true, draft: "Alice", expanded: false }));
  remoteBack(pet, "persona:alice");
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["expand"]);
  assert.equal(pet.element("draft").value, "Bob");
  assert.equal(pet.element("panel").hidden, false);
});

test("remote Back leaves a collapsed pet visible while another action is pending", async () => {
  const pet = await renderer(snapshot({ ready: true, expanded: false, canCall: true }));
  let acknowledge;
  pet.handle(() => new Promise(resolve => { acknowledge = resolve; }));
  pet.element("call").click();
  await settle();
  remoteBack(pet);
  await settle();
  acknowledge(snapshot({ ready: true, expanded: true }));
  await settle();
  assert.equal(pet.element("panel").hidden, false);
  assert.deepEqual(pet.calls.map(call => call.name), ["call"]);
});

test("Back closes the editor and preserves the local draft after a failed input sync", async () => {
  const pet = await renderer(snapshot({ ready: true }));
  pet.handle(name => { if (name === "input") throw Error("同步失败"); });
  pet.input("未同步");
  await settle();
  remoteBack(pet);
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["input", "expand"]);
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("draft").value, "未同步");
});

test("remote Back closes a rich editor without changing its contents", async () => {
  const pet = await renderer(snapshot({ ready: true, draft: "保留", richDraft: true }));
  remoteBack(pet);
  await settle();
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("draft").value, "保留");
  assert.deepEqual(pet.calls.map(call => call.name), ["expand"]);
});

test("remote Back respects protected prompts and active dictation", async () => {
  for (const extra of [
    { exitPrompt: { id: "exit", personas: [] } },
    { permission: { id: "capture", client: "QA" } },
    { dictating: true },
  ]) {
    const pet = await renderer(snapshot({ ready: true, draft: "保留", ...extra }));
    remoteBack(pet);
    await settle();
    assert.deepEqual(pet.calls, []);
    assert.equal(pet.element("draft").value, "保留");
  }
});

function surfaceIds(pet) {
  assert.ok(pet.regionCalls.length, "visible surfaces must be reported without mouse movement");
  return pet.regionCalls.at(-1).regions.map(region => region.id).filter(id => id !== "pet").sort();
}

function remoteVoiceFocus(pet, detail) {
  let accepted = false;
  pet.windowEvent("aichat:remote-voice-focus", {
    cancelable: true, detail,
    preventDefault() { accepted = true; },
  });
  return accepted;
}

function remoteEdit(pet, press, action, text = "", context = "persona:alice") {
  let accepted = false;
  pet.windowEvent("aichat:remote-voice-edit", { detail: { press, context, action, text },
    preventDefault() { accepted = true; } });
  return accepted;
}

function remoteOK(pet, context = "persona:alice") {
  pet.windowEvent("aichat:remote-ok", { detail: { context } });
}

test("remote OK toggles the empty pet composer for each press and preserves whitespace", async () => {
  for (const draft of ["", "  \t　\n"]) {
    const pet = await renderer(snapshot({ ready: true, expanded: false, draft }));
    remoteOK(pet, "stale-context");
    assert.equal(pet.element("panel").hidden, true);
    for (const expanded of [true, false, true]) {
      remoteOK(pet);
      await settle();
      assert.equal(pet.element("panel").hidden, !expanded);
      assert.equal(pet.element("draft").value, draft);
    }
    assert.deepEqual(pet.calls, [true, false, true].map(expanded => ({
      name: "expand", args: { expanded, context: "persona:alice" },
    })));
  }
});

test("a busy or offline pet toggles its empty editor but leaves a nonempty draft alone", async () => {
  for (const state of [{ ready: false }, { ready: true, busy: true }]) {
    const pet = await renderer(snapshot({ ...state, expanded: false }));
    remoteOK(pet);
    await settle();
    assert.equal(pet.element("panel").hidden, false);
    pet.publish({ draft: "保留草稿" });
    remoteOK(pet);
    await settle();
    assert.equal(pet.element("panel").hidden, false);
    assert.equal(pet.element("draft").value, "保留草稿");
    assert.deepEqual(pet.calls.map(call => call.name), ["expand"]);
  }
});

test("call, dictation, read-only draft and modal states keep both empty and nonempty OK presses out of the editor", async () => {
  for (const draft of ["", "正在编辑"]) {
    for (const protectedState of [{ richDraft: true }, { dictating: true }, { voice: { active: true } },
      { remoteDialogue: { state: "listening" } }, { phoneState: "listening" },
      { permission: { id: "p" } }, { exitPrompt: { id: "e", personas: [] } }]) {
      const pet = await renderer(snapshot({ expanded: false, ready: true, draft, ...protectedState }));
      remoteOK(pet);
      await settle();
      assert.equal(pet.element("panel").hidden, true);
      assert.deepEqual(pet.calls, []);
    }
    const pet = await renderer(snapshot({ ready: true, expanded: false, draft }));
    pet.setHidden(true);
    remoteOK(pet);
    await settle();
    assert.deepEqual(pet.calls, []);
  }
});

test("pending narrated speech claims remote OK even when the editor is empty", async () => {
  const { pet } = await sharedPet();
  pet.publish({ expanded: false, busy: false, draft: "", petSpeech: sharedSpeech("waiting") });
  remoteOK(pet, "session:fixture");
  remoteOK(pet, "session:fixture");
  await settle();
  pet.publish({ busy: false, draft: "", petSpeech: sharedSpeech("paused") });
  remoteOK(pet, "session:fixture");
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["send", "pause-speech", "resume-speech"]);
  assert.equal(pet.element("panel").hidden, true);
});

test("physical remote OK submits a ready text draft and leaves a recording alone", async () => {
  const pet = await renderer(snapshot({ ready: true, expanded: false, draft: "ready" }));
  remoteOK(pet, "old-context");
  await settle();
  assert.deepEqual(pet.calls, []);
  remoteOK(pet);
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["send"]);

  const recording = await renderer(snapshot({ ready: true, draft: "before" }));
  assert.equal(remoteVoiceFocus(recording, 17), true);
  remoteOK(recording);
  await settle();
  assert.deepEqual(recording.calls, []);
});

test("remote OK sends a completed voice draft once without reopening the focused composer", async () => {
  const initial = snapshot({ ready: true, expanded: true, draft: "existing" });
  const pet = await renderer(initial);
  const draft = pet.element("draft");
  draft.focus();
  draft.selectionStart = 0;
  draft.selectionEnd = draft.value.length;
  draft.setRangeText = function (text, start, end) {
    this.value = this.value.slice(0, start) + text + this.value.slice(end);
  };
  const ok = () => pet.windowEvent("aichat:remote-ok", {
    detail: { context: initial.context, voiceDraftOnly: true },
  });
  ok();
  assert.equal(remoteVoiceFocus(pet, { press: 31, snapshot: initial, background: true }), true);
  assert.equal(pet.element("panel").classList.contains("remote-voice-open"), false);
  assert.equal(pet.focusedId(), "draft");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [0, 8]);
  assert.equal(remoteEdit(pet, 31, "insert", "voice transcript"), true);
  ok();
  assert.equal(pet.calls.some(call => call.name === "send"), false);
  assert.deepEqual(pet.calls.filter(call => call.name === "remote-voice-ok").map(call => call.args), [
    { context: initial.context, eligible: true },
  ]);
  pet.setHidden(true);
  pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
  pet.element("open").focus();
  pet.windowEvent("aichat:remote-ok", {
    detail: { context: initial.context, voiceDraftOnly: true, narrationOnly: true },
  });
  await settle();
  assert.equal(pet.calls.some(call => call.name === "send"), false);
  ok();
  ok();
  await settle();
  assert.deepEqual(pet.calls.filter(call => ["input", "send"].includes(call.name)), [
    { name: "input", args: { context: initial.context, text: "voice transcript" } },
    { name: "send", args: { context: initial.context } },
  ]);
  assert.deepEqual(pet.calls.filter(call => call.name === "remote-voice-ok").map(call => call.args), [
    { context: initial.context, eligible: true },
    { context: initial.context, eligible: false },
  ]);
});

test("hold auto-send submits the confirmed draft once when enabled, including an existing draft", async () => {
  for (const [draft, enabled, final, expected] of [["", true, true, 1], ["existing", true, true, 1], ["", false, true, 0], ["", true, false, 0]]) {
    const initial = snapshot({ ready: true, expanded: true, draft });
    const pet = await renderer(initial);
    const input = pet.element("draft");
    input.setRangeText = text => { input.value += text; };
    assert.equal(remoteVoiceFocus(pet, { press: 31, snapshot: initial, background: true, autoSendAfterHold: enabled }), true);
    assert.equal(remoteEdit(pet, 31, "insert", "voice transcript"), true);
    if (final) pet.windowEvent("aichat:remote-voice-auto-send", { detail: 31 });
    assert.equal(pet.calls.filter(call => call.name === "send").length, 0);
    pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
    pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
    await settle();
    assert.equal(pet.calls.filter(call => call.name === "send").length, expected);
  }
});

test("a pending draft acknowledgement cannot reopen the editor after a window switch", async () => {
  const initial = snapshot({ ready: true, expanded: true, hitRegionsEpoch: 4 });
  const pet = await renderer(initial);
  let acknowledge;
  pet.handle(name => name === "input" ? new Promise(resolve => { acknowledge = resolve; }) : null);
  pet.input("unfinished");
  await settle();
  pet.publish({ expanded: false, collapsedOnBlur: true, hitRegionsEpoch: 5 });
  acknowledge({ ...initial, draft: "unfinished" });
  await settle();
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("draft").value, "unfinished");
});

test("only focus-loss collapse lets an existing hold finish in the hidden draft", async () => {
  for (const collapsedOnBlur of [false, true]) {
    const initial = snapshot({ ready: true, expanded: true, draft: "existing" });
    const pet = await renderer(initial);
    const input = pet.element("draft");
    input.setRangeText = text => { input.value += text; };
    assert.equal(remoteVoiceFocus(pet, { press: 31, snapshot: initial, autoSendAfterHold: true }), true);
    pet.publish({ expanded: false, hitRegionsEpoch: 2, collapsedOnBlur });
    assert.equal(pet.element("panel").hidden, true);
    assert.equal(remoteEdit(pet, 31, "insert", " transcript"), collapsedOnBlur);
    pet.windowEvent("aichat:remote-voice-auto-send", { detail: 31 });
    pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
    await settle();
    assert.equal(pet.calls.filter(call => call.name === "send").length, Number(collapsedOnBlur));
  }
});

test("a changed pet draft remains editable after release with auto-send enabled", async () => {
  for (const when of ["before transcript", "after transcript"]) {
    const initial = snapshot({ ready: true, expanded: true, draft: "original" });
    const pet = await renderer(initial);
    const input = pet.element("draft");
    input.setRangeText = text => { input.value += text; };
    assert.equal(remoteVoiceFocus(pet, { press: 32, snapshot: initial, autoSendAfterHold: true }), true);
    const change = () => { input.value += " edit"; input.fire("input"); };
    if (when === "before transcript") change();
    assert.equal(remoteEdit(pet, 32, "insert", " transcript"), true);
    if (when === "after transcript") change();
    pet.windowEvent("aichat:remote-voice-auto-send", { detail: 32 });
    pet.windowEvent("aichat:remote-voice-end", { detail: 32 });
    await settle();
    assert.equal(pet.calls.filter(call => call.name === "send").length, 0, when);
    assert.match(input.value, /edit/);
  }
});

for (const source of ["pet", "main"]) {
  test(`auto-sent ${source} dictation switches the waiting line to its own speech`, async () => {
    const question = "Can you hear me?";
    const initial = sharedTurn({ expanded: true, draft: source === "main" ? question : "" });
    const pet = await renderer(initial);
    let sendCount = 0;
    pet.handle((name, args) => {
      if (name === "input") return { ...initial, draft: args.text };
      if (name === "send") return { ...initial, expanded: false, draft: "", sentRequestId: "pet-turn-" + ++sendCount };
      return null;
    });
    const mainSend = snapshot => {
      let accepted = false;
      pet.windowEvent("aichat:remote-voice-main-send", { detail: snapshot, preventDefault() { accepted = true; } });
      return accepted;
    };
    if (source === "pet") {
      const input = pet.element("draft");
      input.setRangeText = text => { input.value += text; };
      assert.equal(remoteVoiceFocus(pet, { press: 31, snapshot: initial, autoSendAfterHold: true }), true);
      assert.equal(remoteEdit(pet, 31, "insert", question, initial.context), true);
      pet.windowEvent("aichat:remote-voice-auto-send", { detail: 31 });
      pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
    } else {
      pet.setHidden(true); // Main WebView2 occludes the pet without an explicit hide.
      assert.equal(mainSend({ ...initial, context: "superseded chat" }), false);
      assert.equal(mainSend(initial), true);
      assert.equal(mainSend(initial), false);
    }
    await settle();
    assert.equal(sendCount, 1);
    const sent = pet.calls.find(call => call.name === "send");
    assert.equal(sent.args.expectedDraft, question);
    if (source === "main") assert.equal(sent.args.remoteVoiceHandoff, true);
    pet.publish({ expanded: false, draft: "", busy: true, petSpeech: sharedSpeech("waiting", "Buffered answer") });
    assert.equal(pet.element("thinking").hidden, false);
    assert.equal(pet.element("reply").hidden, true);
    pet.publish({ petSpeech: sharedSpeech("speaking", "Other conversation", "foreign") });
    assert.equal(pet.element("reply").hidden, true);
    pet.publish({ petSpeech: sharedSpeech("speaking", "Yes, I can.") });
    if (source === "main") pet.setHidden(false);
    assert.equal(pet.element("thinking").hidden, true);
    assert.equal(pet.element("reply").textContent, "Yes, I can.");
    assert.match(pet.element("reply").title, /暂停/);
    pet.publish({ petSpeech: sharedSpeech("paused", "Yes, I can.") });
    assert.equal(pet.element("reply").textContent, "暂停中");
    pet.publish({ ...finalPetReply("Yes, I can hear you."), petSpeech: sharedSpeech("speaking", "Yes, I can hear you.") });
    assert.equal(pet.element("send-label").textContent, "发送");
    assert.equal(pet.element("reply").textContent, "Yes, I can hear you.");
    const next = { ...initial, draft: "Next question" };
    pet.publish(next);
    assert.equal(mainSend(next), true, "a completed reply may still be playing");
    await settle();
    assert.equal(sendCount, 2);
    pet.publish({ ...next, draft: "", busy: false, reply: { requestId: "pet-turn-2", text: "Written answer" },
      petSpeech: sharedSpeech("unavailable", "", "pet-turn-2") });
    assert.equal(pet.element("thinking").hidden, true);
    assert.equal(pet.element("reply").textContent, "Written answer");
  });
}

test("a late send acknowledgement cannot restore the busy status after the matching final reply", async () => {
  const initial = sharedTurn({ draft: "Voice question" });
  const pet = await renderer(initial);
  let acknowledge;
  pet.handle(() => new Promise(resolve => { acknowledge = resolve; }));
  pet.windowEvent("aichat:remote-voice-main-send", { detail: initial, preventDefault() {} });
  await settle();
  pet.publish({ ...finalPetReply("Done"), petSpeech: sharedSpeech("ended", "Done") });
  acknowledge({ ...initial, draft: "", expanded: false, busy: true, sentRequestId: "pet-turn-1" });
  await settle();
  assert.equal(pet.element("send-label").textContent, "发送");
  assert.doesNotMatch(pet.element("status").textContent, /正在回复/);
  assert.equal(pet.element("bubble").hidden, true);
  assert.equal(pet.element("thinking").hidden, true);
});

test("a delayed startup snapshot cannot mark a published completed conversation busy again", async () => {
  let release;
  const startupState = new Promise(resolve => { release = resolve; });
  const pet = await renderer(snapshot(), { startupState });
  const done = petTurn({ expanded: false, draft: "", busy: false, reply: { text: "Done" } });
  pet.publish(done);
  release({ ...done, busy: true, reply: { thinking: true, text: "" } });
  await settle();
  assert.equal(pet.element("send-label").textContent, "发送");
  assert.doesNotMatch(pet.element("status").textContent, /正在回复/);
});

test("a confirmed offline hold synchronizes its unchanged draft once when the same conversation becomes ready", async () => {
  for (const outcome of ["ready", "edited", "host changed", "switched", "hidden", "write failed"]) {
    const initial = sharedTurn({ expanded: true, draft: "Hello ", ready: false });
    const pet = await renderer(initial);
    pet.element("draft").setRangeText = text => { pet.element("draft").value += text; };
    remoteVoiceFocus(pet, { press: 31, snapshot: initial, autoSendAfterHold: true });
    remoteEdit(pet, 31, "insert", "again", initial.context);
    assert.match(pet.element("status").textContent, /连接后点击发送/);
    pet.windowEvent("aichat:remote-voice-auto-send", { detail: 31 });
    pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
    assert.match(pet.element("status").textContent, /口述已保留，重新连接此会话后会自动发送/);
    assert.doesNotMatch(pet.element("status").textContent, /连接后点击发送/);
    await settle();
    const mutations = () => pet.calls.filter(call => ["input", "send"].includes(call.name));
    assert.deepEqual(mutations(), []);
    assert.equal(pet.element("draft").value, "Hello again");
    if (outcome === "edited") pet.input("hand edited");
    if (outcome === "hidden") pet.windowEvent("aichat:pet-hidden");
    if (outcome === "edited" || outcome === "hidden") {
      assert.match(pet.element("status").textContent, /连接后点击发送/);
      assert.doesNotMatch(pet.element("status").textContent, /后会自动发送/);
    }
    if (outcome === "write failed") pet.handle(() => { throw Error("connection lost"); });
    const ready = { ready: true, attention: "",
      ...(outcome === "switched" && { context: "session:other", draft: "Other chat" }),
      ...(outcome === "host changed" && { draft: "edited in AIChat" }) };
    pet.publish(ready);
    pet.publish(ready);
    await settle();
    pet.publish(ready);
    await settle();
    assert.deepEqual(mutations().map(call => call.name),
      outcome === "ready" ? ["input", "send"] : outcome === "write failed" ? ["input"] : [], outcome);
    if (outcome === "ready") assert.equal(mutations()[1].args.expectedDraft, "Hello again");
    if (outcome === "switched") assert.equal(pet.element("draft").value, "Other chat");
  }
});

test("reconnect submits previously confirmed text but never replays an uncertain online edit", async () => {
  for (const acknowledged of [true, false]) {
    const initial = petTurn({ expanded: true, draft: "" });
    const pet = await renderer(initial);
    const question = "Spoken while online";
    pet.handle((name, args) => {
      if (name === "input") {
        if (!acknowledged) throw Error("no acknowledgement");
        return { ...initial, draft: args.text };
      }
      if (name === "send") return { ...initial, expanded: false, draft: "", sentRequestId: "pet-turn-1" };
      return null;
    });
    pet.element("draft").setRangeText = text => { pet.element("draft").value += text; };
    remoteVoiceFocus(pet, { press: 31, snapshot: initial, autoSendAfterHold: true });
    remoteEdit(pet, 31, "insert", question, initial.context);
    await settle();
    pet.publish({ ready: false, draft: question });
    pet.windowEvent("aichat:remote-voice-auto-send", { detail: 31 });
    pet.windowEvent("aichat:remote-voice-end", { detail: 31 });
    assert.equal(pet.element("status").textContent.includes("后会自动发送"), acknowledged);
    await settle();
    pet.publish({ ready: true, draft: question });
    await settle();
    assert.deepEqual(pet.calls.filter(c => ["send", "input"].includes(c.name)).map(c => c.name),
      acknowledged ? ["input", "send"] : ["input"]);
  }
});

test("a visible background pet applies dictation to its draft selection and handles clear and submit", async () => {
  const initial = snapshot({ ready: true, draft: "one two three" });
  const pet = await renderer(initial);
  const draft = pet.element("draft");
  draft.setRangeText = function (text, start, end, mode) {
    assert.equal(mode, "end");
    this.value = this.value.slice(0, start) + text + this.value.slice(end);
    this.selectionStart = this.selectionEnd = start + text.length;
  };
  pet.element("open").focus();
  draft.selectionStart = 4;
  draft.selectionEnd = 7;
  assert.equal(remoteVoiceFocus(pet, { press: 11, snapshot: initial, background: true }), true);
  assert.equal(pet.focusedId(), "open");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [4, 7]);
  assert.equal(remoteEdit(pet, 11, "insert", "二"), true);
  await settle();
  assert.equal(draft.value, "one 二 three");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [5,5]);
  assert.equal(pet.focusedId(), "open");
  assert.deepEqual(pet.calls.at(-1), { name: "input", args: { context: "persona:alice", text: "one 二 three" } });
  assert.equal(remoteEdit(pet, 11, "clear"), true);
  await settle();
  assert.equal(draft.value, "");
  assert.equal(remoteEdit(pet, 11, "submit"), false);
  draft.selectionStart = draft.selectionEnd = 0;
  assert.equal(remoteEdit(pet, 11, "insert", "ready"), true);
  await settle();
  assert.equal(remoteEdit(pet, 11, "submit"), true);
  await settle();
  assert.deepEqual(pet.calls.slice(-2).map(call => call.name), ["input", "send"]);
  assert.equal(pet.calls.at(-2).args.text, "ready");
});

test("the pet narrates the reply to a Xiaomi remote voice submission", async t => {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"] });
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech });
  pet.handle(name => {
    assert.equal(name, "send");
    return petTurn({ expanded: false, draft: "", sentRequestId: "pet-turn-1" });
  });
  assert.equal(remoteVoiceFocus(pet, 11), true);
  assert.equal(remoteEdit(pet, 11, "submit", "", "session:fixture"), true);
  pet.windowEvent("aichat:remote-voice-end", { detail: 11 });
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "send").length, 1);
  pet.publish({ expanded: false, busy: true, draft: "", reply: { thinking: true } });
  assert.equal(speech.utterances.length, 0);
  pet.publish(finalPetReply("Remote reply"));
  await settle();
  assert.deepEqual(speech.utterances.map(utterance => utterance.text), ["Remote reply"]);
  speech.finish();
});

test("stale, hidden, or wrong-context remote edits preserve an existing pet draft", async () => {
  const pet = await renderer(snapshot({ ready: true, draft: "survives" }));
  assert.equal(remoteVoiceFocus(pet, 21), true);
  assert.equal(remoteVoiceFocus(pet, 22), true);
  for (const [press, context] of [[21, "persona:alice"], [22, "persona:bob"]]) {
    assert.equal(remoteEdit(pet, press, "clear", "", context), false);
  }
  pet.setHidden(true);
  assert.equal(remoteEdit(pet, 22, "clear"), false);
  pet.setHidden(false);
  pet.windowEvent("aichat:remote-voice-end", { detail: 22 });
  assert.equal(remoteEdit(pet, 22, "submit"), false);
  assert.equal(pet.element("draft").value, "survives");
  assert.deepEqual(pet.calls, []);
});

const remoteDialogueId = "97f4a4c8-63a0-4607-9bcd-142aeef952b4";
function physicalDialogue(pet, action, id = remoteDialogueId) {
  const detail = { action, id };
  pet.windowEvent(action === "interrupt" ? "aichat:remote-dialogue" : "aichat:remote-dialogue-live", { detail });
  return detail.status;
}

test("physical Record interrupts an older page's ongoing system narration before a new recording", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn(), { speech });
  await beginPetTurn(pet);
  const final = finalPetReply("First reply is being read.");
  pet.publish(final);
  await settle();
  assert.equal(speech.utterances.length, 1);
  physicalDialogue(pet, "interrupt");
  assert.equal(speech.actions.at(-1), "cancel");
  speech.finish();
  pet.publish(final);
  await settle();
  assert.equal(speech.utterances.length, 1);
});

test("the pet keeps the entire composer hidden during each phone phase, regardless of the saved panel state", async () => {
  for (const source of ["desktop", "remote", "voice"]) {
    const pet = await renderer(petTurn({ expanded: true }));
    const icon = pet.element("dialogue-icon");
    const phase = pet.element("dialogue-status");
    assert.equal(icon.hidden, true);
    assert.equal(phase.hidden, true);
    assert.equal(pet.element("panel").hidden, false);
    for (const state of ["starting", "listening", "thinking", "speaking", "paused", "discussing", "stopping"]) {
      const status = source === "desktop" ? { phoneState: state } :
        source === "remote" ? { remoteDialogue: { id: remoteDialogueId, state } } : { voice: { active: true, state } };
      pet.publish({ ...status, expanded: true, reply: { text: "Earlier reply" }, attention: "Speaking", compactVoice: true });
      assert.equal(pet.element("panel").hidden, true, source + ": " + state);
      assert.equal(pet.element("bubble").hidden, true);
      assert.equal(pet.element("dialogue-caption").hidden, true);
      const labels = { starting: "正在连接…", listening: "聆听中", thinking: "正在思考", speaking: "讲话中",
        paused: "暂停中", discussing: "学生讨论中…", stopping: "正在结束…" };
      assert.equal(phase.hidden, false, source + ": " + state);
      assert.equal(phase.textContent, labels[state]);
      assert.equal(pet.element("badge").hidden, true);
      assert.equal(icon.hidden, false);
      assert.match(icon["aria-label"], /挂断|结束通话/);
      await pet.flushLayout();
      assert.equal(surfaceIds(pet).includes("panel"), false);
    }
    for (const action of ["enter", "record", "exit"]) assert.equal(physicalDialogue(pet, action), undefined);
    pet.windowEvent("aichat:pet-hidden");
    pet.setHidden(true);
    assert.equal(icon.hidden, true);
    assert.equal(phase.hidden, true);
    pet.setHidden(false);
    assert.equal(icon.hidden, false);
    pet.publish({ phoneState: "", remoteDialogue: null, voice: { active: false } });
    assert.equal(icon.hidden, true);
    assert.equal(phase.hidden, true);
    assert.equal(pet.element("panel").hidden, false);
    assert.deepEqual(pet.calls, []);
    assert.deepEqual(pet.nativeCalls, []);
  }
  const html = fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8");
  assert.match(html, /<button\b[^>]*\bid="dialogue-icon"/);
});

test("both speakers' transcripts stay hidden while call status remains visible without touching the draft", async () => {
  const pet = await renderer(petTurn({ expanded: true, draft: "写到一半的草稿" }));
  const bubble = pet.element("dialogue-caption");
  const phase = pet.element("dialogue-status");
  const draft = pet.element("draft");
  draft.selectionStart = 1;
  draft.selectionEnd = 4;
  const update = (state, caption) => pet.publish({ remoteDialogue: { id: remoteDialogueId, state, caption } });

  update("listening", undefined);
  assert.equal(bubble.hidden, true);
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "聆听中");
  for (const text of ["屏幕", "屏幕上的 <公式> 是什么意思？"]) {
    update("listening", { role: "user", text });
    assert.equal(pet.element("panel").hidden, true);
    assert.equal(bubble.hidden, true);
    assert.equal(phase.hidden, false);
    assert.equal(phase.textContent, "聆听中");
    assert.equal(bubble.textContent, "");
    assert.equal(bubble.classList.contains("voice-input-preview"), false);
    assert.equal(draft.value, "写到一半的草稿");
  }
  update("listening", undefined);
  assert.equal(bubble.hidden, true);
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "聆听中");
  assert.equal(bubble.textContent, "");
  update("speaking", { role: "assistant", text: "我来讲解这个公式。" });
  assert.equal(bubble.hidden, true);
  assert.equal(bubble.textContent, "");
  assert.equal(phase.textContent, "讲话中");
  assert.equal(bubble.classList.contains("voice-input-preview"), false);
  assert.equal(phase.hidden, false);
  update("paused", { role: "assistant", text: "我来讲解这个公式。" });
  assert.equal(bubble.hidden, true);
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "暂停中");
  // A retained assistant transcript must not mask the fact that the mic is ready for the next turn.
  update("listening", { role: "assistant", text: "我来讲解这个公式。" });
  assert.equal(bubble.hidden, true);
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "聆听中");
  update("listening", undefined);
  assert.equal(bubble.hidden, true);
  assert.equal(bubble.textContent, "");
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "聆听中");
  pet.publish({ remoteDialogue: null });
  assert.equal(bubble.hidden, true);
  assert.equal(bubble.textContent, "");
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(phase.hidden, true);
  assert.equal(draft.value, "写到一半的草稿");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [1, 4]);
  await settle();
  assert.deepEqual(pet.calls, [], "voice previews must never issue an input or send command");
});

test("repeated live pause snapshots display the pause silently", async () => {
  const speech = speechBrowser();
  const pet = await renderer(petTurn({ expanded: false, draft: "" }), { speech });
  for (const state of ["speaking", "paused", "paused", "paused"]) {
    pet.publish({ remoteDialogue: { id: remoteDialogueId, state } });
  }
  assert.equal(pet.element("dialogue-status").textContent, "暂停中");
  assert.equal(speech.utterances.length, 0);
  pet.publish({ remoteDialogue: { id: remoteDialogueId, state: "speaking" } });
  assert.equal(pet.element("dialogue-status").textContent, "讲话中");
});

test("a manually started phone call shows only status for user and assistant transcripts", async () => {
  const pet = await renderer(petTurn({ expanded: true }));
  const bubble = pet.element("dialogue-caption");
  for (const role of ["user", "assistant"]) {
    const text = role === "user" ? "先讲第一段" : "我们从第一段开始。";
    pet.publish({ voice: { active: true }, phoneState: role === "user" ? "listening" : "speaking",
      phoneCaption: { role, text } });
    assert.equal(pet.element("panel").hidden, true);
    assert.equal(bubble.hidden, true);
    assert.equal(bubble.textContent, "");
    assert.equal(pet.element("dialogue-status").hidden, false);
    assert.equal(pet.element("dialogue-status").textContent, role === "user" ? "聆听中" : "讲话中");
    assert.equal(bubble.classList.contains("voice-input-preview"), false);
  }
  pet.publish({ phoneState: "", voice: { active: false }, phoneCaption: null });
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(bubble.hidden, true);
  assert.deepEqual(pet.calls, []);
});

test("muted calls, prompts, hidden windows and unknown phases never claim the microphone is listening", async () => {
  const pet = await renderer(petTurn({ expanded: false, phoneState: "listening", voice: { active: true, muted: true } }));
  const phase = pet.element("dialogue-status");
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "已静音");
  pet.publish({ voice: { active: true, muted: false } });
  assert.equal(phase.textContent, "聆听中");
  for (const prompt of [{ permission: { id: "p" } }, { exitPrompt: { id: "e", personas: [] } }]) {
    pet.publish(prompt);
    assert.equal(phase.hidden, true);
    pet.publish({ permission: null, exitPrompt: null });
    assert.equal(phase.hidden, false);
  }
  pet.setHidden(true);
  assert.equal(phase.hidden, true);
  pet.setHidden(false);
  assert.equal(phase.hidden, false);
  pet.publish({ phoneState: "future-phase" });
  assert.equal(phase.hidden, true);
  pet.publish({ phoneState: "", voice: { active: false } });
  assert.equal(phase.hidden, true);
  assert.deepEqual(pet.calls, []);
});

test("thinking remains the fallback while a current tool call has its own pet status", async () => {
  const pet = await renderer(petTurn({ expanded: true, phoneState: "thinking" }));
  const phase = pet.element("dialogue-status");
  assert.equal(phase.textContent, "正在思考");

  pet.publish({ phoneActivity: "tool", phoneCaption: { role: "user", text: "看一下我的屏幕" } });
  assert.equal(phase.hidden, false);
  assert.equal(phase.textContent, "正在工具调用，请稍后");
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("dialogue-caption").hidden, true);
  for (const prompt of [{ permission: { id: "permission" } }, { exitPrompt: { id: "exit", personas: [] } }]) {
    pet.publish(prompt);
    assert.equal(phase.hidden, true);
    pet.publish({ permission: null, exitPrompt: null });
    assert.equal(phase.hidden, false);
    assert.equal(phase.textContent, "正在工具调用，请稍后");
  }
  for (const phaseName of ["speaking", "listening", "stopping"]) {
    pet.publish({ phoneState: phaseName });
    assert.notEqual(phase.textContent, "正在工具调用，请稍后");
    if (phaseName === "speaking") assert.equal(phase.textContent, "讲话中");
  }
  for (const activity of [null, "unknown"]) {
    pet.publish({ phoneState: "thinking", phoneActivity: activity });
    assert.equal(phase.textContent, "正在思考");
  }
  pet.publish({ phoneState: "thinking", phoneActivity: "tool" });
  pet.setHidden(true);
  assert.equal(phase.hidden, true);
  pet.publish({ phoneState: "", voice: { active: false } });
  pet.setHidden(false);
  assert.equal(phase.hidden, true);
  assert.deepEqual(pet.calls, []);
});

test("subtitle updates leave the live region untouched until the call phase changes", async () => {
  const pet = await renderer(petTurn({ expanded: false, phoneState: "listening" }));
  const phase = pet.element("dialogue-status");
  let current = phase.textContent;
  const writes = [];
  Object.defineProperty(phase, "textContent", {
    get: () => current,
    set(value) { writes.push(value); current = value; },
  });
  for (const text of ["你好", "你好，帮我看看"]) {
    pet.publish({ phoneCaption: { role: "user", text } });
    assert.equal(pet.element("dialogue-caption").textContent, "");
    assert.equal(pet.element("dialogue-caption").hidden, true);
    assert.equal(phase.hidden, false);
  }
  assert.deepEqual(writes, []);
  pet.publish({ phoneState: "thinking", phoneCaption: null });
  assert.deepEqual(writes, ["正在思考"]);
  const html = fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8");
  const status = html.match(/<[^>]+\bid="dialogue-status"[^>]*>/)?.[0] || "";
  assert.match(status, /role="status"|aria-live="polite"|^<output\b/);
});

test("new pet snapshots and remote focus events cannot reopen the call's composer or carry captions across owners", async () => {
  const pet = await renderer(petTurn({ expanded: false }));
  const bubble = pet.element("dialogue-caption");
  const panel = pet.element("panel");
  const text = "这一页是讲什么的？";
  pet.publish({ remoteDialogue: { id: remoteDialogueId, state: "listening", caption: { role: "user", text } } });
  let press = 7;
  for (const expanded of [false, true, false]) {
    pet.publish({ expanded });
    assert.equal(remoteVoiceFocus(pet, ++press), false);
    assert.equal(panel.hidden, true);
    assert.equal(bubble.hidden, true);
    assert.equal(bubble.textContent, "");
  }
  for (const prompt of [{ permission: { id: "permission-1", client: "QA" } }, { exitPrompt: { id: "exit-1", personas: [] } }]) {
    pet.publish(prompt);
    assert.equal(bubble.hidden, true);
    assert.equal(panel.hidden, true);
    pet.publish({ permission: null, exitPrompt: null });
    assert.equal(bubble.hidden, true);
  }
  pet.publish({ context: "session:next", expanded: false, draft: "新对话草稿",
    remoteDialogue: { id: "new-call", state: "starting" } });
  assert.equal(bubble.hidden, true);
  assert.equal(bubble.textContent, "");
  pet.publish({ remoteDialogue: null });
  assert.equal(panel.hidden, true);
  assert.equal(pet.element("draft").value, "新对话草稿");
  await settle();
  assert.deepEqual(pet.calls, []);
});

test("the on-pet hang-up button ends its current call and safely opens older persona calls", async () => {
  for (const [state, expected] of [
    [{ remoteDialogue: { id: remoteDialogueId, state: "listening" } }, "hangup"],
    [{ compactVoice: true, voice: { active: true, state: "speaking" } }, "voice-stop"],
    [{ petStopOnlyCallVersion: 1, compactVoice: false, target: "persona", voice: { active: true, state: "speaking" } }, "call"],
    [{ compactVoice: false, target: "persona", voice: { active: true, state: "speaking" } }, "open"],
    [{ phoneState: "listening", ready: false }, "open"],
  ]) {
    const pet = await renderer(petTurn({ expanded: true, ...state }));
    const button = pet.element("dialogue-icon");
    assert.equal(pet.element("panel").hidden, true);
    assert.equal(button.hidden, false);
    assert.equal(button.disabled, false);
    let finish;
    pet.handle(() => new Promise(resolve => { finish = resolve; }));
    button.click();
    button.click();
    await settle();
    assert.deepEqual(pet.calls.map(call => call.name), [expected], "repeat clicks should issue one stop");
    if (expected === "hangup") assert.equal(pet.calls[0].args.dialogueId, remoteDialogueId);
    if (expected === "call") assert.equal(pet.calls[0].args.stopOnly, true);
    const idle = petTurn({ expanded: true, voice: { active: false }, remoteDialogue: null, phoneState: "" });
    pet.publish(idle);
    finish(idle);
    await settle();
    assert.equal(button.hidden, true);
    assert.equal(pet.element("panel").hidden, false);
    button.click();
    await settle();
    assert.deepEqual(pet.calls.map(call => call.name), [expected], "a stale click must never start a new call");
  }
});

test("an old hang-up acknowledgment cannot remove the next call's status or button", async () => {
  const first = { id: remoteDialogueId, state: "speaking" };
  const pet = await renderer(petTurn({ remoteDialogue: first }));
  const button = pet.element("dialogue-icon");
  let finish;
  pet.handle(() => new Promise(resolve => { finish = resolve; }));
  button.click();
  await settle();
  assert.equal(pet.calls[0].args.dialogueId, first.id);

  const next = { id: "c0f81140-8579-446d-b190-a483e7ef4613", state: "listening", caption: { role: "user", text: "新的通话" } };
  pet.publish({ remoteDialogue: next });
  finish(petTurn({ remoteDialogue: null }));
  await settle();
  assert.equal(button.hidden, false);
  assert.equal(button.disabled, false);
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("dialogue-caption").textContent, "");
  assert.equal(pet.element("dialogue-caption").hidden, true);
  assert.equal(pet.element("dialogue-status").hidden, false);
  assert.equal(pet.element("dialogue-status").textContent, "聆听中");
  assert.equal(pet.calls.length, 1);
});

test("phone start errors offer to open the desktop while the pet is collapsed", async () => {
  const pet = await renderer(petTurn({ expanded: false }));
  const button = pet.element("phone-error");
  pet.publish({ error: "Persona offline" });
  assert.equal(button.hidden, true);
  assert.equal(pet.element("bubble").hidden, true);
  pet.publish({ phoneError: "麦克风权限已拒绝" });
  assert.equal(button.hidden, false);
  assert.match(button.textContent, /麦克风权限已拒绝.*打开 AIChat/);
  assert.equal(pet.element("bubble").hidden, false);
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("draft").value, "A question");
  button.click();
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["open"]);
  pet.publish({ exitPrompt: { personas: [] } });
  assert.equal(pet.element("bubble").hidden, true);
  pet.publish({ exitPrompt: null, permission: { client: "fixture" } });
  assert.equal(pet.element("bubble").hidden, true);
  pet.publish({ permission: null, expanded: true });
  assert.equal(button.hidden, true);
  assert.match(pet.element("error").textContent, /麦克风权限已拒绝/);
  pet.publish({ expanded: false, phoneError: "" });
  assert.equal(pet.element("bubble").hidden, true);
});

test("a collapsed pet has no recording or call toolbar even when both features are available", async () => {
  const html = fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8");
  assert.doesNotMatch(html, /id="compact-(?:controls|record|call)"/);
  const pet = await renderer(petTurn({ expanded: false, compactVoice: true, canCall: true,
    classroomRecording: { enabled: false, phase: "idle" } }));
  const status = pet.element("compact-status");
  assert.equal(status.hidden, true);
  assert.deepEqual(surfaceIds(pet), []);
  pet.publish({ classroomRecording: { enabled: true, phase: "recording" } });
  assert.equal(status.hidden, false);
  assert.equal(status.textContent, "录音中");
  pet.publish({ classroomRecording: null, voice: { active: true, state: "listening" } });
  await pet.flushLayout();
  assert.deepEqual(surfaceIds(pet), []);
  assert.equal(pet.element("dialogue-icon").hidden, false);
  pet.publish({ expanded: true });
  assert.equal(status.hidden, true);
  assert.equal(pet.element("panel").hidden, true);
  pet.publish({ voice: { active: false } });
  assert.equal(pet.element("dialogue-icon").hidden, true);
  assert.equal(pet.element("panel").hidden, false);
  assert.deepEqual(pet.calls, []);
});

test("remote focus can open the current native conversation before its snapshot arrives", async () => {
  const old = snapshot({ context: "persona:previous", expanded: false, hitRegionsEpoch: 4 });
  const current = snapshot({ ready: true, draft: "当前草稿", hitRegionsEpoch: 5 });
  const pet = await renderer(old);
  assert.equal(remoteVoiceFocus(pet, { press: 1, snapshot: current }), true);
  assert.equal(pet.focusedId(), "draft");
  assert.equal(pet.element("draft").value, "当前草稿");
  assert.equal(remoteVoiceFocus(pet, { press: 2, snapshot: old }), false);
  pet.windowEvent("aichat:remote-voice-preview", { detail: { press: 1, text: "语音文字" } });
  assert.equal(pet.element("remote-voice-preview").textContent, "语音文字");
});

test("Windows remote input survives WebView occlusion until the native pet hides", async () => {
  const current = snapshot({ ready: true, draft: "草稿", hitRegionsEpoch: 3 });
  const pet = await renderer({ ...current, expanded: false });
  pet.element("pet").focus();
  assert.equal(remoteVoiceFocus(pet, { press: 1, snapshot: current, background: true }), true);
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(pet.focusedId(), "pet");
  pet.setHidden(true);
  pet.publish({ expanded: false, hitRegionsEpoch: 2 });
  assert.equal(remoteEdit(pet, 1, "clear"), true);
  pet.windowEvent("aichat:pet-hidden");
  assert.equal(remoteEdit(pet, 1, "clear"), false);
});

test("partial remote dictation previews replace one another without entering the pet draft", async () => {
  const pet = await renderer(snapshot({ ready: true, expanded: false, draft: "已有的草稿" }));
  const preview = pet.element("remote-voice-preview");
  const draft = pet.element("draft");
  const phase = (name, detail) => pet.windowEvent("aichat:remote-voice-" + name, { detail });
  const show = (press, text) => phase("preview", { press, text });
  show(30, "延迟回调");
  assert.equal(preview.hidden, true);
  const panel = pet.element("panel");
  let panelHidden = panel.hidden;
  assert.equal(panelHidden, true);
  Object.defineProperty(panel, "hidden", {
    get: () => panelHidden,
    set(hidden) {
      if (!hidden) assert.equal(panel.classList.contains("remote-voice-open"), true);
      panelHidden = hidden;
    },
  });
  assert.equal(remoteVoiceFocus(pet, {
    press: 31, snapshot: snapshot({ ready: true, expanded: true, draft: "已有的草稿" }),
  }), true);
  assert.equal(pet.element("panel").classList.contains("remote-voice-open"), true);
  assert.equal(pet.element("panel").hidden, false);
  assert.equal(pet.focusedId(), "draft");
  phase("recording", 31);
  draft.selectionStart = 1;
  draft.selectionEnd = 3;
  pet.element("open").focus();
  const first = "第一句话。";
  const second = first + "第二句话包含小于号 <示例>。";
  show(31, first);
  assert.equal(preview.hidden, false);
  assert.equal(preview.textContent, first);
  show(31, second);
  pet.publish({ attention: "普通界面更新" });
  show(30, "上一轮结果");
  assert.equal(preview.textContent, second);
  assert.equal(preview.hidden, false);
  assert.equal(draft.value, "已有的草稿");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [1, 3]);
  assert.equal(pet.focusedId(), "open");
  phase("transcribing", 31);
  phase("end", 31);
  show(31, "迟到的结果");
  assert.equal(preview.hidden, true);
  assert.equal(preview.textContent, "");
  assert.equal(remoteVoiceFocus(pet, 32), true);
  show(31, "上一轮结果");
  assert.equal(preview.hidden, true);
  show(32, "新的录音");
  phase("end", 31);
  assert.equal(preview.textContent, "新的录音");
  phase("end", 32);
  assert.equal(preview.hidden, true);
  assert.equal(draft.value, "已有的草稿");
  await settle();
  assert.deepEqual(pet.calls, []);
});

test("remote PTT opens and focuses the editable pet draft without changing its text or selection", async () => {
  for (const ready of [true, false]) {
    const pet = await renderer(snapshot({ expanded: false, ready, draft: "保留这段草稿" }));
    const draft = pet.element("draft");
    pet.element("pet").focus();
    draft.selectionStart = 2;
    draft.selectionEnd = 4;
    assert.equal(remoteVoiceFocus(pet), true, "confirm only after focus succeeds");
    assert.equal(pet.element("panel").hidden, false);
    assert.equal(pet.focusedId(), "draft");
    assert.equal(draft.value, "保留这段草稿");
    assert.deepEqual([draft.selectionStart, draft.selectionEnd], [2, 4]);
    await pet.flushLayout();
    assert.ok(surfaceIds(pet).includes("panel"), "expanded panel must accept pointer input");

    pet.element("open").focus();
    pet.publish({ expanded: true });
    assert.equal(pet.focusedId(), "open", "updates after the press must not reclaim focus");
    assert.deepEqual(pet.calls, [], "native PTT must not start webpage dictation, sync or send a draft");
  }
});

test("only the current remote hold can confirm the reopened Windows editor", async () => {
  const initial = snapshot({ ready: true, expanded: false, draft: "unfinished" });
  const pet = await renderer(initial, { windowsNative: true });
  const check = (press, context = initial.context) => {
    const detail = { press, context, ready: false };
    let bound = false;
    pet.windowEvent("aichat:remote-voice-focus-check", { detail, preventDefault() { bound = true; } });
    return { bound, ready: detail.ready };
  };
  const focus = press => remoteVoiceFocus(pet, { press, snapshot: { ...initial, expanded: true } });
  assert.equal(focus(1), true);
  assert.deepEqual(check(1), { bound: true, ready: true });
  pet.element("send").focus();
  assert.deepEqual(check(1), { bound: true, ready: false });
  assert.equal(pet.focusedId(), "send");
  assert.equal(focus(2), true);
  assert.deepEqual(check(1), { bound: false, ready: false });
  assert.deepEqual(check(2, "other"), { bound: false, ready: false });
  pet.publish({ expanded: false, collapsedOnBlur: true, hitRegionsEpoch: 2 });
  assert.deepEqual(check(2), { bound: false, ready: false });
  assert.equal(pet.element("panel").hidden, true);
  assert.equal(pet.element("draft").value, "unfinished");
});

test("a single tap opens the pet draft without entering recording", async () => {
  const initial = snapshot({ expanded: false, draft: "保留草稿" });
  const pet = await renderer(initial);
  assert.equal(remoteVoiceFocus(pet, { snapshot: { ...initial, expanded: true } }), true);
  assert.equal(pet.focusedId(), "draft");
  assert.equal(pet.element("panel").classList.contains("remote-recording"), false);
  assert.equal(pet.element("remote-voice-indicator").hidden, true);
  assert.equal(pet.element("draft").value, "保留草稿");
});

test("a confirmed PTT hold shows the recording state and clears it synchronously on release", async () => {
  const pet = await renderer(snapshot({ expanded: false, ready: false, draft: "已有的文字" }));
  const panel = pet.element("panel");
  const status = pet.element("remote-voice-indicator");
  const draft = pet.element("draft");
  assert.equal(panel.classList.contains("remote-recording"), false);
  assert.equal(status.hidden, true);
  assert.equal(remoteVoiceFocus(pet, 17), true);
  assert.equal(panel.classList.contains("remote-recording"), true);
  assert.equal(status.hidden, false);
  assert.match(pet.element("remote-voice-label").textContent, /正在准备麦克风/);
  pet.windowEvent("aichat:remote-voice-recording", { detail: 17 });
  assert.equal(status.hidden, false);
  assert.match(pet.element("remote-voice-label").textContent, /录音中/);

  pet.input("已有的文字加上未同步编辑");
  draft.selectionStart = 2;
  draft.selectionEnd = 5;
  pet.element("open").focus();
  pet.publish({ expanded: true, attention: "普通状态刷新" });
  assert.equal(panel.classList.contains("remote-recording"), true);
  assert.equal(status.hidden, false);
  assert.equal(pet.focusedId(), "open");
  pet.windowEvent("aichat:remote-voice-end", { detail: 17 });
  assert.equal(panel.classList.contains("remote-recording"), false);
  assert.equal(status.hidden, true);
  assert.equal(panel.hidden, false);
  assert.equal(draft.disabled, false);
  assert.equal(draft.value, "已有的文字加上未同步编辑");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [2, 5]);
  assert.equal(pet.focusedId(), "open");
  await settle();
  assert.deepEqual(pet.calls, []);
});

test("the visible pet shows remote setup, preserves an empty-press notice, and isolates the next press", async t => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let phase = "connecting";
  let reads = 0;
  const pet = await renderer(snapshot({ expanded: false, draft: "已有草稿" }), {
    readiness: () => { reads++; return phase; },
  });
  assert.equal(reads, 0);
  pet.publish({ expanded: true });
  await settle();
  const device = pet.element("remote-voice-indicator");
  assert.equal(device.dataset.icon, "link");
  assert.match(pet.element("remote-voice-label").textContent, /连接遥控器/);
  assert.equal(pet.element("panel").classList.contains("remote-voice-station"), false,
    "background Bluetooth setup must preserve the normal composer");
  assert.match(pet.element("target").title, /我的分身/);
  assert.ok(pet.element("call").title, "a disabled call must still explain its prerequisite");
  const originalFocus = pet.focusedId();
  phase = "ready";
  t.mock.timers.tick(1000);
  await settle();
  assert.equal(device.hidden, false);
  assert.equal(device.dataset.icon, "ready");
  assert.match(pet.element("remote-voice-label").textContent, /遥控器已就绪/);
  pet.advanceClock(3200);
  t.mock.timers.tick(3200);
  await settle();
  assert.equal(device.hidden, true);
  assert.equal(pet.focusedId(), originalFocus);
  assert.equal(remoteVoiceFocus(pet, 1), true);
  assert.equal(device.dataset.icon, "prepare");
  assert.equal(pet.element("panel").classList.contains("remote-voice-station"), true);
  pet.windowEvent("aichat:remote-voice-no-audio", { detail: 1 });
  pet.windowEvent("aichat:remote-voice-end", { detail: 1 });
  assert.equal(device.dataset.icon, "retry");
  assert.match(pet.element("remote-voice-label").textContent, /这次未能录入语音/);
  assert.equal(device.hidden, false);
  assert.equal(remoteVoiceFocus(pet, 2), true);
  assert.equal(device.dataset.icon, "prepare");
  pet.windowEvent("aichat:remote-voice-no-audio", { detail: 1 });
  t.mock.timers.tick(3000);
  await settle();
  assert.equal(device.hidden, false);
  assert.equal(device.dataset.icon, "prepare");
  pet.windowEvent("aichat:remote-voice-recording", { detail: 2 });
  assert.equal(device.dataset.icon, "record");
  assert.equal(pet.element("draft").value, "已有草稿");
  pet.setHidden(true);
  const beforeHidden = reads;
  t.mock.timers.tick(3000);
  await settle();
  assert.equal(reads, beforeHidden);
  assert.deepEqual(pet.calls, []);
});

test("pet dialog buttons hide the pet temporarily, open AIChat, or close only the dialog", async () => {
  const html = fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8");
  const header = html.match(/<section id="panel"[^>]*>\s*<header>([\s\S]*?)<\/header>/)?.[1] || "";
  const buttons = [...header.matchAll(/<button\b([^>]+)>/g)].map(([, attrs]) => {
    assert.match(attrs, /aria-label="[^"]+"/);
    return attrs.match(/\bid="([^"]+)"/)?.[1];
  });
  assert.deepEqual(buttons, ["minimize", "open", "collapse"]);

  for (const [id, command] of [
    ["minimize", { name: "hide-temporarily", args: { context: "persona:alice", expanded: true } }],
    ["open", { name: "open", args: {} }],
    ["collapse", { name: "expand", args: { expanded: false } }],
  ]) {
    const pet = await renderer(snapshot({ ready: false }));
    pet.input("Unsent draft");
    await pet.element(id).click();
    await settle();
    assert.deepEqual(pet.calls, [command], id);
    assert.equal(pet.element("draft").value, "Unsent draft", id);
    if (id === "collapse") {
      assert.equal(pet.element("panel").hidden, true);
      assert.equal(pet.element("pet").hidden, false);
      pet.element("pet").fire("click", { detail: 0 });
      await settle();
      assert.equal(pet.element("panel").hidden, false);
      assert.equal(pet.element("draft").value, "Unsent draft");
    }
  }
});

test("minimizing the pet reaches the host while its draft edit is awaiting acknowledgement", async () => {
  const pet = await renderer(snapshot({ ready: true }));
  let acknowledge;
  pet.handle((name, args) => {
    if (name === "input") return new Promise(resolve => {
      acknowledge = () => resolve(snapshot({ ready: true, draft: args.text }));
    });
    return {};
  });

  pet.input("Still typing");
  await settle();
  assert.equal(typeof acknowledge, "function");
  pet.element("minimize").click();
  await settle();
  const expected = [
    { name: "input", args: { text: "Still typing", context: "persona:alice" } },
    { name: "hide-temporarily", args: { expanded: true, context: "persona:alice" } },
  ];
  assert.deepEqual(pet.calls, expected);
  assert.equal(pet.element("draft").value, "Still typing");

  acknowledge();
  await settle();
  assert.deepEqual(pet.calls, expected);
  assert.equal(pet.element("draft").value, "Still typing");
});

test("the pet header displays page context without offering to change it", async () => {
  const html = fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8");
  assert.match(html, /<div id="target" role="group" aria-labelledby="target-title">/);
  const pet = await renderer(snapshot({ canSwitchTarget: true, target: "session", title: "Lesson", skill: "Teacher" }));
  const header = pet.element("target");
  assert.equal(pet.element("target-title").textContent, "会话 · Lesson");
  assert.match(header["aria-description"], /Teacher/);
  assert.doesNotMatch(header.title, /切换|⇄/);
  await header.click();
  pet.publish({ context: "legacy-persona", target: "persona", title: "Tutor" });
  assert.equal(pet.element("target-title").textContent, "Tutor");
  await header.click();
  assert.deepEqual(pet.calls, []);
});

test("live voice switches the target to its persona or session icon, keeping the target metadata accessible", async () => {
  for (const kind of ["persona", "session"]) {
    const pet = await renderer(snapshot({
      expanded: true, ready: true, target: kind, title: "测试会话", folder: "/work/项目",
      skill: "写作", draft: "保留草稿",
    }));
    const target = pet.element("target");
    const hint = target.title;
    assert.match(hint, /测试会话/);
    assert.match(hint, /项目/);
    assert.equal(target.dataset.kind, kind);
    assert.equal(remoteVoiceFocus(pet, 3), true);
    assert.equal(target.title, "");
    assert.equal(target["aria-description"], hint);
    assert.equal(pet.element("panel").classList.contains("remote-voice-station"), true);
    pet.publish({ title: "新标题" });
    assert.equal(target.title, "");
    assert.match(target["aria-description"], /新标题/);
    assert.equal(pet.element("draft").value, "保留草稿");
    pet.windowEvent("aichat:remote-voice-end", { detail: 3 });
    assert.match(target.title, /新标题/);
    assert.equal(pet.element("panel").classList.contains("remote-voice-station"), false);
  }
});

test("only the released press shows recognition dots and leaves the draft and focus intact", async () => {
  const pet = await renderer(snapshot({ expanded: false, draft: "已有草稿" }));
  const icon = pet.element("remote-voice-indicator");
  const panel = pet.element("panel");
  const draft = pet.element("draft");
  const phase = (name, detail) => pet.windowEvent("aichat:remote-voice-" + name, { detail });
  assert.equal(icon.hidden, true);
  assert.equal(remoteVoiceFocus(pet, 18), true);
  phase("recording", 18);
  phase("transcribing", 17);
  assert.equal(icon.dataset.icon, "record");
  assert.equal(panel.classList.contains("remote-recording"), true);

  pet.input("已有草稿继续编辑");
  draft.selectionStart = 1;
  draft.selectionEnd = 3;
  pet.element("open").focus();
  phase("transcribing", 18);
  phase("recording", 18); // A late notification must not restore the red recording cue.
  assert.equal(panel.classList.contains("remote-recording"), false);
  assert.equal(icon.dataset.icon, "transcribe");
  phase("end", 17);
  assert.equal(icon.dataset.icon, "transcribe");
  assert.equal(pet.focusedId(), "open");
  assert.equal(draft.value, "已有草稿继续编辑");
  assert.deepEqual([draft.selectionStart, draft.selectionEnd], [1, 3]);
  phase("end", 18);
  phase("transcribing", 18);
  assert.equal(icon.hidden, true);
  assert.deepEqual(pet.calls, []);

  remoteVoiceFocus(pet, 19);
  phase("transcribing", 19);
  remoteVoiceFocus(pet, 20);
  phase("end", 19);
  assert.equal(icon.dataset.icon, "prepare");
  assert.equal(panel.classList.contains("remote-recording"), true);
});

test("late PTT releases cannot clear a newer press and a focus-only event does not start recording", async () => {
  const pet = await renderer(snapshot({ expanded: false }));
  const status = pet.element("remote-voice-indicator");
  assert.equal(remoteVoiceFocus(pet), true);
  assert.equal(status.hidden, true);
  assert.equal(remoteVoiceFocus(pet, 21), true);
  pet.windowEvent("aichat:remote-voice-end", { detail: 21 });
  assert.equal(remoteVoiceFocus(pet, 22), true);
  pet.windowEvent("aichat:remote-voice-end", { detail: 21 });
  pet.windowEvent("aichat:remote-voice-recording", { detail: 21 });
  assert.equal(remoteVoiceFocus(pet, 21), false);
  assert.match(pet.element("remote-voice-label").textContent, /正在准备麦克风/);
  assert.equal(status.hidden, false);
  assert.equal(pet.element("panel").classList.contains("remote-recording"), true);
  pet.windowEvent("aichat:remote-voice-recording", { detail: 22 });
  assert.match(pet.element("remote-voice-label").textContent, /录音中/);
  pet.windowEvent("aichat:remote-voice-end", { detail: 22 });
  pet.windowEvent("aichat:remote-voice-recording", { detail: 22 });
  assert.equal(remoteVoiceFocus(pet, 22), false);
  assert.equal(status.hidden, true);
  pet.windowEvent("aichat:remote-voice-end", { detail: 23 });
  assert.equal(remoteVoiceFocus(pet, 23), false, "release can arrive ahead of a delayed press");
  assert.equal(status.hidden, true);
});

test("remote PTT declines before pet initialization and in modal or read-only states", async () => {
  for (const initial of [
    null,
    snapshot({ expanded: false, exitPrompt: { id: "exit", personas: [] } }),
    snapshot({ expanded: false, permission: { id: "capture", client: "QA" } }),
    snapshot({ expanded: false, richDraft: true }),
    snapshot({ expanded: false, dictating: true }),
  ]) {
    const pet = await renderer(initial);
    const focus = pet.focusedId();
    assert.equal(remoteVoiceFocus(pet, 8), false);
    pet.windowEvent("aichat:remote-voice-recording", { detail: 8 });
    assert.equal(pet.element("panel").classList.contains("remote-recording"), false);
    assert.equal(pet.element("remote-voice-indicator").hidden, true);
    assert.equal(pet.focusedId(), focus);
    assert.equal(pet.element("panel").hidden, true);
    assert.deepEqual(pet.calls, []);
  }
});

test("remote PTT declines if the pet webview cannot focus the draft", async () => {
  const pet = await renderer(snapshot({ expanded: true }));
  pet.element("open").focus();
  pet.element("draft").focus = () => {};
  assert.equal(remoteVoiceFocus(pet), false);
  assert.equal(pet.focusedId(), "open");
  assert.deepEqual(pet.calls, []);
});

test("visible hit regions are published without mouse movement or focus changes", async () => {
  const pet = await renderer();
  assert.deepEqual(surfaceIds(pet), ["panel"]);
  const panel = pet.regionCalls.at(-1).regions.find(region => region.id === "panel");
  assert.deepEqual(panel, { id: "panel", left: 560, top: 430, width: 348, height: 190 });
  pet.windowEvent("blur");
  await pet.flushLayout();
  assert.deepEqual(surfaceIds(pet), ["panel"], "blur must not discard regions needed by the native cursor probe");
  assert.equal(pet.focusedId(), undefined, "geometry reporting must not focus the pet or its composer");
  pet.documentEvent("mousemove", { target: pet.element("draft") });
  pet.documentEvent("mousemove", { target: pet.element("stack") });
  assert.deepEqual(pet.calls, [], "hit testing must not depend on forwarded DOM mousemove commands");
});

test("hit regions follow the visible UI surfaces and exclude transparent stack gaps", async () => {
  const pet = await renderer();
  const transitions = [
    [{ expanded: false, reply: { text: "回复内容" } }, ["bubble"]],
    [{ reply: null, compactVoice: true }, []],
    [{ exitPrompt: { id: "exit-1", personas: [] } }, ["exit-bubble"]],
    [{ permission: { id: "permission-1", client: "QA" } }, ["permission-bubble"]],
    [{ exitPrompt: null, permission: null, expanded: true }, ["panel"]],
    [{ expanded: false, compactVoice: false }, []],
  ];
  for (const [state, expected] of transitions) {
    pet.publish(state);
    await pet.flushLayout();
    assert.deepEqual(surfaceIds(pet), expected);
    assert.ok(pet.regionCalls.at(-1).regions.every(region => region.id !== "stack"));
  }
});

test("layout reports are batched and deduplicated across resize, observations and animations", async () => {
  const pet = await renderer(snapshot({ petLeft: 800, petTop: 650, petPixels: 112 }));
  assert.deepEqual(surfaceIds(pet), ["panel"]);
  const count = pet.regionCalls.length;
  pet.setRect("panel", { left: 120, top: 55, width: 300, height: 190 });
  pet.resizeObserved();
  pet.resizeObserved();
  pet.windowEvent("resize");
  pet.documentEvent("animationend", { target: pet.element("panel") });
  assert.equal(pet.regionCalls.length, count, "measurement should wait for the animation frame");
  await pet.flushLayout();
  assert.equal(pet.regionCalls.length, count + 1);
  assert.deepEqual(pet.regionCalls.at(-1).regions.find(region => region.id === "panel"), {
    id: "panel", left: 120, top: 55, width: 300, height: 190,
  });
  pet.publish({ attention: "状态变化但布局未变" });
  pet.resizeObserved();
  pet.windowEvent("resize");
  pet.documentEvent("animationend", { target: pet.element("panel") });
  await pet.flushLayout();
  assert.equal(pet.regionCalls.length, count + 1, "unchanged geometry must not create repeated IPC reports");

  pet.setRect("panel", { width: 320 });
  pet.resizeObserved();
  await pet.flushLayout();
  assert.equal(pet.regionCalls.at(-1).regions.find(region => region.id === "panel").width, 320);
  pet.setRect("panel", { top: 80 });
  pet.documentEvent("animationend", { target: pet.element("panel") });
  await pet.flushLayout();
  assert.equal(pet.regionCalls.at(-1).regions.find(region => region.id === "panel").top, 80);

  pet.setRect("panel", { left: 400, top: 180 });
  pet.setRect("pet", { left: 600, top: 440, width: 224, height: 240 });
  pet.publish({ petLeft: 600, petTop: 440, petPixels: 224 });
  await pet.flushLayout();
  assert.deepEqual(pet.regionCalls.at(-1).regions.find(region => region.id === "panel"), {
    id: "panel", left: 400, top: 180, width: 320, height: 190,
  }, "a native drag or scale snapshot must refresh the measured surfaces");
});

test("invalid and empty rectangles cannot become native hit targets", async () => {
  const pet = await renderer();
  assert.deepEqual(surfaceIds(pet), ["panel"]);
  for (const rect of [
    { left: 10, top: 20, width: 0, height: 100 },
    { left: Number.NaN, top: 20, width: 100, height: 100 },
    { left: 10, top: Number.POSITIVE_INFINITY, width: 100, height: 100 },
    { left: 10, top: 20, width: 100, height: -1 },
  ]) {
    pet.setRect("panel", rect);
    pet.resizeObserved();
    await pet.flushLayout();
    assert.deepEqual(surfaceIds(pet), []);
  }
});

test("a new native hit-region epoch republishes unchanged geometry", async () => {
  const pet = await renderer(snapshot({ hitRegionsEpoch: 1 }));
  assert.deepEqual(surfaceIds(pet), ["panel"]);
  const before = pet.regionCalls.at(-1);
  const count = pet.regionCalls.length;
  assert.equal(before.epoch, 1);

  pet.publish({ hitRegionsEpoch: 2 });
  await pet.flushLayout();
  assert.equal(pet.regionCalls.length, count + 1,
    "native invalidation must restore regions even when every rectangle stays unchanged");
  assert.equal(pet.regionCalls.at(-1).epoch, 2);
  assert.deepEqual(pet.regionCalls.at(-1).regions, before.regions);

  pet.publish({ hitRegionsEpoch: 2, attention: "仅消息状态变化" });
  pet.resizeObserved();
  await pet.flushLayout();
  assert.equal(pet.regionCalls.length, count + 1, "the same epoch and geometry should still deduplicate");
});

test("only a primary press beginning on visible UI holds interaction until release or cancel", async () => {
  const pet = await renderer();
  pet.documentEvent("pointerdown", { button: 0, pointerId: 1, target: pet.element("draft") });
  pet.documentEvent("pointerup", { button: 0, pointerId: 1, target: pet.element("stack") });
  assert.deepEqual(pet.pointerHolds, [{ active: true }, { active: false }]);

  pet.documentEvent("pointerdown", { button: 0, pointerId: 2, target: pet.element("stack") });
  pet.documentEvent("pointerup", { button: 0, pointerId: 2, target: pet.element("stack") });
  pet.documentEvent("pointerdown", { button: 2, pointerId: 3, target: pet.element("draft") });
  pet.documentEvent("pointerup", { button: 2, pointerId: 3, target: pet.element("draft") });
  assert.ok(pet.pointerHolds.slice(2).every(hold => hold.active === false),
    "background and secondary clicks must not retain the whole canvas");

  pet.documentEvent("pointerdown", { button: 0, pointerId: 4, target: pet.element("draft") });
  pet.documentEvent("pointercancel", { pointerId: 4, target: pet.element("stack") });
  assert.deepEqual(pet.pointerHolds.slice(-2), [{ active: true }, { active: false }]);

  pet.documentEvent("pointerdown", { button: 0, pointerId: 5, target: pet.element("draft") });
  pet.windowEvent("blur");
  assert.deepEqual(pet.pointerHolds.slice(-2), [{ active: true }, { active: false }]);
});

const dragState = (extra = {}) => snapshot({ ready: true, petLeft: 800, petTop: 650, ...extra });
function pointer(pet, type, id, x = 100, y = 100, extra = {}) {
  pet.element("pet").fire(type, { button: 0, pointerId: id, screenX: x, screenY: y, ...extra });
}

test("pet drag preserves the four-pixel threshold and click, double-click and menu actions", async () => {
  const pet = await renderer(dragState());
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 104, 100);
  await pet.flushFrame();
  assert.equal(pet.calls.some(call => call.name === "drag"), false);
  pointer(pet, "pointerup", 1, 104, 100);
  pet.element("pet").fire("click", { detail: 1 });
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "expand").length, 1);
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointerup", 1);
  pet.element("pet").fire("click", { detail: 2 });
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "open").length, 1);
  let prevented = 0;
  pet.element("pet").fire("contextmenu", { preventDefault() { prevented++; } });
  await settle();
  assert.equal(prevented, 1);
  assert.equal(pet.calls.at(-1).name, "menu");
});

for (const [label, button, ctrlKey] of [["secondary click", 2, false], ["Control-click", 0, true]]) {
  test(`pet ${label} opens only its menu without beginning a drag or opening chat`, async () => {
    const pet = await renderer(dragState({ draft: "保留的草稿", dictating: true }));
    let prevented = 0, stopped = 0;
    pointer(pet, "pointerdown", 10, 100, 100, { button, ctrlKey });
    pointer(pet, "pointerup", 10, 100, 100, { button, ctrlKey });
    pet.element("pet").fire("click", { detail: 1, button, ctrlKey });
    pet.element("pet").fire("contextmenu", {
      button, ctrlKey,
      preventDefault() { prevented++; },
      stopPropagation() { stopped++; },
    });
    await settle();
    assert.equal(prevented, 1);
    assert.equal(stopped, 1, "native menu owns this context request");
    assert.deepEqual(pet.calls, [{ name: "menu", args: {} }]);
    assert.deepEqual(pet.captures, []);
    assert.equal(pet.bodyHasClass("dragging"), false);
    assert.equal(pet.element("draft").value, "保留的草稿");
    assert.equal(pet.element("dictation-label").textContent, "停止输入");
  });
}

test("pet menu failures stay visible and an explicit successful retry clears them", async () => {
  const pet = await renderer(dragState({ draft: "菜单失败也保留草稿" }));
  let attempts = 0;
  pet.handle(name => {
    assert.equal(name, "menu");
    if (++attempts === 1) throw Error("右键菜单暂时不可用，请重试");
    return dragState({ draft: "菜单失败也保留草稿" });
  });
  pet.element("pet").fire("contextmenu");
  await settle();
  assert.match(pet.element("error").textContent, /右键菜单暂时不可用/);
  pet.publish({ draft: "菜单失败也保留草稿" });
  await settle();
  assert.equal(attempts, 1, "refresh cannot replay a menu request");
  assert.match(pet.element("error").textContent, /右键菜单暂时不可用/);
  pet.element("pet").fire("contextmenu");
  await settle();
  assert.equal(attempts, 2);
  assert.equal(pet.element("error").textContent, "");
  assert.equal(pet.element("draft").value, "菜单失败也保留草稿");
  assert.deepEqual(pet.calls, [{ name: "menu", args: {} }, { name: "menu", args: {} }]);
});

test("opening the pet context menu preserves the next ordinary left click", async () => {
  const pet = await renderer(dragState());
  pet.element("pet").fire("contextmenu");
  await settle();
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointerup", 1);
  pet.element("pet").fire("click", { detail: 1, button: 0 });
  await settle();
  assert.deepEqual(pet.calls.map(call => call.name), ["menu", "drag-start", "drag-end", "expand"]);
  assert.equal(pet.bodyHasClass("dragging"), false);
});

test("synthetic pointerup during a cross-monitor drag does not end native tracking or open chat", async () => {
  const pet = await renderer(dragState());
  let drags = 0;
  pet.handle(name => name === "drag" ? dragState({ dragging: ++drags < 2, petLeft: 100, petTop: 150 }) : dragState());
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 105, 100);
  await pet.flushFrame();
  assert.deepEqual(pet.releasedCaptures, [1]);
  pointer(pet, "pointerup", 1, 105, 100);
  pet.element("pet").fire("click", { detail: 1 });
  await pet.flushFrame();
  assert.equal(drags, 2);
  assert.equal(pet.calls.some(call => ["drag-end", "expand", "open"].includes(call.name)), false);
  assert.equal(pet.element("pet").style.transform, "translate3d(100px, 150px, 0)");
});

for (const rejected of [false, true]) {
  test(`a prior pet drag's late ${rejected ? "error" : "completion"} cannot move or end a new drag`, async () => {
    const pet = await renderer(dragState()), requests = [];
    pet.handle(name => name === "drag" ? new Promise((resolve, reject) => requests.push({ resolve, reject })) : dragState());
    pointer(pet, "pointerdown", 1);
    pointer(pet, "pointermove", 1, 110, 100);
    await pet.flushFrame();
    assert.equal(requests.length, 1);
    pointer(pet, "pointerdown", 2, 200, 200);
    pointer(pet, "pointermove", 2, 210, 200);
    await pet.flushFrame();
    assert.equal(requests.length, 2);
    if (rejected) requests[0].reject(Error("late old window move"));
    else requests[0].resolve(dragState({ dragging: false, petLeft: 333, petTop: 444 }));
    await settle();
    assert.equal(pet.element("pet").style.transform, "translate3d(800px, 650px, 0)");
    await pet.flushFrame();
    assert.equal(requests.length, 2, "a stale error must not schedule an extra tracker for the new pointer");
    requests[1].resolve(dragState({ dragging: true, petLeft: 600, petTop: 500 }));
    await settle();
    assert.equal(pet.element("pet").style.transform, "translate3d(600px, 500px, 0)");
    pointer(pet, "pointermove", 2, 230, 210);
    await pet.flushFrame();
    assert.equal(requests.length, 3, "the new drag must keep following its pointer");
    requests[2].resolve(dragState({ dragging: false, petLeft: 620, petTop: 510 }));
    await settle();
  });
}

test("a released old press cannot end a new native drag when its startup acknowledgement arrives late", async () => {
  const pet = await renderer(dragState());
  let firstStart, starts = 0;
  pet.handle(name => name === "drag-start" && ++starts === 1 ? new Promise(resolve => { firstStart = resolve; }) : dragState());
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointerup", 1);
  pointer(pet, "pointerdown", 2, 200, 200);
  await settle();
  firstStart(dragState());
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "drag-end").length, 0);
  pointer(pet, "pointerup", 2, 200, 200);
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "drag-end").length, 1);
});

test("native drag-end broadcasts release the matching renderer tracker while its RPC remains pending", async () => {
  const pet = await renderer(dragState());
  let resolveDrag;
  pet.handle(name => name === "drag" ? new Promise(resolve => { resolveDrag = resolve; }) : dragState());
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 110, 100);
  await pet.flushFrame();
  assert.equal(pet.calls.filter(call => call.name === "drag").length, 1);
  pet.publish({ dragging: false, petLeft: 300, petTop: 250 });
  await pet.flushFrame();
  assert.equal(pet.element("pet").style.transform, "translate3d(300px, 250px, 0)");
  resolveDrag(dragState({ dragging: true, petLeft: 50, petTop: 60 }));
  await settle();
  await pet.flushFrame();
  assert.equal(pet.element("pet").style.transform, "translate3d(300px, 250px, 0)", "the pending RPC cannot rewind a completed native move");
  assert.equal(pet.calls.filter(call => call.name === "drag").length, 1);
});

test("native drag tracking needs no renderer animation frame or drag RPC after threshold", async () => {
  const pet = await renderer(dragState());
  let confirmStart;
  pet.handle((name, args) => {
    if (name === "drag-start") return new Promise(resolve => {
      confirmStart = () => resolve(dragState({ nativeDragTracking: true, dragging: true, dragId: args.dragId }));
    });
    if (name === "drag") throw Error("native tracking must not poll the renderer");
    return dragState();
  });
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 110, 100);
  await settle();
  assert.equal(pet.frameCount(), 0, "pending startup must not require a renderer frame");
  confirmStart();
  await settle();
  assert.equal(pet.frameCount(), 0, "native capability must not schedule a fallback frame");
  const dragId = pet.calls.find(call => call.name === "drag-start").args.dragId;
  assert.ok(Number.isInteger(dragId));
  pet.publish({ nativeDragTracking: true, dragId, dragging: true, petLeft: 120, petTop: 240 });
  assert.equal(pet.element("pet").style.transform, "translate3d(120px, 240px, 0)");
  pointer(pet, "pointerup", 1, 110, 100);
  await pet.flushLayout();
  assert.equal(pet.calls.some(call => ["drag", "drag-end"].includes(call.name)), false);
  pet.publish({ nativeDragTracking: true, dragId, dragging: false, petLeft: 180, petTop: 260 });
  await pet.flushLayout();
  assert.equal(pet.element("pet").style.transform, "translate3d(180px, 260px, 0)");
  assert.deepEqual(pet.releasedCaptures, [1, 1]);
  assert.equal(pet.calls.some(call => call.name === "drag"), false);
});

test("an old native drag ID cannot move or finish the next native drag", async () => {
  const pet = await renderer(dragState());
  pet.handle((name, args) => dragState({ nativeDragTracking: true, dragging: true, dragId: args.dragId }));
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 110, 100);
  await settle();
  const firstId = pet.calls.at(-1).args.dragId;
  pointer(pet, "pointerdown", 2, 200, 200);
  pointer(pet, "pointermove", 2, 210, 200);
  await settle();
  const secondId = pet.calls.at(-1).args.dragId;
  assert.notEqual(firstId, secondId);
  pet.publish({ nativeDragTracking: true, dragId: secondId, dragging: true, petLeft: 600, petTop: 500 });
  pet.publish({ nativeDragTracking: true, dragId: firstId, dragging: false, petLeft: 1, petTop: 2 });
  assert.equal(pet.element("pet").style.transform, "translate3d(600px, 500px, 0)");
  assert.deepEqual(pet.releasedCaptures, [1, 2], "old completion must leave the new pointer tracking");
  pet.publish({ nativeDragTracking: true, dragId: secondId, dragging: false, petLeft: 620, petTop: 520 });
  assert.deepEqual(pet.releasedCaptures, [1, 2, 2]);
  assert.equal(pet.element("pet").style.transform, "translate3d(620px, 520px, 0)");
});

test("a matching native drag-end can arrive before the drag-start acknowledgement", async () => {
  const pet = await renderer(dragState());
  let confirmStart;
  pet.handle((name, args) => name === "drag-start" ? new Promise(resolve => {
    confirmStart = () => resolve(dragState({ nativeDragTracking: true, dragging: true, dragId: args.dragId }));
  }) : dragState());
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 110, 100);
  const dragId = pet.calls.at(-1).args.dragId;
  pet.publish({ nativeDragTracking: true, dragId, dragging: false, petLeft: 500, petTop: 400 });
  confirmStart();
  await settle();
  await pet.flushLayout();
  assert.deepEqual(pet.releasedCaptures, [1, 1]);
  assert.equal(pet.calls.some(call => call.name === "drag"), false);
  assert.equal(pet.element("pet").style.transform, "translate3d(500px, 400px, 0)");
});

test("legacy host drag polling carries an optional ID and ends with its own matching ID", async () => {
  const pet = await renderer(dragState());
  let finishDrag;
  pet.handle((name, args) => name === "drag" ? new Promise(resolve => { finishDrag = resolve; }) : dragState());
  pointer(pet, "pointerdown", 1);
  pointer(pet, "pointermove", 1, 110, 100);
  await pet.flushFrame();
  const start = pet.calls.find(call => call.name === "drag-start"), drag = pet.calls.find(call => call.name === "drag");
  assert.ok(start && drag, "a host without nativeDragTracking keeps the fallback");
  assert.equal(start.args.dragId, drag.args.dragId);
  finishDrag(dragState({ dragging: false }));
  await settle();
  pointer(pet, "pointerdown", 2, 200, 200);
  pointer(pet, "pointerup", 2, 200, 200);
  await settle();
  const secondStart = pet.calls.filter(call => call.name === "drag-start").at(-1);
  assert.equal(pet.calls.at(-1).name, "drag-end");
  assert.equal(pet.calls.at(-1).args.dragId, secondStart.args.dragId);
  assert.notEqual(secondStart.args.dragId, start.args.dragId);
});

test("native movement without a DOM pointermove still excludes synthetic clicks and drag-end", async () => {
  const pet = await renderer(dragState());
  pet.handle((name, args) => dragState({ nativeDragTracking: true, dragging: true, dragId: args.dragId }));
  pointer(pet, "pointerdown", 1);
  await settle();
  const dragId = pet.calls.at(-1).args.dragId;
  pet.publish({ nativeDragTracking: true, dragId, dragMoved: true, dragging: true, petLeft: 200, petTop: 300 });
  assert.deepEqual(pet.releasedCaptures, [1]);
  pointer(pet, "pointerup", 1);
  pet.element("pet").fire("click", { detail: 1 });
  await pet.flushLayout();
  assert.equal(pet.calls.some(call => ["drag", "drag-end", "expand", "open"].includes(call.name)), false);
  pet.publish({ nativeDragTracking: true, dragId, dragMoved: true, dragging: false, petLeft: 220, petTop: 320 });
  assert.deepEqual(pet.releasedCaptures, [1, 1]);
  assert.equal(pet.element("pet").style.transform, "translate3d(220px, 320px, 0)");
});

test("native startup can report movement without rewinding newer native geometry", async () => {
  const pet = await renderer(dragState());
  let confirmStart;
  pet.handle((name, args) => name === "drag-start" ? new Promise(resolve => {
    confirmStart = () => resolve(dragState({ nativeDragTracking: true, dragId: args.dragId, dragMoved: true, dragging: true, petLeft: 1, petTop: 2 }));
  }) : dragState());
  pointer(pet, "pointerdown", 1);
  const dragId = pet.calls.at(-1).args.dragId;
  pet.publish({ nativeDragTracking: true, dragId, dragging: true, petLeft: 500, petTop: 400 });
  confirmStart();
  await settle();
  assert.equal(pet.element("pet").style.transform, "translate3d(500px, 400px, 0)");
  assert.deepEqual(pet.releasedCaptures, [1]);
  pointer(pet, "pointerup", 1);
  await settle();
  assert.equal(pet.calls.some(call => call.name === "drag-end"), false);
  pet.publish({ nativeDragTracking: true, dragId, dragMoved: true, dragging: false });
});

test("a fast native drag with only its final snapshot can never become a click", async () => {
  const pet = await renderer(dragState());
  pet.handle((name, args) => dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: true }));
  pointer(pet, "pointerdown", 1);
  await settle();
  const dragId = pet.calls.at(-1).args.dragId;
  pet.publish({ nativeDragTracking: true, dragId, dragMoved: true, dragging: false, petLeft: 150, petTop: 250 });
  pointer(pet, "pointerup", 1);
  pet.element("pet").fire("click", { detail: 1 });
  await pet.flushLayout();
  assert.equal(pet.calls.some(call => ["drag", "drag-end", "expand", "open"].includes(call.name)), false);
  assert.deepEqual(pet.releasedCaptures, [1, 1]);
  assert.equal(pet.element("pet").style.transform, "translate3d(150px, 250px, 0)");
});

test("a synthetic native pointerup waits for physical release confirmation before allowing clicks", async () => {
  const pet = await renderer(dragState());
  const releases = [];
  pet.handle((name, args) => name === "drag-end"
    ? new Promise(resolve => releases.push(() => resolve(dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: releases.length === 1, dragMoved: false }))))
    : dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: true }));
  pointer(pet, "pointerdown", 1);
  await settle();
  const dragId = pet.calls.at(-1).args.dragId;
  pointer(pet, "pointerup", 1);
  pet.element("pet").fire("click", { detail: 1 });
  await settle();
  assert.equal(releases.length, 1);
  assert.equal(pet.calls.some(call => call.name === "expand"), false, "an unconfirmed up is never a tap");
  releases[0]();
  await settle();
  assert.equal(pet.calls.some(call => call.name === "expand"), false, "button-still-down response rejects the synthetic click");
  pet.publish({ nativeDragTracking: true, dragId, dragging: true, dragMoved: true, petLeft: 300, petTop: 350 });
  assert.equal(pet.element("pet").style.transform, "translate3d(300px, 350px, 0)");
  pet.publish({ nativeDragTracking: true, dragId, dragging: false, dragMoved: true });
  assert.equal(pet.calls.some(call => call.name === "expand"), false);

  pointer(pet, "pointerdown", 2, 200, 200);
  await settle();
  pointer(pet, "pointerup", 2, 200, 200);
  pet.element("pet").fire("click", { detail: 1 });
  await settle();
  assert.equal(releases.length, 2);
  assert.equal(pet.calls.some(call => call.name === "expand"), false);
  releases[1]();
  await settle();
  assert.equal(pet.calls.filter(call => call.name === "expand").length, 1, "a confirmed unmoved release retains normal tap behavior");
});

test("a pending native release cannot turn its delayed click into an action in the next press", async () => {
  const pet = await renderer(dragState());
  let confirmRelease;
  pet.handle((name, args) => name === "drag-end" ? new Promise(resolve => {
    confirmRelease = () => resolve(dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: false, dragMoved: false }));
  }) : dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: true }));
  pointer(pet, "pointerdown", 1);
  await settle();
  pointer(pet, "pointerup", 1);
  pet.element("pet").fire("click", { detail: 1 });
  await settle();
  pointer(pet, "pointerdown", 2, 200, 200);
  confirmRelease();
  await settle();
  assert.equal(pet.calls.some(call => ["expand", "open"].includes(call.name)), false);
});

test("normal native taps preserve single-click expansion and double-click opening", async () => {
  const pet = await renderer(dragState());
  pet.handle((name, args) => dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: name !== "drag-end", dragMoved: false }));
  for (const detail of [1, 2]) {
    pointer(pet, "pointerdown", detail);
    await settle();
    pointer(pet, "pointerup", detail);
    pet.element("pet").fire("click", { detail });
    await settle();
  }
  assert.equal(pet.calls.filter(call => call.name === "expand").length, 1);
  assert.equal(pet.calls.filter(call => call.name === "open").length, 1);
});

for (const firstMoved of [false, true]) {
  test(`delayed native first-release confirmation ${firstMoved ? "rejects a dragged double-click" : "preserves a valid double-click"}`, async () => {
    const pet = await renderer(dragState());
    let firstRelease, ends = 0;
    pet.handle((name, args) => {
      const result = dragState({ nativeDragTracking: true, dragId: args.dragId, dragging: name !== "drag-end", dragMoved: name === "drag-end" && ends === 0 && firstMoved });
      if (name === "drag-end" && ends++ === 0) return new Promise(resolve => { firstRelease = () => resolve(result); });
      return result;
    });
    pointer(pet, "pointerdown", 1);
    await settle();
    pointer(pet, "pointerup", 1);
    pet.element("pet").fire("click", { detail: 1 });
    await settle();
    pointer(pet, "pointerdown", 2);
    await settle();
    pointer(pet, "pointerup", 2);
    pet.element("pet").fire("click", { detail: 2 });
    await settle();
    assert.equal(pet.calls.some(call => ["expand", "open"].includes(call.name)), false, "unconfirmed first click cannot act in the second press");
    firstRelease();
    await settle();
    assert.equal(pet.calls.filter(call => call.name === "expand").length, 0, "the superseded single click must never toggle the panel");
    assert.equal(pet.calls.filter(call => call.name === "open").length, firstMoved ? 0 : 1);
  });
}

test("pending pet snapshots never paint the egg or preload the default dragon", async () => {
  const pet = await renderer(snapshot({ pet: { artReady: false, sheetUrl: "https://cdn.keepwork.com/egg.webp" } }));
  const art = pet.element("art");
  assert.equal(art.hidden, true);
  assert.equal(art.style.backgroundImage, "");
  pet.publish({ pet: { artReady: true, imageData: "data:image/webp;base64,AAAA" } });
  assert.equal(art.hidden, false);
  assert.match(art.style.backgroundImage, /data:image\/webp/);
  const css = fs.readFileSync(path.join(__dirname, "../src/pet.css"), "utf8");
  assert.doesNotMatch(css, /#art\s*\{[^}]*dragon_green/);
  assert.doesNotMatch(fs.readFileSync(path.join(__dirname, "../pet.html"), "utf8"), /🐉/);
});

test("pet frame mask follows the current sprite and ignores transparent holes", () => {
  const source = fs.readFileSync(path.join(__dirname, "../src/petMask.ts"), "utf8");
  const code = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const exports = {};
  let image, draws = 0, changes = 0;
  const css = { backgroundImage: 'url("fixture.webp")', backgroundSize: "400% 400%", backgroundPosition: "66.667% 100%" };
  const ctx = {
    drawImage(_, x, y, w, h) {
      assert.deepEqual([x, y, w, h], draws++ ? [0, 0, 256, 256] : [512, 768, 256, 256]);
    },
    getImageData() { return { data: [0,0,0,0, 0,0,0,255, 0,0,0,128, 0,0,0,0] }; },
  };
  vm.runInNewContext(code, {
    exports, btoa, Image: class { constructor() { image = this; } },
    getComputedStyle: () => css, document: { createElement: () => ({ getContext: () => ctx }) },
  });
  const mask = exports.createPetMask(() => changes++);
  assert.equal(mask({}, 2).mask, "AA==");
  image.naturalWidth = image.naturalHeight = 1024;
  image.onload();
  assert.equal(changes, 1);
  assert.equal(mask({}, 2).mask, "Bg==");
  assert.equal(mask({}, 2).mask, "Bg==");
  css.backgroundPosition = "0% 0%";
  mask({}, 2);
  assert.equal(draws, 2);
});
