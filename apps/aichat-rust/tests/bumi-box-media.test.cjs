const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");

const read = name => fs.readFileSync(path.join(__dirname, "..", name), "utf8");
const html = read("bumi-control.html");
const source = ts.transpileModule(read("src/bumi-box-media.ts"), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText;
const settle = () => new Promise(resolve => setImmediate(resolve));
const plain = value => JSON.parse(JSON.stringify(value));

class Control extends EventTarget {
  hidden = false;
  disabled = false;
  paused = true;
  value = "50";
  textContent = "";
  getContext() { return { drawImage() {} }; }
  setAttribute(name, value) { this[name] = String(value); }
  getAttribute(name) { return Object.hasOwn(this, name) ? this[name] : null; }
  removeAttribute(name) { delete this[name]; }
  pause() { this.paused = true; this.fire("pause"); }
  play() { this.paused = false; this.fire("play"); return Promise.resolve(); }
  click() { this.fire("click"); }
  fire(type) { this.dispatchEvent(new Event(type)); }
}

function wav(samples = [100, -200, 300]) {
  const bytes = new Uint8Array(44 + samples.length * 2);
  const view = new DataView(bytes.buffer);
  const text = (offset, value) => bytes.set([...value].map(char => char.charCodeAt(0)), offset);
  text(0, "RIFF"); text(8, "WAVEfmt "); text(36, "data");
  view.setUint32(4, bytes.length - 8, true);
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, 16000, true);
  view.setUint32(28, 32000, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  view.setUint32(40, bytes.length - 44, true);
  samples.forEach((sample, index) => view.setInt16(44 + index * 2, sample, true));
  return bytes;
}

function load(options = {}) {
  const fields = new Map();
  for (const [tag, id] of html.matchAll(/<[^>]+\bid="(box-media-[^"]+)"[^>]*>/g)) {
    fields.set(id, Object.assign(new Control(), {
      hidden: /\shidden\b/.test(tag), disabled: /\sdisabled\b/.test(tag),
    }));
  }
  const calls = [];
  const channels = [];
  const revoked = [];
  let identifier = 0;
  let liveInput = {
    active: () => false,
    cancel() {},
    async start() {},
  };
  class Channel {}
  class Decoder {
    static instances = [];
    static async isConfigSupported() { return { supported: options.supported !== false }; }
    constructor(callbacks) { this.callbacks = callbacks; this.state = "unconfigured"; this.decodeQueueSize = 0; Decoder.instances.push(this); }
    configure() { this.state = "configured"; }
    decode(chunk) { this.chunks = (this.chunks || []).concat(chunk); }
    close() { this.state = "closed"; }
  }
  class EncodedVideoChunk { constructor(init) { Object.assign(this, init); } }
  const context = {
    document: {
      getElementById: id => fields.get(id),
      hasFocus: () => true,
      hidden: false,
    },
    window: {
      isSecureContext: true,
      setTimeout,
      clearTimeout,
    },
    navigator: { mediaDevices: { getUserMedia: async () => ({}) } },
    AudioContext: class {},
    OfflineAudioContext: class {
      constructor(channels, _length, rate) {
        assert.equal(channels, 1);
        assert.equal(rate, 16_000);
      }
      async decodeAudioData(bytes) { return options.decodeAudioData(bytes); }
    },
    URL: { createObjectURL: () => "blob:recording", revokeObjectURL: url => revoked.push(url) },
    Blob, Uint8Array, TextDecoder, atob, btoa, console,
    crypto: { randomUUID: () => `stream-${++identifier}` },
    EncodedVideoChunk,
    ...(options.webcodecs === false ? {} : { VideoDecoder: Decoder, VideoFrame: class {} }),
    exports: {},
    require(name) {
      if (name === "./bumi-voice-input") return { createBumiVoiceInput(deps) {
        liveInput = {
          active: () => false,
          cancel() { deps.onPhase("idle", ""); },
          async start() {},
        };
        return liveInput;
      } };
      assert.equal(name, "@tauri-apps/api/core");
      return { Channel, async invoke(command, args) {
        if (command === "bumi_box_audio") {
          const entry = { command, request: args.request, events: args.events };
          calls.push(entry);
          if (entry.request.operation === "start") channels.push(args.events);
          if (options.audio) await options.audio(entry.request);
          return;
        }
        if (command === "bumi_box_save_recording") {
          calls.push({ command, data: args.data });
          return options.save === undefined ? true : options.save;
        }
        assert.equal(command, "bumi_box_camera");
        const entry = { command, enabled: args.enabled, options: args.options, frames: args.frames };
        calls.push(entry);
        if (options.camera) return await options.camera(entry);
        return entry.enabled && entry.options?.preferH264 ? options.encoding || "h264" : "mjpeg";
      } };
    },
  };
  vm.runInNewContext(`(() => { ${source}\nexports.setupBumiBoxMedia = setupBumiBoxMedia; })();`, context);
  const media = context.exports.setupBumiBoxMedia({ camera: true, h264: true, width: 640, height: 480, volume: 50 });
  const field = name => fields.get(`box-media-${name}`);
  return {
    media, calls, channels, field, revoked, Decoder,
    async click(name) { field(name).fire("click"); await settle(); await settle(); },
    async emit(event, session = 0) { channels[session].onmessage(event); await settle(); },
  };
}

test("recording becomes a valid WAV for HTML preview, save, and box-only PCM playback", async () => {
  const ui = load();
  await ui.emit({ type: "recording", wav: Buffer.from(wav()).toString("base64"), seconds: 0.0015 });
  assert.equal(ui.field("preview").src, "blob:recording");
  assert.equal(ui.field("listen").disabled, false);
  assert.match(ui.field("status").textContent, /盒子上回放/);
  await ui.click("listen");
  assert.equal(ui.field("preview").paused, false);
  await ui.click("save");
  const saved = ui.calls.find(call => call.command === "bumi_box_save_recording");
  assert.equal(Buffer.from(saved.data, "base64").equals(Buffer.from(wav())), true);

  await ui.click("play");
  const playing = ui.calls.find(call => call.request?.operation === "play");
  assert.deepEqual(Array.from(playing.request.samples), [100, -200, 300]);
  assert.equal(playing.request.live, false);
  assert.equal(ui.field("preview").paused, true);

  const invalid = wav();
  invalid[22] = 2;
  await ui.emit({ type: "recording", wav: Buffer.from(invalid).toString("base64"), seconds: 1 });
  assert.equal(ui.field("play").disabled, true);
  assert.match(ui.field("status").textContent, /16 kHz 单声道 WAV/);
  ui.media.destroy();
});

test("remote capture keeps manual recording, playback and stop unavailable until released", async () => {
  const ui = load();
  for (const phase of ["starting", "capturing", "stopping"]) {
    await ui.emit({ type: "state", phase, remote: true });
    for (const id of ["record", "stop", "live", "test"]) assert.equal(ui.field(id).disabled, true);
    assert.match(ui.field("status").textContent, /遥控器/);
    assert.doesNotMatch(ui.field("record-time").textContent, /WAV/);
  }
  await ui.emit({ type: "state", phase: "idle" });
  assert.equal(ui.field("record").disabled, false);
  assert.equal(ui.field("save").disabled, true);
  ui.media.destroy();
});

test("recording progress, stopping, and volume confirmation update their controls", async () => {
  const ui = load();
  await ui.click("record");
  assert.equal(ui.calls.at(-1).request.operation, "record");
  assert.equal(ui.calls.at(-1).request.enabled, true);
  await ui.emit({ type: "state", phase: "capturing" });
  await ui.emit({ type: "progress", seconds: 65.4 });
  assert.equal(ui.field("record-time").textContent, "已收音 1:05");
  await ui.click("record");
  assert.equal(ui.calls.at(-1).request.enabled, false);

  ui.field("volume").value = "42";
  ui.field("volume").fire("change");
  await settle();
  assert.equal(ui.field("volume").disabled, true);
  assert.deepEqual(plain(ui.calls.at(-1).request), { operation: "volume", percent: 42 });
  await ui.emit({ type: "volume", percent: 40 });
  assert.equal(ui.field("volume").disabled, true);
  assert.equal(ui.field("volume-value").textContent, "42%");
  assert.equal(ui.field("volume").value, "42");
  await ui.emit({ type: "volume", percent: 42 });
  assert.equal(ui.field("volume").disabled, false);
  assert.equal(ui.field("volume").value, "42");
  assert.match(ui.field("status").textContent, /42%/);
  ui.media.destroy();
});

test("test tone sends 32000 PCM samples and stop interrupts box playback", async () => {
  const ui = load();
  await ui.click("test");
  const request = ui.calls.find(call => call.request?.operation === "play").request;
  assert.equal(request.live, false);
  assert.equal(request.samples.length, 32000);
  await ui.emit({ type: "state", phase: "playing" });
  assert.equal(ui.field("stop").disabled, false);
  await ui.click("stop");
  assert.equal(ui.calls.at(-1).request.operation, "stop");
  ui.media.destroy();
});

test("dance music is decoded locally and saved without starting playback", async () => {
  const decoded = new Float32Array(16_000);
  decoded.set([0.5, -0.5]);
  const ui = load({ decodeAudioData: () => ({
    numberOfChannels: 1, length: decoded.length, getChannelData: () => decoded,
  }) });
  const picker = ui.field("dance-file");
  let picks = 0;
  picker.addEventListener("click", () => { picks++; });
  await ui.click("dance-select");
  assert.equal(picks, 1);
  const name = "G-DRAGON - POWER.mp3";
  picker.files = [{ name, size: 4, type: "audio/mpeg", arrayBuffer: async () => new ArrayBuffer(4) }];
  picker.fire("change");
  await settle();

  const requests = ui.calls.map(call => call.request).filter(request => request.operation !== "start");
  assert.equal(requests.length, 1);
  const saved = requests[0];
  assert.equal(saved.operation, "danceMusicSave");
  assert.equal(saved.name, name);
  const pcm = Buffer.from(saved.data, "base64");
  assert.equal(pcm.length, decoded.length * 2);
  assert.equal(pcm.readInt16LE(0), 16_384);
  assert.equal(pcm.readInt16LE(2), -16_384);

  await ui.emit({ type: "danceMusic", name });
  assert.match(ui.field("dance-status").textContent, /G-DRAGON - POWER\.mp3/);
  assert.equal(ui.field("dance-clear").disabled, false);
  await ui.click("dance-clear");
  assert.deepEqual(plain(ui.calls.at(-1).request), { operation: "danceMusicClear" });
  await ui.emit({ type: "danceMusic", name: null });
  assert.doesNotMatch(ui.field("dance-status").textContent, /POWER/);
  assert.equal(ui.field("dance-clear").disabled, true);
  ui.media.destroy();
});

test("H.264 uses WebCodecs and ignores frames from an obsolete stream", async () => {
  const ui = load();
  await ui.click("camera");
  const enabled = ui.calls.find(call => call.command === "bumi_box_camera" && call.enabled);
  assert.equal(enabled.options.preferH264, true);
  assert.equal(enabled.options.streamId, "stream-1");
  assert.equal(ui.field("codec").textContent, "H.264 · WebCodecs");
  enabled.frames.onmessage({ data: [0, 0, 0, 1, 0x65] });
  assert.equal(ui.Decoder.instances[0].chunks.length, 1);
  assert.equal(ui.Decoder.instances[0].chunks[0].type, "key");
  await ui.click("camera");
  assert.equal(ui.calls.at(-1).enabled, false);
  assert.equal(ui.calls.at(-1).options.streamId, "stream-1");
  enabled.frames.onmessage({ data: [0, 0, 0, 1, 0x65] });
  assert.equal(ui.Decoder.instances[0].chunks.length, 1);
  ui.media.destroy();
});

test("unsupported WebCodecs falls back to MJPEG without starting a native H.264 decoder", async () => {
  const ui = load({ webcodecs: false });
  await ui.click("camera");
  const camera = ui.calls.filter(call => call.command === "bumi_box_camera");
  assert.equal(camera.filter(call => call.enabled).length, 2);
  assert.equal(camera[1].enabled, false);
  assert.equal(camera[2].options.preferH264, false);
  camera[2].frames.onmessage({ jpeg: "fixture-jpeg" });
  assert.equal(ui.field("mjpeg").hidden, false);
  assert.equal(ui.field("mjpeg").src, "data:image/jpeg;base64,fixture-jpeg");
  assert.equal(ui.field("canvas").hidden, true);
  assert.match(ui.field("camera-status").textContent, /已切换为 MJPEG/);
  ui.media.destroy();
});

test("decoder configuration failure falls back once and a stopped stream ignores its late result", async () => {
  const ui = load({ supported: false });
  await ui.click("camera");
  assert.equal(ui.calls.filter(call => call.command === "bumi_box_camera" && call.enabled).length, 2);
  assert.equal(ui.field("codec").textContent, "MJPEG");

  let release;
  const pending = load({ camera: () => new Promise(resolve => { release = resolve; }) });
  const opening = pending.click("camera");
  await settle();
  await pending.click("camera");
  release("h264");
  await opening;
  assert.equal(pending.calls.at(-1).enabled, false);
  assert.equal(pending.calls.at(-1).options.streamId, "stream-1");
  assert.equal(pending.field("stage").hidden, true);
  ui.media.destroy();
  pending.media.destroy();
});

test("disconnect cancels live audio, blocks stale events, and a new session can record", async () => {
  let nativeCancel;
  const ui = load();
  await ui.emit({ type: "state", phase: "capturing" });
  const oldChannel = ui.channels[0];
  ui.media.disconnect();
  oldChannel.onmessage({ type: "recording", wav: Buffer.from(wav()).toString("base64"), seconds: 1 });
  assert.equal(ui.field("listen").disabled, true);
  assert.equal(ui.field("camera").disabled, true);
  ui.media.update({ camera: false, h264: false, volume: 60 });
  await settle();
  assert.equal(ui.channels.length, 2);
  assert.equal(ui.field("camera").disabled, true);
  assert.equal(ui.field("volume").value, "60");
  await ui.click("record");
  assert.equal(ui.calls.at(-1).request.operation, "record");
  assert.equal(ui.calls.at(-1).events, ui.channels[1]);
  assert.equal(nativeCancel, undefined);
  ui.media.destroy();
});

test("live microphone start, PCM blocks, and cancellation stay on the box audio command", async () => {
  let dependencies;
  let active = false;
  const fields = new Map();
  for (const [tag, id] of html.matchAll(/<[^>]+\bid="(box-media-[^"]+)"[^>]*>/g)) {
    fields.set(id, Object.assign(new Control(), { hidden: /\shidden\b/.test(tag), disabled: /\sdisabled\b/.test(tag) }));
  }
  const requests = [];
  class Channel {}
  const context = {
    document: { getElementById: id => fields.get(id), hasFocus: () => true, hidden: false },
    window: { isSecureContext: true, setTimeout, clearTimeout }, navigator: {},
    AudioContext: class {}, crypto: { randomUUID: () => "live" },
    URL: { createObjectURL: () => "", revokeObjectURL() {} }, Blob, Uint8Array, TextDecoder, atob, console,
    exports: {},
    require(name) {
      if (name === "./bumi-voice-input") return { createBumiVoiceInput(deps) {
        dependencies = deps;
        return { active: () => active, async start() {
          active = true;
          await deps.start("live", new Channel());
          deps.send("live", [1, -2]);
          deps.onPhase("recording", deps.captureMessage);
        }, cancel(message = "实时麦克风已停止。") { active = false; void deps.cancel("live"); deps.onPhase("idle", message); } };
      } };
      return { Channel, async invoke(command, args) { requests.push(args.request); } };
    },
  };
  vm.runInNewContext(`(() => { ${source}\nexports.setupBumiBoxMedia = setupBumiBoxMedia; })();`, context);
  const media = context.exports.setupBumiBoxMedia({ camera: false });
  fields.get("box-media-live").fire("click");
  await settle();
  assert.deepEqual(plain(requests[1]), { operation: "play", live: true, samples: [] });
  assert.deepEqual(plain(requests[2]), { operation: "send", samples: [1, -2] });
  assert.match(fields.get("box-media-status").textContent, /盒子正在播放电脑麦克风音频/);
  fields.get("box-media-live").fire("click");
  await settle();
  assert.equal(requests.at(-1).operation, "stop");
  assert.equal(fields.get("box-media-live").getAttribute?.("aria-pressed"), "false");
  media.destroy();
});

test("cancelled saving and early native audio errors leave visible, actionable status", async () => {
  const ui = load({ save: false, audio: request => {
    if (request.operation === "play") throw new Error("盒子音频通道不可用");
  } });
  await ui.emit({ type: "recording", wav: Buffer.from(wav()).toString("base64"), seconds: 1 });
  await ui.click("save");
  assert.equal(ui.field("status").textContent, "已取消保存。");
  await ui.click("play");
  assert.match(ui.field("status").textContent, /音频通道不可用/);
  assert.equal(ui.field("play").disabled, false);
  ui.media.destroy();
});
