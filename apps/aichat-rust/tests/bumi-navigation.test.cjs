const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const html = fs.readFileSync(path.join(__dirname, "../bumi-control.html"), "utf8");

test("the classroom workspace contains the preview, shared command field, inspection, execution and stop", () => {
  const panel = html.match(/<section\b[^>]*id="classroom-panel"[^>]*>([\s\S]*?)<\/section>/)?.[1];
  assert.ok(panel);
  for (const id of [
    "vision-video", "vision-overlay", "vision-snapshot", "vision-toggle", "voice-command",
    "voice-run", "classroom-stop", "vision-inspect-classroom",
  ]) {
    const token = 'id="' + id + '"';
    assert.ok(panel.includes(token), id);
    assert.equal(html.split(token).length - 1, 1, id);
  }
  assert.match(panel, /<label\s+for="voice-command">/);
  assert.match(panel, /<canvas[^>]+id="vision-snapshot-canvas"[^>]+role="img"/);
  assert.doesNotMatch(panel, /\bid="remote-(?:toggle|diagnose)"/);
  assert.match(html, /<dialog\b[^>]*id="remote-shield"[\s\S]*?id="classroom-shield"[\s\S]*?<\/dialog>/);
});

test("section navigation reaches each control group and offers one stop without changing the window URL", () => {
  const nav = html.match(/<nav\b[^>]*>([\s\S]*?)<\/nav>/)?.[1];
  assert.ok(nav);
  assert.deepEqual(Array.from(nav.matchAll(/<button\b[^>]*\bdata-bumi-target="([^"]+)"/g), m => m[1]),
    ["manual-controls", "classroom-home", "robot-actions", "device-tools"]);
  assert.match(nav, /data-bumi-target="device-tools"[^>]*>感知盒子<\/button>/);
  assert.match(html, /id="device-tools"[^>]*aria-label="感知盒子"/);
  assert.match(html, /id="box-link-title">感知盒子<\/h2>/);
  assert.match(html, /可配合机器人使用，也可独立辅助课堂教学/);
  assert.doesNotMatch(nav, /\bhref="#/);
  assert.doesNotMatch(html, /id="(?:open-simulator|classroom-simulator)"/);
  assert.match(html, /<\/nav>\s*<button\b[^>]*\bid="stop-move"/);
  for (const id of ["manual-controls", "classroom-home", "robot-actions", "device-tools", "stop-move"]) {
    assert.equal(html.split('id="' + id + '"').length - 1, 1, id);
  }
});

test("the shipped control page has no grid editor, grid controls or duplicate recognition field", () => {
  assert.doesNotMatch(html, /\bid="(?:nav-[^"]+|vision-(?:engine|locate-now|auto-replan|auto-confirm|inspect-target|target-name|find-target|confirm-target|sync-goal))"/);
  assert.doesNotMatch(html, /5\s*[×x]\s*5|10\s*[×x]\s*10|执行本段|确认到位|讲台在[A-J]\d/);
});

test("section buttons show one workspace, retain controls and keep stop and RC003 actions global", () => {
  const ts = require("typescript");
  const vm = require("node:vm");
  const source = fs.readFileSync(path.join(__dirname, "../src/bumi-workspace.ts"), "utf8");
  const buttons = Array.from(html.matchAll(/<button\b[^>]*data-bumi-target="([^"]+)"[^>]*>/g), ([tag, id]) =>
    Object.assign(new EventTarget(), {
      dataset: { bumiTarget: id }, current: tag.includes('aria-current="location"'),
      setAttribute(key, value) { if (key === "aria-current") this.current = value === "location"; },
      removeAttribute(key) { if (key === "aria-current") this.current = false; },
    }));
  const panels = new Map(buttons.map(({ dataset: { bumiTarget: id } }) => {
    const tag = html.match(new RegExp('<[^>]+id="' + id + '"[^>]*>'))[0];
    return [id, { hidden: /\bhidden\b/.test(tag), focus() {} }];
  }));
  const selected = () => [...panels].filter(([, panel]) => !panel.hidden).map(([id]) => id);
  assert.deepEqual(selected(), ["manual-controls"]);
  assert.match(html, /class="remote-pairing"[\s\S]*?主页键[\s\S]*?机器人口令/);
  const toolbar = html.slice(html.indexOf('id="control-toolbar"'), html.indexOf('id="manual-controls"'));
  for (const id of ["stop-move", "remote-action-menu"]) assert.ok(toolbar.includes('id="' + id + '"'));
  const api = {};
  vm.runInNewContext(ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
  }).outputText, {
    exports: api, window: { addEventListener() {}, scrollY: 0 },
    document: {
      querySelectorAll: selector => selector === "[data-bumi-target]" ? buttons : [],
      getElementById: id => id === "control-toolbar" ? { offsetHeight: 60 } : panels.get(id),
      documentElement: { style: { setProperty() {} } },
    },
  });
  api.bindSectionShortcuts();
  for (const button of [...buttons.slice(1), buttons[0]]) {
    button.dispatchEvent(new Event("click"));
    assert.deepEqual(selected(), [button.dataset.bumiTarget]);
    assert.deepEqual(buttons.filter(other => other.current), [button]);
  }
});
