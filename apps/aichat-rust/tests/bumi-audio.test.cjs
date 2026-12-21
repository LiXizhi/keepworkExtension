const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");

const root = path.resolve(__dirname, "..");
const read = relative => fs.readFileSync(path.join(root, relative), "utf8");
const compile = relative => ts.transpileModule(read(relative), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;

class MockElement extends EventTarget {
  dataset = {};
  value = "";
  textContent = "";
  hidden = false;
  disabled = false;
  children = [];
  tagName = "DIV";
  setAttribute(name, value) { this[name] = value; }
  append(...nodes) { this.children.push(...nodes); }
  replaceChildren(...nodes) { this.children = [...nodes]; }
  click() { if (!this.disabled) this.dispatchEvent(new Event("click")); }
  fire(type, props = {}) {
    this.dispatchEvent(Object.assign(new Event(type, { cancelable: true }), props));
  }
}

function loadAudioHarness({ snapshot, confirmResult = true }) {
  const html = read("bumi-control.html");
  const ids = new Map();
  for (const [tag, name] of html.matchAll(/<([a-z][\w-]*)\b[^>]*>/g)) {
    const id = tag.match(/\bid="([^"]+)"/)?.[1];
    if (!id) continue;
    const el = new MockElement();
    el.id = id;
    el.tagName = name.toUpperCase();
    el.disabled = /\sdisabled\b/.test(tag);
    el.hidden = /\shidden\b/.test(tag);
    const val = tag.match(/\bvalue="([^"]*)"/)?.[1];
    if (val !== undefined) el.value = val;
    ids.set(id, el);
  }
  const document = {
    getElementById: id => ids.get(id) ?? null,
    createElement: tag => {
      const el = new MockElement();
      el.tagName = tag.toUpperCase();
      return el;
    },
  };
  const listeners = new Map();
  const requests = [];
  const state = { snapshot: { ...snapshot }, pending: false, disconnecting: false, error: "" };

  const workspaceMod = { exports: {} };
  const audioMod = { exports: {} };
  const sandbox = {
    document,
    window: { confirm: () => confirmResult },
    Event,
    TextEncoder,
    require(specifier) {
      if (specifier === "./bumi-workspace") return workspaceMod.exports;
      if (specifier === "@tauri-apps/api/event") {
        return {
          listen: async (eventName, handler) => {
            listeners.set(eventName, handler);
            return () => listeners.delete(eventName);
          },
        };
      }
      throw new Error(`Unexpected import: ${specifier}`);
    },
  };

  vm.runInNewContext(`(function(exports, require){${compile("src/bumi-workspace.ts")}\n})`, sandbox)(
    workspaceMod.exports,
    sandbox.require,
  );
  vm.runInNewContext(`(function(exports, require){${compile("src/bumi-audio.ts")}\n})`, sandbox)(
    audioMod.exports,
    sandbox.require,
  );

  let controller;
  const render = () => {
    const locked = state.pending || !state.snapshot.connected || state.disconnecting;
    controller.render(locked);
  };
  controller = audioMod.exports.createBumiAudio({
    volume: ids.get("volume"),
    speech: ids.get("speech-text"),
    render,
    async request(req) {
      requests.push(JSON.parse(JSON.stringify(req)));
      if (req.operation === "send" && req.command.action === "audioList") {
        state.snapshot = { ...state.snapshot, audioFiles: ["hello.wav", "story.mp3"] };
      }
      if (req.operation === "send" && req.command.action === "deleteAudio") {
        state.snapshot = {
          ...state.snapshot,
          audioFiles: (state.snapshot.audioFiles ?? []).filter(f => f !== req.command.filename),
        };
      }
    },
    state,
  });
  controller.initialize();
  render();
  return { ids, state, requests, render, controller, listeners };
}

test("Bumi audio protocol strictly matches NOETIX Run 3.2.2 across BLE and Wi-Fi", () => {
  const ble = read("src-tauri/src/app/bumi/protocol.rs");
  const wifiProto = read("src-tauri/src/app/bumi/wifi_protocol.rs");
  const wifi = read("src-tauri/src/app/bumi/wifi.rs");
  const snapshot = read("src-tauri/src/app/bumi/bluetooth/snapshot.rs");
  const host = read("src-tauri/src/app/bumi.rs");
  const html = read("bumi-control.html");
  const audioTs = read("src/bumi-audio.ts");

  // BLE opcodes: VOICE_TEXT = 0x16 (22), SET_VOLUME = 0x32 (50), DOUBAO_VOICE_CONTROL_RESULT = 0x55 (85)
  assert.ok(ble.includes("vec![0x16]"));
  assert.ok(ble.includes("vec![0x32, percent]"));
  assert.ok(ble.includes("0x55 => \"DOUBAO_VOICE_CONTROL_RESULT\""));
  assert.ok(ble.includes("Command::StopSpeak =>"));
  assert.ok(ble.includes("Command::AudioList"));

  // Wi-Fi JSON commands: tts, tts_stop, set_volume, show_audio_list, play_audio, stop_play, delete_audio, xmly_*
  for (const cmd of [
    '"tts"',
    '"tts_stop"',
    '"set_volume"',
    '"show_audio_list"',
    '"play_audio"',
    '"stop_play"',
    '"delete_audio"',
    '"xmly_play"',
    '"xmly_pause"',
    '"xmly_stop"',
    '"xmly_next"',
    '"xmly_prev"',
    '"audio_list"',
    '"audio_upload_result"',
    '"xmly_return"',
    '"asr_text"',
  ]) {
    assert.ok(wifiProto.includes(cmd), `missing ${cmd} in wifi_protocol.rs`);
  }
  assert.ok(wifiProto.includes("TCP_MSG_TYPE_TXT: u32 = 0"));
  assert.ok(wifiProto.includes("TCP_MSG_TYPE_WAV_BYTE: u32 = 1"));
  assert.ok(wifiProto.includes("TCP_MSG_TYPE_VOICE: u32 = 5"));

  // Targeted audio event delivery & query_audio_list
  assert.ok(wifi.includes('"bumi:audio"'));
  assert.ok(wifi.includes("query_audio_list"));
  assert.ok(snapshot.includes("robot_audio_version: Some(1)"));
  assert.ok(host.includes("robot_audio_version"));
  assert.ok(host.includes("audio_files"));

  // Capability-gated HTML panel & zero innerHTML/localStorage in audio controller
  assert.match(html, /id="audio-panel"[^>]*\bhidden\b/);
  assert.doesNotMatch(audioTs, /localStorage|writeFile|innerHTML/);
});

test("legacy host without robotAudioVersion keeps audio panel hidden without breaking volume or speech", () => {
  const harness = loadAudioHarness({
    snapshot: {
      available: true,
      devices: [],
      connected: { id: "ble-1", name: "NTXB01", rssi: -50 },
      battery: 80,
      status: 2,
      moving: false,
      walkMode: true,
      listening: false,
      transport: "ble",
    },
  });
  assert.equal(harness.ids.get("audio-panel").hidden, true);
  assert.equal(harness.ids.get("volume").disabled, false);
  assert.equal(harness.ids.get("set-volume").disabled, false);
});

test("BLE connection allows bounded TTS and volume while locking Wi-Fi-only audio controls", async () => {
  const harness = loadAudioHarness({
    snapshot: {
      available: true,
      devices: [],
      connected: { id: "ble-1", name: "NTXB01", rssi: -50 },
      battery: 80,
      status: 2,
      moving: false,
      walkMode: true,
      listening: false,
      robotAudioVersion: 1,
      transport: "ble",
      audioFiles: [],
    },
  });

  assert.equal(harness.ids.get("audio-panel").hidden, false);
  assert.equal(harness.ids.get("audio-tts-stop").disabled, true);
  assert.equal(harness.ids.get("audio-list-refresh").disabled, true);
  assert.equal(harness.ids.get("audio-stop-play").disabled, true);
  assert.equal(harness.ids.get("audio-xmly-pause").disabled, true);

  const tts = harness.ids.get("audio-tts-text");
  tts.value = "你好布米";
  tts.fire("input");
  assert.equal(harness.ids.get("audio-tts-bytes").textContent, "12 / 120 字节");
  assert.equal(harness.ids.get("audio-tts-send").disabled, true);
  const enableTts = harness.ids.get("audio-tts-enable");
  enableTts.checked = true;
  enableTts.fire("change");
  assert.equal(harness.ids.get("audio-tts-send").disabled, false);
  harness.ids.get("audio-tts-send").click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), {
    operation: "send",
    command: { action: "speak", text: "你好布米" },
  });
  assert.match(harness.ids.get("audio-status").textContent, /是否播放未知/);

  // Exceeding 120 UTF-8 bytes on BLE disables the send button.
  tts.value = "中".repeat(41);
  tts.fire("input");
  assert.equal(harness.ids.get("audio-tts-send").disabled, true);

  harness.state.snapshot.connectionId = "new-connection";
  harness.render();
  assert.equal(enableTts.checked, false);
  assert.equal(tts.disabled, true);
});

test("Wi-Fi connection enables TTS stop, local robot audio list/play/stop/delete, and Ximalaya playback", async () => {
  const harness = loadAudioHarness({
    snapshot: {
      available: true,
      devices: [],
      connected: { id: "wifi:192.168.1.50", name: "NTXB01", rssi: null },
      battery: 90,
      status: 2,
      moving: false,
      walkMode: true,
      listening: false,
      robotAudioVersion: 1,
      transport: "wifi",
      wifiIp: "192.168.1.50",
      audioFiles: [],
    },
  });

  assert.equal(harness.ids.get("audio-tts-stop").disabled, true);
  assert.equal(harness.ids.get("audio-list-refresh").disabled, false);
  assert.equal(harness.ids.get("audio-stop-play").disabled, false);

  // Stop TTS
  const enableTts = harness.ids.get("audio-tts-enable");
  enableTts.checked = true;
  enableTts.fire("change");
  assert.equal(harness.ids.get("audio-tts-stop").disabled, false);
  harness.ids.get("audio-tts-stop").click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), { operation: "send", command: { action: "stopSpeak" } });

  // Refresh robot local audio list
  harness.ids.get("audio-list-refresh").click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), { operation: "send", command: { action: "audioList" } });

  const list = harness.ids.get("audio-file-list");
  assert.equal(list.children.length, 2);

  // Play first file
  const firstActions = list.children[0].children[1].children;
  firstActions[0].click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), {
    operation: "send",
    command: { action: "playAudio", filename: "hello.wav" },
  });

  // Stop playback
  harness.ids.get("audio-stop-play").click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), { operation: "send", command: { action: "stopAudio" } });

  // Delete second file (with confirm)
  const secondActions = list.children[1].children[1].children;
  secondActions[1].click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), {
    operation: "send",
    command: { action: "deleteAudio", filename: "story.mp3" },
  });
  assert.equal(list.children.length, 1);

  // Ximalaya play & transport controls + xmly_return live update
  const trackInput = harness.ids.get("audio-xmly-track-id");
  const albumInput = harness.ids.get("audio-xmly-album-id");
  const titleInput = harness.ids.get("audio-xmly-track-title");
  trackInput.value = "1001";
  albumInput.value = "2002";
  titleInput.value = "睡前故事";
  trackInput.fire("input");
  assert.equal(harness.ids.get("audio-xmly-play").disabled, false);
  harness.ids.get("audio-xmly-play").click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), {
    operation: "send",
    command: {
      action: "xmlyPlay",
      trackId: "1001",
      albumId: "2002",
      sort: "asc",
      currentTime: 0,
      trackTitle: "睡前故事",
      duration: 0,
    },
  });

  harness.ids.get("audio-xmly-pause").click();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(harness.requests.at(-1), { operation: "send", command: { action: "xmlyPause" } });

  const onAudio = harness.listeners.get("bumi:audio");
  assert.equal(typeof onAudio, "function");
  onAudio({ payload: { kind: "xmly_return", payload: { cmd: "xmly_return", data: { status: "playing" } } } });
  assert.equal(harness.ids.get("audio-xmly-return").hidden, false);
  assert.match(harness.ids.get("audio-xmly-return").textContent, /playing/);
});
