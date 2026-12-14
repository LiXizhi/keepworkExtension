const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const ts = require('typescript');

const settle = async () => { for (let i = 0; i < 4; i++) await new Promise(setImmediate); };
const component = (id, extra = {}) => ({ id, title: id === 'mcp' ? 'Keepwork MCP Server' : 'AIChat Desktop',
  installedVersion: '0.2.0', latestVersion: '0.3.0', publishedAt: '', state: 'ready', progress: 100,
  canApply: true, stale: false, error: '', ...extra });
const snapshot = () => ({ checking: false, checkedAt: '', mcp: component('mcp'), desktop: component('desktop') });

async function fixture() {
  class Element {
    constructor(tag) { this.tagName = tag; this.children = []; this.listeners = {}; this.attributes = {}; this.disabled = false; this.text = ''; }
    get textContent() { return this.text + this.children.map(c => c.textContent || '').join(''); }
    set textContent(value) { this.text = value; this.children = []; }
    append(...children) { this.children.push(...children); }
    appendChild(child) { this.append(child); return child; }
    replaceChildren(...children) { this.children = children; this.text = ''; }
    setAttribute(key, value) { this.attributes[key] = String(value); }
    removeAttribute(key) { delete this.attributes[key]; }
    addEventListener(name, handler) { this.listeners[name] = handler; }
    click() { if (!this.disabled) this.listeners.click?.(); }
  }
  const check = new Element('button'), cards = new Element('main'), status = new Element('div');
  const calls = [], pending = new Map();
  let publish;
  const api = { status: async () => snapshot(), subscribe: callback => { publish = callback; return () => {}; } };
  for (const action of ['check', 'mcp', 'desktop']) api[action] = () => {
    calls.push(action);
    return new Promise((resolve, reject) => pending.set(action, { resolve, reject }));
  };
  const context = vm.createContext({ exports: {}, window: { updates: api, alert: message => { throw Error(message); } },
    document: { getElementById: id => ({ check, components: cards, 'check-status': status }[id]), createElement: tag => new Element(tag) },
    require: () => ({}), console });
  const source = fs.readFileSync(process.env.AICHAT_UPDATES_UI_BASELINE || path.join(__dirname, '../src/updates.ts'), 'utf8');
  vm.runInContext(ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } }).outputText, context);
  await settle();
  const descendants = node => [node, ...node.children.flatMap(descendants)];
  const card = id => cards.children[id === 'mcp' ? 0 : 1];
  const button = id => descendants(card(id)).find(node => node.tagName === 'button');
  const progress = id => descendants(card(id)).find(node => node.tagName === 'progress');
  return { check, status, calls, card, button, progress, publish: value => publish(value),
    resolve: (action, value = snapshot()) => pending.get(action).resolve(value),
    reject: (action, error) => pending.get(action).reject(error) };
}

test('clicking MCP update immediately shows activity and prevents duplicate operations', async () => {
  const ui = await fixture();
  const original = ui.button('mcp');
  original.click();
  original.click();
  assert.match(ui.card('mcp').textContent, /正在|等待|准备/);
  assert.ok(ui.progress('mcp'));
  assert.equal(ui.button('mcp').disabled, true);
  assert.equal(ui.check.disabled, true);
  assert.deepEqual(ui.calls, ['mcp']);
  ui.resolve('mcp');
  await settle();
  assert.equal(ui.button('mcp').disabled, false);
});

test('download percentage and nonnumeric installation progress represent their actual phases', async () => {
  const ui = await fixture();
  ui.publish({ ...snapshot(), desktop: component('desktop', { state: 'downloading', progress: 37, canApply: false }) });
  assert.equal(ui.progress('desktop').value, 37);
  assert.match(ui.card('desktop').textContent, /37%/);
  assert.equal(ui.button('mcp').disabled, true, 'blocked operations must not look clickable');
  for (const state of ['checking', 'verifying', 'unpacking', 'installing', 'restarting']) {
    ui.publish({ ...snapshot(), mcp: component('mcp', { state, progress: 100, canApply: true }) });
    assert.ok(ui.progress('mcp'), state);
    assert.equal(Object.hasOwn(ui.progress('mcp'), 'value'), false, state + ' must not fabricate a percentage');
    assert.equal(ui.button('mcp').disabled, true);
    assert.doesNotMatch(ui.card('mcp').textContent, /等待检查|100%/);
  }
});

test('an IPC failure remains visible and releases the controls for retry', async () => {
  const ui = await fixture();
  ui.button('mcp').click();
  ui.reject('mcp', Error('下载连接中断'));
  await settle();
  assert.match(ui.card('mcp').textContent, /下载连接中断/);
  assert.equal(ui.button('mcp').disabled, false);
  assert.equal(ui.check.disabled, false);
});

test('manual checking gives immediate feedback and restores controls after a connection error', async () => {
  const ui = await fixture();
  ui.check.click();
  assert.match(ui.check.textContent, /检查中/);
  assert.match(ui.card('desktop').textContent, /正在检查/);
  assert.ok(ui.progress('desktop'));
  ui.reject('check', Error('更新服务暂不可用'));
  await settle();
  assert.match(ui.status.textContent, /更新服务暂不可用/);
  assert.equal(ui.check.disabled, false);
});

test('desktop apply stays busy while confirmation or installer handoff is pending', async () => {
  const ui = await fixture();
  ui.button('desktop').click();
  assert.match(ui.card('desktop').textContent, /安装|确认|准备/);
  assert.ok(ui.progress('desktop'));
  assert.equal(ui.button('desktop').disabled, true);
  ui.resolve('desktop');
  await settle();
  assert.equal(ui.button('desktop').disabled, false);
});

test('unknown download sizes have no invented progress percentage', async () => {
  const ui = await fixture();
  ui.publish({ ...snapshot(), desktop: component('desktop', { state: 'downloading', progress: null, canApply: false }) });
  assert.equal(Object.hasOwn(ui.progress('desktop'), 'value'), false);
  assert.doesNotMatch(ui.card('desktop').textContent, /0%|100%/);
});
