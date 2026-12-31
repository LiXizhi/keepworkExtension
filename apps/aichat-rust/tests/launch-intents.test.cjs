const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const vm = require('node:vm');
const { spawnSync } = require('node:child_process');
const ts = require('typescript');
const { renderer } = require('./helpers/desktop-renderer.cjs');

const app = path.resolve(__dirname, '..');
const documentId = '42b7c128-a171-44c9-b226-85ff87bde647';
const crypto = { randomUUID: () => documentId };
const entryUrl = 'http://localhost:57175/';

for (const platform of ['win32', 'darwin']) {
  test(platform + ' Bumi gestures and the dance introduction synthesize the selected voice', async () => {
    const ui = renderer('rust', platform, false, false, { crypto, entryUrl });
    const yueyue = 'zh_female_tianmeiyueyue_moon_bigtts';
    let voice;
    ui.window.localStorage = { getItem(key) {
      assert.equal(key, 'aichat_app_settings');
      return JSON.stringify({ readAloudVoice: voice });
    } };
    const voices = [];
    const texts = [];
    ui.window.keepwork = {
      speech: { getSupportedVoices: () => [{ id: 'another-voice', name: 'Other' }] },
      speechRTC: { createSession(options) {
        voices.push(options.voiceType);
        assert.equal(options.autoPlay, false);
        assert.equal(options.sampleRate, 16000);
        assert.equal(options.audioFormat, 'pcm');
        let onAudio;
        return {
          on(event, callback) { if (event === 'audioChunk') onAudio = callback; },
          async synthesize(text, { voiceType }) {
            assert.equal(voiceType, options.voiceType);
            texts.push(text);
            for (const bytes of [Uint8Array.of(1), Uint8Array.of(0, 254, 255)]) {
              onAudio({ format: 'pcm', sampleRate: 16000, bytes });
            }
          },
        };
      } },
    };
    const cue = async (action, sessionId) => {
      ui.fire(ui.window, '__aichat_desktop_event__', {
        detail: { event: 'bumi-action-cue', payload: { action, sessionId } },
      });
      await new Promise(resolve => setImmediate(resolve));
    };
    await cue('wave', 'first');
    voice = yueyue;
    await cue('wave', 'cached');
    voice = 'another-voice';
    await cue('wave', 'changed');
    await cue('handshake', 'handshake');
    await cue('cheer', 'cheer');
    await cue('dance', 'dance');
    await cue('unexpected', 'unknown');
    voice = 'system';
    await cue('wave', 'system');
    await cue('dance', 'system-dance');
    ui.fire(ui.window, 'pagehide');
    voice = yueyue;
    await cue('wave', 'stale');
    assert.deepEqual(voices, [yueyue, ...Array(4).fill('another-voice')]);
    assert.deepEqual(texts, ['你好呀！', '你好呀！', '很高兴认识你！', '你很棒！', '一起跳舞吧！']);
    const ids = ['first', 'cached', 'changed', 'handshake', 'cheer', 'dance'];
    assert.deepEqual(ui.calls, ids.map(sessionId => ({
      command: 'bumi_box_read_aloud',
      args: { document: documentId, token: 'fixture-launch-token',
        request: { operation: 'actionCue', sessionId, samples: [1, -2] } },
    })));
  });
}

test('a replaced or malformed gesture cue cannot start late playback', async () => {
  const ui = renderer('rust', 'win32', false, false, { crypto, entryUrl });
  ui.window.localStorage = { getItem: () => null };
  const sessions = [];
  ui.window.keepwork = { speechRTC: { createSession() {
    const session = {
      on(_, callback) { this.audio = callback; },
      synthesize() { return new Promise(resolve => { this.finish = resolve; }); },
      async interrupt() { this.stopped = true; },
    };
    sessions.push(session);
    return session;
  } } };
  const cue = sessionId => ui.fire(ui.window, '__aichat_desktop_event__', {
    detail: { event: 'bumi-action-cue', payload: { action: 'cheer', sessionId } },
  });
  cue('first');
  sessions[0].audio({ format: 'pcm', sampleRate: 16000, bytes: Uint8Array.of(1, 2) });
  cue('second');
  sessions[0].finish();
  sessions[1].audio({ format: 'pcm', sampleRate: 24000, bytes: Uint8Array.of(1, 2) });
  sessions[1].finish();
  await new Promise(resolve => setImmediate(resolve));
  cue('partial');
  sessions[2].audio({ format: 'pcm', sampleRate: 16000, bytes: Uint8Array.of(1, 2) });
  sessions[2].finish({ status: 'canceled' });
  await new Promise(resolve => setImmediate(resolve));
  cue('voice-changed');
  sessions[3].audio({ format: 'pcm', sampleRate: 16000, bytes: Uint8Array.of(1, 2) });
  ui.window.localStorage.getItem = () => JSON.stringify({ readAloudVoice: 'system' });
  sessions[3].finish({ status: 'finished' });
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(sessions.every(session => session.stopped));
  assert.deepEqual(ui.calls, []);
});

function typescriptBridge({ shell = false, subframe = false, url = entryUrl, capability = 'fixture-launch-token', platform = 'darwin' } = {}) {
  const calls = [], listeners = new Map();
  const window = {
    location: new URL(url),
    __AICHAT_DESKTOP_BOOTSTRAP__: { platform, entryUrl },
    addEventListener: (name, callback) => listeners.set(name, callback),
    postMessage() {},
    ...(shell ? { __AICHAT_PAGE_CONNECTION__: {} } : {}),
  };
  window.top = subframe ? {} : window;
  const exports = {};
  const source = ts.transpileModule(fs.readFileSync(path.join(app, 'src/bridge.ts'), 'utf8'), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  vm.runInNewContext(source, {
    exports, window, URL, crypto,
    require: name => name.endsWith('/core')
      ? { invoke: (command, args = {}) => { calls.push({ command, args }); return Promise.resolve(true); } }
      : { listen: () => Promise.resolve(() => {}) },
  });
  exports.installAIChatDesktopBridge(capability);
  return { window, calls, fire: detail => listeners.get('__aichat_desktop_event__')?.({ detail }), pagehide: () => listeners.get('pagehide')?.({}) };
}

for (const implementation of ['injected', 'typescript']) {
  test(`${implementation} Bridge v1 exposes optional launch intents without automatically consuming one`, async () => {
    const fixture = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl })
      : typescriptBridge();
    const bridge = fixture.window.aichatDesktop;
    assert.equal(bridge.version, 1);
    assert.equal(bridge.capabilities.launchIntents, true);
    assert.equal(bridge.capabilities.petApprovalRevealVersion, 1);
    assert.equal(bridge.capabilities.petApprovalReturnVersion, 1);
    assert.ok(Object.isFrozen(bridge));
    await bridge.revealPetApproval();
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'desktop_reveal_pet_approval', args: { document: documentId, token: 'fixture-launch-token' }
    });
    await bridge.revealPetApproval({ returnToPet: true });
    assert.equal(fixture.calls.at(-1).args.returnToPet, true);
    await bridge.returnToPetAfterApproval();
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'desktop_return_to_pet_after_approval', args: { document: documentId, token: 'fixture-launch-token' }
    });
    assert.equal(fixture.calls.filter(call => call.command.includes('launch_intent')).length, 0);
    await bridge.getLaunchIntent();
    await bridge.acknowledgeLaunchIntent('ticket');
    const calls = fixture.calls.filter(call => call.command.includes('launch_intent'));
    assert.equal(calls.length, 2);
    assert.deepEqual(JSON.parse(JSON.stringify(calls)), [
      { command: 'desktop_get_launch_intent', args: { document: documentId, token: 'fixture-launch-token' } },
      { command: 'desktop_acknowledge_launch_intent', args: { document: documentId, token: 'fixture-launch-token', id: 'ticket' } },
    ]);
    await bridge.getLaunchIntent({ acceptTeamInvitation: true });
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'desktop_get_launch_intent',
      args: { document: documentId, token: 'fixture-launch-token', acceptTeamInvitation: true },
    });
    assert.equal(bridge.document, undefined);
    assert.equal(fixture.window.__AICHAT_DESKTOP_BOOTSTRAP__?.launchCapability, undefined);
    let notifications = 0;
    const stop = bridge.onLaunchIntent((...args) => { assert.equal(args.length, 0); notifications++; });
    const notify = () => implementation === 'injected'
      ? fixture.fire(fixture.window, '__aichat_desktop_event__', { detail: { event: 'launch-intent', payload: { ignored: 'untrusted' } } })
      : fixture.fire({ event: 'launch-intent', payload: { ignored: 'untrusted' } });
    notify();
    assert.equal(notifications, 1);
    stop();
    notify();
    assert.equal(notifications, 1);
    const notice = {id:'23a0a3e3-16ab-4007-be32-9d5cbe7763db',title:'钉钉 · 测试会话',body:'收到新消息'};
    assert.equal(bridge.capabilities.personaNotificationsVersion,1);
    await bridge.showPersonaNotification(notice);
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command:'desktop_show_persona_notification',args:{...notice,document:documentId,token:'fixture-launch-token'},
    });
    const clicks=[];
    const unsubscribe=bridge.onPersonaNotificationClick(id=>clicks.push(id));
    const tap = document => {
      const detail={event:'persona-notification-click',payload:{document,id:notice.id}};
      if (implementation==='injected') fixture.fire(fixture.window,'__aichat_desktop_event__',{detail});
      else fixture.fire(detail);
    };
    tap('old-document');
    tap(documentId);
    unsubscribe();
    tap(documentId);
    assert.deepEqual(clicks,[notice.id]);
    // Existing pages may ignore the optional surface and keep using Bridge v1.
    await bridge.roots();
    assert.equal(fixture.calls.at(-1).command, 'desktop_roots');
    const callsBeforePagehide = fixture.calls.length;
    if (implementation === 'injected') fixture.fire(fixture.window, 'pagehide');
    else fixture.pagehide();
    await assert.rejects(bridge.acknowledgeLaunchIntent('late-ticket'), /no longer active/);
    await assert.rejects(bridge.getLaunchIntent(), /no longer active/);
    await assert.rejects(bridge.revealPetApproval(), /no longer active/);
    assert.equal(fixture.calls.length, callsBeforePagehide);
  });

  for (const platform of ["win32", "darwin"]) test(`${implementation} ${platform} classroom controls are scoped to a live trusted main document`, async () => {
    const create = platform => implementation === 'injected'
      ? renderer('rust', platform, false, false, { crypto, entryUrl })
      : typescriptBridge({ platform });
    const fixture = create(platform);
    const bridge = fixture.window.aichatDesktop;
    assert.equal(bridge.capabilities.classroomTeacherVersion, 1);
    assert.equal(create('linux').window.aichatDesktop.enterClassroomPetMode, undefined);
    await bridge.getClassroomStatus();
    await bridge.enterClassroomPetMode();
    await bridge.openClassroomDevice('remote-voice');
    await bridge.openClassroomDevice('bumi-control');
    assert.equal(await bridge.openClassroomDevice('quit'), false);
    assert.deepEqual(fixture.calls.filter(c => c.command === 'desktop_teacher_session')
      .map(c => [c.args.document, c.args.operation]), ['status', 'enter', 'remote-voice', 'bumi-control'].map(x => [documentId,x]));
    const seen = [];
    const dispose = bridge.onClassroomStatusChanged(status => seen.push(status.active));
    const detail = { event: 'classroom-status', payload: { active: true } };
    const emit = () => implementation === 'injected'
      ? fixture.fire(fixture.window, '__aichat_desktop_event__', { detail }) : fixture.fire(detail);
    emit(); dispose(); emit();
    assert.deepEqual(seen, [true]);
    if (implementation === 'injected') fixture.fire(fixture.window, 'pagehide');
    else fixture.pagehide();
    await assert.rejects(bridge.enterClassroomPetMode(), /no longer active/);
  });

  test(`${implementation} classroom commands belong to the current trusted document`, async () => {
    const fixture = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl })
      : typescriptBridge();
    const bridge = fixture.window.aichatDesktop;
    assert.equal(bridge.capabilities.bumiClassroomVersion, 1);
    assert.equal(bridge.capabilities.bumiCountedWalkVersion, 1);
    assert.equal(bridge.capabilities.bumiWalkIntentVersion, 1);
    const request = { operation: 'start', command: '往前走一步', taskId: documentId };
    const pending = bridge.bumiClassroom(request);
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'desktop_bumi_classroom', args: { document: documentId, token: 'fixture-launch-token', request },
    });
    if (implementation === 'injected') fixture.fire(fixture.window, 'pagehide');
    else fixture.pagehide();
    await assert.rejects(pending, /no longer active/);
    await assert.rejects(bridge.bumiClassroom({ operation: 'observe' }), /no longer active/);
  });

  test(`${implementation} box read-aloud belongs to the current trusted document`, async () => {
    const fixture = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl })
      : typescriptBridge();
    const bridge = fixture.window.aichatDesktop;
    assert.equal(bridge.capabilities.bumiBoxReadAloudVersion, 1);
    assert.equal(bridge.capabilities.bumiBoxReadAloudStreamVersion, 1);
    await bridge.bumiBoxReadAloud({ operation: 'status', sessionId: documentId });
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'bumi_box_read_aloud', args: {
        document: documentId, token: 'fixture-launch-token',
        request: { operation: 'status', sessionId: documentId },
      },
    });
    const chunk = { operation: 'streamChunk', sessionId: documentId, samples: [1, -2] };
    await bridge.bumiBoxReadAloud(chunk);
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'bumi_box_read_aloud',
      args: { document: documentId, token: 'fixture-launch-token', request: chunk },
    });
    if (implementation === 'injected') fixture.fire(fixture.window, 'pagehide');
    else fixture.pagehide();
    const before = fixture.calls.length;
    await assert.rejects(bridge.bumiBoxReadAloud({ operation: 'stop', sessionId: documentId }), /no longer active/);
    assert.equal(fixture.calls.length, before);
  });

  test(`${implementation} screenshot bridge binds the action and settings to the active document`, async () => {
    const fixture = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl })
      : typescriptBridge();
    const bridge = fixture.window.aichatDesktop;
    assert.equal(bridge.capabilities.desktopScreenshotVersion, 1);
    assert.equal(bridge.capabilities.desktopScreenshotFullAccessVersion, 1);
    assert.equal(bridge.capabilities.desktopScreenshotToolPolicyVersion, 1);
    assert.equal(bridge.capabilities.desktopScreenshotPresentationVersion, 1);
    assert.equal(bridge.capabilities.desktopScreenshotDisplaysVersion, 1);
    await bridge.listScreenshotDisplays();
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'desktop_list_screenshot_displays', args: { document: documentId, token: 'fixture-launch-token' },
    });
    const id = '8e473dca-2ed8-47c3-9811-59550877d9ee';
    await bridge.presentScreenshotEditor(id, true);
    await bridge.presentScreenshotEditor(id, false);
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.slice(-2))), [true, false].map(active => ({
      command: 'desktop_present_screenshot_editor', args: { document: documentId, token: 'fixture-launch-token', id, active },
    })));
    await bridge.presentScreenshotEditor(id, true, 'secondary');
    await bridge.captureScreenshot({displayId: 'secondary', document: 'ignored'});
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.slice(-2))), [
      {command: 'desktop_present_screenshot_editor', args: {document: documentId, token: 'fixture-launch-token', id, active: true, displayId: 'secondary'}},
      {command: 'desktop_capture_screenshot', args: {document: documentId, token: 'fixture-launch-token', displayId: 'secondary'}},
    ]);
    await bridge.captureScreenshot({ fullAccess: true, token: 'ignored', document: 'ignored' });
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.at(-1))), {
      command: 'desktop_capture_screenshot', args: { document: documentId, token: 'fixture-launch-token', fullAccess: true },
    });
    await bridge.captureScreenshot({ fullAccess: 'true' });
    assert.equal(Object.hasOwn(fixture.calls.at(-1).args, 'fullAccess'), false);
    await bridge.getScreenshotPermission();
    await bridge.setScreenshotPermission(false);
    const pending = bridge.captureScreenshot();
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.slice(-3))), [
      { command: 'desktop_get_screenshot_permission', args: { document: documentId, token: 'fixture-launch-token' } },
      { command: 'desktop_set_screenshot_permission', args: { document: documentId, token: 'fixture-launch-token', enabled: false } },
      { command: 'desktop_capture_screenshot', args: { document: documentId, token: 'fixture-launch-token' } },
    ]);
    if (implementation === 'injected') fixture.fire(fixture.window, 'pagehide');
    else fixture.pagehide();
    await assert.rejects(pending, /no longer active/);
    await assert.rejects(bridge.captureScreenshot(), /no longer active/);
    await assert.rejects(bridge.presentScreenshotEditor(id, true), /no longer active/);
  });

  test(`${implementation} connection pages and subframes receive no launch-intent capability`, () => {
    const shell = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl, shell: true })
      : typescriptBridge({ shell: true });
    assert.equal(shell.window.aichatDesktop.capabilities.launchIntents, undefined);
    assert.equal(shell.window.aichatDesktop.getLaunchIntent, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.desktopScreenshotVersion, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.desktopScreenshotFullAccessVersion, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.desktopScreenshotPresentationVersion, undefined);
    assert.equal(shell.window.aichatDesktop.listScreenshotDisplays, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.desktopScreenshotToolPolicyVersion, undefined);
    assert.equal(shell.window.aichatDesktop.captureScreenshot, undefined);
    assert.equal(shell.window.aichatDesktop.bumiClassroom, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.bumiClassroomVersion, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.bumiCountedWalkVersion, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.bumiWalkIntentVersion, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.petApprovalRevealVersion, undefined);
    assert.equal(shell.window.aichatDesktop.revealPetApproval, undefined);
    assert.equal(shell.window.aichatDesktop.capabilities.petCameraPresentationVersion, undefined);
    assert.equal(shell.window.aichatDesktop.presentPetCamera, undefined);
    const frame = implementation === 'injected'
      ? renderer('rust', 'darwin', true, false, { crypto, entryUrl })
      : typescriptBridge({ subframe: true });
    assert.equal(frame.window.aichatDesktop, undefined);
  });

  test(`${implementation} a renderer cannot invent its own native launch authority`, () => {
    const fixture = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl, launchCapability: '' })
      : typescriptBridge({ capability: '' });
    assert.equal(fixture.window.aichatDesktop.capabilities.launchIntents, undefined);
    assert.equal(fixture.window.aichatDesktop.capabilities.petApprovalRevealVersion, undefined);
    assert.equal(fixture.window.aichatDesktop.revealPetApproval, undefined);
    assert.equal(fixture.window.aichatDesktop.getLaunchIntent, undefined);
    assert.equal(fixture.window.aichatDesktop.presentPetCamera, undefined);
    assert.equal(fixture.window.aichatDesktop.capabilities.files, true);
  });

  test(`${implementation} camera presentation binds both transitions to the current macOS AIChat document`, async () => {
    const fixture = implementation === 'injected'
      ? renderer('rust', 'darwin', false, false, { crypto, entryUrl })
      : typescriptBridge();
    const bridge = fixture.window.aichatDesktop;
    assert.equal(bridge.capabilities.petCameraPresentationVersion, 1);
    await bridge.presentPetCamera(true);
    await bridge.presentPetCamera(false);
    assert.deepEqual(JSON.parse(JSON.stringify(fixture.calls.slice(-2))), [true, false].map(active => ({
      command: 'desktop_present_pet_camera', args: { document: documentId, token: 'fixture-launch-token', active },
    })));
    if (implementation === 'injected') fixture.fire(fixture.window, 'pagehide');
    else fixture.pagehide();
    const before = fixture.calls.length;
    await assert.rejects(bridge.presentPetCamera(true), /no longer active/);
    assert.equal(fixture.calls.length, before);
    const windows = implementation === 'injected'
      ? renderer('rust', 'win32', false, false, { crypto, entryUrl }) : typescriptBridge({ platform: 'win32' });
    assert.equal(windows.window.aichatDesktop.capabilities.petCameraPresentationVersion, undefined);
    assert.equal(windows.window.aichatDesktop.presentPetCamera, undefined);
  });
}

test('unrelated top-level documents cannot advertise launch-intent access', () => {
  const fixture = typescriptBridge({ url: 'http://localhost:57175/tool.html' });
  assert.equal(fixture.window.aichatDesktop.capabilities.launchIntents, undefined);
  assert.equal(fixture.window.aichatDesktop.capabilities.petApprovalRevealVersion, undefined);
  assert.equal(fixture.window.aichatDesktop.revealPetApproval, undefined);
  assert.equal(fixture.window.aichatDesktop.acknowledgeLaunchIntent, undefined);
});

test('a host-controlled local source switch retains the optional contract on the new AIChat entry', () => {
  const fixture = typescriptBridge({ url: 'http://127.0.0.1:3002/AIChat.html' });
  assert.equal(fixture.window.aichatDesktop.capabilities.launchIntents, true);
});

test('Windows WeChat video reads, saves and revocation need separate one-shot trusted clicks',async()=>{
  const ui=renderer('rust','win32',false,false,{crypto,entryUrl});
  const {capabilities,wechatVideo}=ui.window.aichatDesktop;
  assert.equal(capabilities.wechatVideoVersion,1);
  assert.equal(capabilities.wechatVideoAutoSaveVersion,1);
  await assert.rejects(wechatVideo('auto-save',{scope:'scoped'}));
  await assert.rejects(wechatVideo('finish',{scope:'scoped'}));
  const button=ui.document.createElement('button');
  ui.document.body.appendChild(button);
  button.closest=selector=>selector.includes('data-wechat-video')?button:null;
  for(const op of ['play','save','choose','forget','prepare']){
    button.dataset.wechatVideo=op;
    const call=()=>wechatVideo(op,{scope:'scoped'});
    await assert.rejects(call());
    ui.fire(button,'click',{isTrusted:false});
    await assert.rejects(call());
    ui.fire(button,'click',{isTrusted:true});
    await assert.rejects(wechatVideo(op==='play'?'save':'play',{}));
    await assert.rejects(call());
    ui.fire(button,'click',{isTrusted:true});
    await call();
    assert.equal(ui.calls.at(-1).command,'desktop_wechat_video');
    assert.equal(ui.calls.at(-1).args.op,op);
    await assert.rejects(call());
  }
  for(const op of ['auto-save','finish']){
    await wechatVideo(op,{scope:'scoped',ticket:'native-ticket'});
    assert.equal(ui.calls.at(-1).args.op,op);
  }
  assert.equal(renderer('rust','darwin',false,false,{crypto,entryUrl}).window.aichatDesktop.wechatVideo,undefined);
});

test('Windows WeChat picture folders restore without a gesture but only a fresh trusted click can pick a directory',async()=>{
  const ui=renderer('rust','win32',false,false,{crypto,entryUrl});
  const {capabilities,wechatPictureFolder}=ui.window.aichatDesktop;
  assert.equal(capabilities.wechatPictureFolderVersion,1);
  assert.equal(capabilities.wechatPictureSaveVersion,1);
  assert.equal(capabilities.wechatImageFetchVersion,1);
  const args={scope:'folder-scope'};
  const pick=()=>wechatPictureFolder('pick',args);
  const button=ui.document.createElement('button');
  ui.document.body.appendChild(button);
  button.closest=selector=>selector.includes('data-wechat-picture-folder')?button:null;
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(pick());
  await wechatPictureFolder('get',args);
  const last=()=>ui.calls.at(-1);
  assert.equal(last().command,'desktop_wechat_picture_folder');
  assert.equal(last().args.op,'get');
  assert.equal(last().args.document,documentId);
  assert.equal(last().args.args.scope,args.scope);
  await assert.rejects(wechatPictureFolder('write',args));
  ui.fire(button,'click',{isTrusted:true});
  await pick();
  assert.equal(last().args.op,'pick');
  await assert.rejects(pick());
  const pickSave=()=>wechatPictureFolder('pick-save',args);
  button.dataset.wechatPictureFolder='pick';
  ui.fire(button,'click',{isTrusted:true});
  button.dataset.wechatPictureFolder='pick-save';
  await assert.rejects(pickSave());
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(pickSave());
  ui.fire(button,'click',{isTrusted:true});
  await pickSave();
  assert.equal(last().args.op,'pick-save');
  await assert.rejects(pickSave());
  const photo={...args,id:documentId,imageKey:Buffer.alloc(32).toString('base64')};
  await wechatPictureFolder('save',{...photo,dataUrl:'data:image/png;base64,iVBORw0KGgo='});
  assert.equal(last().args.op,'save');
  assert.equal(last().args.args.imageKey,photo.imageKey);
  await wechatPictureFolder('lookup',photo);
  assert.equal(last().args.op,'lookup');
  assert.equal(last().args.document,documentId);
  ui.fire(ui.window,'pagehide');
  await assert.rejects(wechatPictureFolder('get',args));
  await assert.rejects(wechatPictureFolder('lookup',photo));
  const mac=renderer('rust','darwin',false,false,{crypto,entryUrl}).window.aichatDesktop;
  assert.equal(mac.wechatPictureFolder,undefined);
  assert.equal(mac.capabilities.wechatPictureSaveVersion,undefined);
  assert.equal(mac.capabilities.wechatImageFetchVersion,undefined);
});

test('WeChat visible history cannot silently enable automatic replies',async()=>{
  for(const platform of ['win32','darwin']){
    const ui=renderer('rust',platform,false,false,{crypto,entryUrl});
    const button=ui.document.createElement('button');
    button.dataset.wechatVisual='read-visual-chat';
    button.closest=selector=>selector.includes('data-wechat-visual')?button:null;
    ui.document.body.appendChild(button);
    const grant=operation=>ui.window.aichatDesktop.wechatVisualClick('owner','persona','session',{operation,recipient:'A',snapshotTime:100});
    ui.fire(button,'click',{isTrusted:false});
    await assert.rejects(grant('read-visual-chat'));
    ui.fire(button,'click',{isTrusted:true});
    await assert.rejects(grant('watch-visual-chat'));
    ui.fire(button,'click',{isTrusted:true});
    await grant('read-visual-chat');
    await assert.rejects(grant('read-visual-chat'));
    button.dataset.wechatVisual='watch-visual-chat';
    ui.fire(button,'click',{isTrusted:true});
    await grant('watch-visual-chat');
  }
});

for (const platform of ['win32', 'darwin']) test(`${platform} WeChat connect and submit each require a fresh trusted click`, async () => {
  const ui = renderer('rust',platform,false,false,{crypto,entryUrl});
  const button = ui.document.createElement('button');
  button.closest = selector => selector.includes('data-wechat-connect') ? button : null;
  ui.document.body.appendChild(button);
  const connect = () => ui.window.aichatDesktop.wechatConnectClick('owner','persona','','challenge');
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(connect(), /重新点击微信/);
  ui.fire(button,'click',{isTrusted:true});
  await connect();
  assert.equal(ui.calls.at(-1).command,'desktop_wechat_connect_click');
  await assert.rejects(connect(), /重新点击微信/);
  const send = () => ui.window.aichatDesktop.wechatSubmitClick('owner','persona','session',{recipient:'A',text:'ok',snapshotTime:10});
  await assert.rejects(send(), /请点击直接发送/);
  button.closest = selector => selector.includes('data-wechat-submit') ? button : null;
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(send(), /请点击直接发送/);
  ui.fire(button,'click',{isTrusted:true});
  await send();
  await assert.rejects(send(), /请点击直接发送/);
  await assert.rejects(connect(), /重新点击微信/);
});

test('launch commands are allow-listed and reject the connection shell before reading or acknowledging', () => {
  const source = fs.readFileSync(path.join(app, 'src-tauri/src/app/launch.rs'), 'utf8');
  const permissions = fs.readFileSync(path.join(app, 'src-tauri/permissions/desktop-commands.toml'), 'utf8');
  const startup = fs.readFileSync(path.join(app, 'src-tauri/src/app/startup.rs'), 'utf8');
  const commands = ['desktop_get_launch_intent', 'desktop_acknowledge_launch_intent', 'desktop_wechat_connect_click', 'desktop_show_persona_notification'];
  for (const command of commands) {
    assert.ok(permissions.includes(`"${command}"`));
    assert.ok(startup.includes(`super::launch::${command}`));
  }
  assert.match(source, /verify_main_sender\(window, core\)\?/);
  assert.match(source, /page_connection\.lock\(\)\.unwrap\(\)\.is_shell\(&url\)/);
  assert.match(source, /security::trusted_page/);
  assert.equal((source.match(/intents\.authenticate\(&token\)\?/g) || []).length, commands.length);
  assert.match(startup, /launch_intents\.lock\(\)\.unwrap\(\)\.invalidate_document\(\)/);
});

test('platform registration uses a strict URL-only helper and keeps other installations ownership', () => {
  const plist = fs.readFileSync(path.join(app, 'src-tauri/Info.plist'), 'utf8');
  assert.match(plist, /<key>CFBundleURLSchemes<\/key>\s*<array><string>keepwork-secondbrain<\/string><\/array>/);
  const hooks = fs.readFileSync(path.join(app, 'src-tauri/windows/installer-hooks.nsh'), 'utf8');
  assert.match(hooks, /!macro NSIS_HOOK_POSTINSTALL/);
  assert.match(hooks, /WriteRegStr HKCU "Software\\Classes\\keepwork-secondbrain\\shell\\open\\command" "" '"\$INSTDIR\\\$\{MAINBINARYNAME\}\.exe" --launch-url "%1"'/);
  const uninstall = hooks.slice(hooks.indexOf('!macro NSIS_HOOK_POSTUNINSTALL'));
  assert.match(uninstall, /\$\{If\} \$0 S== '"\$INSTDIR\\\$\{MAINBINARYNAME\}\.exe" --launch-url "%1"'/);
  assert.ok(uninstall.indexOf('${If} $0 S==') < uninstall.indexOf('DeleteRegKey'));
  const main = fs.readFileSync(path.join(app, 'src-tauri/src/main.rs'), 'utf8');
  assert.ok(main.indexOf('"--launch-url"') < main.indexOf('"--stop-mcp"'));
  assert.match(main, /protocol_launch_action\(std::env::args_os\(\)\.skip\(2\)\)/);
});

const compiler = process.env.MAKENSIS || 'C:/Program Files (x86)/NSIS/makensis.exe';
test('Windows protocol registration and ownership-preserving uninstall hooks compile', {
  skip: process.platform !== 'win32' || !fs.existsSync(compiler), timeout: 60000,
}, t => {
  const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-launch-hooks-'));
  t.after(() => fs.rmSync(temp, { recursive: true, force: true }));
  const hooks = path.join(app, 'src-tauri/windows/installer-hooks.nsh');
  const script = path.join(temp, 'setup.nsi');
  fs.writeFileSync(script, `Unicode true
RequestExecutionLevel user
Name "Keepwork launch hook fixture"
OutFile "${path.join(temp, 'Keepwork-launch-hooks-fixture.exe')}"
InstallDir "$TEMP\\Keepwork launch 中文"
!include "LogicLib.nsh"
!define MAINBINARYNAME "Keepwork"
!define MAINBINARYSRCPATH "${process.execPath}"
!define PRODUCTNAME "Keepwork"
!macro CheckIfAppIsRunning executable productName
 DetailPrint "Fixture desktop check"
!macroend
!include "${hooks}"
Section
 !insertmacro NSIS_HOOK_POSTINSTALL
 WriteUninstaller "$INSTDIR\\Uninstall.exe"
SectionEnd
Section "Uninstall"
 !insertmacro NSIS_HOOK_POSTUNINSTALL
SectionEnd
`);
  const result = spawnSync(compiler, ['/WX', '/INPUTCHARSET', 'UTF8', script], {
    encoding: 'utf8', windowsHide: true, timeout: 50000,
  });
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stdout + result.stderr);
  assert.ok(fs.statSync(path.join(temp, 'Keepwork-launch-hooks-fixture.exe')).size > 0);
});

test('Windows WeChat Web shares trusted actions without claiming the Mac window API', async () => {
  const ui=renderer('rust','win32',false,false,{crypto,entryUrl});
  const bridge=ui.window.aichatDesktop;
  assert.equal(bridge.capabilities.wechatWindowsWebVersion,1);
  assert.equal(bridge.capabilities.wechatLoginStateVersion,1);
  await bridge.wechatLoginState(documentId);
  assert.equal(ui.calls.at(-1).args.action.op,'login-state');
  assert.equal(bridge.capabilities.wechatIncomingVersion,1);
  assert.equal(bridge.wechatWeb,undefined);
  assert.equal(bridge.wechatLayout,undefined);
  const button=ui.document.createElement('button');
  button.dataset.wechatAction='allowlist';
  button.closest=selector=>selector.includes('data-wechat-action')?button:null;
  ui.document.body.appendChild(button);
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(bridge.wechatAction(documentId,'allowlist'),/点击/);
  ui.fire(button,'click',{isTrusted:true});
  await bridge.wechatAction(documentId,'allowlist','@fixture','','',['A']);
  assert.equal(ui.calls.at(-1).command,'desktop_wechat_web');
  assert.deepEqual([...ui.calls.at(-1).args.action.allowlist],['A']);
  await assert.rejects(bridge.wechatAction(documentId,'allowlist'),/点击/);
  await bridge.wechatAction(documentId,'stop');
});

test('Mac WeChat Web uses a separate one-shot trusted click', async () => {
  const windows = renderer('rust','win32',false,false,{crypto,entryUrl});
  assert.equal(windows.window.aichatDesktop.wechatWeb,undefined);
  const ui = renderer('rust','darwin',false,false,{crypto,entryUrl});
  const button = ui.document.createElement('button');
  button.closest = selector => selector.includes('data-wechat-web') ? button : null;
  ui.document.body.appendChild(button);
  const bridge = ui.window.aichatDesktop;
  assert.equal(bridge.capabilities.wechatWebVersion,1);
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(bridge.wechatWeb(documentId), /请点击微信网页版/);
  ui.fire(button,'click',{isTrusted:true});
  await bridge.wechatWeb(documentId);
  assert.equal(ui.calls.at(-1).command,'desktop_wechat_web');
  await assert.rejects(bridge.wechatWeb(documentId), /请点击微信网页版/);
  assert.match(fs.readFileSync(path.join(app,'src-tauri/permissions/desktop-commands.toml'),'utf8'), /"desktop_wechat_web"/);
});

test('WeChat Web preview limits visible bubbles and rejects ambiguous and foreign pages', () => {
  const script = fs.readFileSync(path.join(app,'src-tauri/src/wechat_web.js'),'utf8');
  const node = (innerText,top=10) => ({innerText,getBoundingClientRect:()=>({top,bottom:top+100,left:10,right:500,width:490,height:100})});
  const chat = node('');
  chat.querySelectorAll = () => [...Array.from({length:22},(_,i)=>node('line'+i)),node('outside',500)];
  const titles = [node('title')];
  const page = {location:{origin:'https://web.wechat.com'},innerWidth:800,innerHeight:700,getComputedStyle:()=>({visibility:'visible',opacity:'1'}),
    document:{querySelectorAll:selector=>selector.includes('title_name') ? titles : [chat]}};
  const read = () => vm.runInNewContext(script,page);
  assert.equal(read(),['title',...Array.from({length:20},(_,i)=>'line'+(i+2))].join('\n\n'));
  titles.push(node('other'));
  assert.equal(read(),'');
  titles.pop();
  page.location.origin='https://web.wechat.com.example.org';
  assert.equal(read(),'');
});

test('Mac WeChat channel click authorizes one inline open and separate layout updates',async()=>{
  const ui=renderer('rust','darwin',false,false,{crypto,entryUrl});
  const bridge=ui.window.aichatDesktop;
  assert.equal(bridge.capabilities.wechatInlineVersion,1);
  const button=ui.document.createElement('button');
  button.closest=selector=>selector.includes('data-act="wechat"')?button:null;
  ui.document.body.appendChild(button);
  const bounds={x:320,y:75,width:1024,height:740};
  await assert.rejects(bridge.wechatWeb(documentId,bounds), /请点击微信网页版/);
  ui.fire(button,'click',{isTrusted:true});
  await bridge.wechatWeb(documentId,bounds);
  assert.equal(ui.calls.at(-1).command,'desktop_wechat_web');
  await assert.rejects(bridge.wechatWeb(documentId,bounds), /请点击微信网页版/);
  await bridge.wechatLayout(documentId,null);
  assert.equal(ui.calls.at(-1).command,'desktop_wechat_web');
});

test('WeChat Web actions consume only their own trusted clicks and allow cancellation',async()=>{
  const ui=renderer('rust','darwin',false,false,{crypto,entryUrl});
  const bridge=ui.window.aichatDesktop;
  assert.equal(bridge.capabilities.wechatActionVersion,1);
  const button=ui.document.createElement('button');
  button.dataset.wechatAction='send';
  button.closest=selector=>selector.includes('data-wechat-action')?button:null;
  ui.document.body.appendChild(button);
  ui.fire(button,'click',{isTrusted:false});
  await assert.rejects(bridge.wechatAction(documentId,'send','fixture'),/点击/);
  ui.fire(button,'click',{isTrusted:true});
  await assert.rejects(bridge.wechatAction(documentId,'auto','fixture'),/点击/);
  ui.fire(button,'click',{isTrusted:true});
  await bridge.wechatAction(documentId,'send','fixture');
  assert.equal(ui.calls.at(-1).command,'desktop_wechat_web');
  await assert.rejects(bridge.wechatAction(documentId,'send','fixture'),/点击/);
  assert.equal(bridge.capabilities.wechatLoginStateVersion,1);
  assert.equal(bridge.capabilities.wechatLoginEventsVersion,1);
  await bridge.wechatLoginState(documentId);
  assert.equal(ui.calls.at(-1).args.action.op,'login-state');
  await assert.rejects(bridge.wechatAction(documentId,'send','fixture'),/点击/);
  assert.equal(bridge.capabilities.wechatAllowlistVersion,1);
  assert.equal(bridge.capabilities.wechatIncomingVersion,1);
  assert.equal(bridge.capabilities.wechatDiscussionVersion,1);
  assert.equal(bridge.capabilities.wechatMenuCutoutVersion,1);
  assert.equal(bridge.capabilities.wechatBackgroundVersion,undefined);
  button.dataset.wechatAction='allowlist';
  await assert.rejects(bridge.wechatAction(documentId,'allowlist'),/点击/);
  ui.fire(button,'click',{isTrusted:true});
  await bridge.wechatAction(documentId,'allowlist','@fixture','','',['A','Group B']);
  assert.deepEqual([...ui.calls.at(-1).args.action.allowlist],['A','Group B']);
  await bridge.wechatAction(documentId,'background-wait');
  assert.equal(ui.calls.at(-1).args.action.op,'background-wait');
  await bridge.wechatAction(documentId,'stop');
  for(const op of ['discuss','review-send']){
    button.dataset.wechatAction=op;
    await assert.rejects(bridge.wechatAction(documentId,op,'body'),/点击/);
    ui.fire(button,'click',{isTrusted:true});
    await bridge.wechatAction(documentId,op,'body');
    assert.equal(ui.calls.at(-1).args.action.op,op);
    await assert.rejects(bridge.wechatAction(documentId,op,'body'),/点击/);
  }
});
