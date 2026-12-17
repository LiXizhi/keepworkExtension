const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const ts = require("typescript");

const read = name => fs.readFileSync(path.join(__dirname, "..", name), "utf8");
const html = read("bumi-control.html");
const script = [
  "src/bumi-box-media.ts",
  "src/bumi-box-link.ts",
].map(name => `// ${name}\n(() => {\n${ts.transpileModule(read(name), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText}\n})();`).join("\n");
const settle = () => new Promise(resolve => setImmediate(resolve));

class Control extends EventTarget {
  children = [];
  dataset = {};
  value = "";
  textContent = "";
  replaceChildren(...children) { this.children = children; }
  append(...children) { this.children.push(...children); }
  appendChild(child) { this.children.push(child); return child; }
  click() { if (!this.disabled) this.fire("click"); }
  focus() {}
  setAttribute(name, value) { this[name] = String(value); }
  removeAttribute(name) { delete this[name]; }
  pause() { this.paused = true; }
  play() { this.paused = false; this.fire("play"); return Promise.resolve(); }
  getContext() { return { drawImage() {} }; }
  fire(type) { this.dispatchEvent(new Event(type, { cancelable: true })); }
}

function loadRenderer(respond, audio = async () => null, OfflineAudioContext) {
  const fields = new Map();
  for (const [tag, id] of html.matchAll(/<[^>]+\bid="(box-(?:link|media)-[^"]+|wifi-ssid|wifi-password)"[^>]*>/g)) {
    fields.set(id, Object.assign(new Control(), {
      hidden: /\shidden\b/.test(tag), disabled: /\sdisabled\b/.test(tag),
    }));
  }
  const calls = [];
  const audioCalls = [];
  const cameraCalls = [];
  const pendingPolls = new Map();
  let pollId = 0;
  const pendingTimers = new Map();
  let timerId = 0;
  const window = Object.assign(new Control(), {
    setInterval(callback) { pendingPolls.set(++pollId, callback); return pollId; },
    clearInterval(id) { pendingPolls.delete(id); },
    setTimeout(callback) { pendingTimers.set(++timerId, callback); return timerId; },
    clearTimeout(id) { pendingTimers.delete(id); },
  });
  const document = Object.assign(new Control(), {
    getElementById: id => fields.get(id), createElement: () => new Control(),
  });
  fields.get("box-media-preview").paused = true;
  class Channel {}
  const exports = {};
  vm.runInNewContext(script, {
    exports, document, window,
    URL: { createObjectURL: () => "blob:test-recording", revokeObjectURL() {} },
    Blob, Uint8Array, TextDecoder, TextEncoder, atob, console, OfflineAudioContext,
    crypto: require("node:crypto").webcrypto,
    require(name) {
      if (name === "./bumi-box-media") return exports;
      if (name === "./bumi-voice-input") return {
        createBumiVoiceInput: () => ({ active: () => false, cancel() {}, async start() {} }),
      };
      assert.equal(name, "@tauri-apps/api/core");
      return { Channel, async invoke(command, args) {
        if (command === "bumi_box_camera") {
          cameraCalls.push({ enabled: args.enabled, frames: args.frames, options: args.options });
          return "mjpeg";
        }
        if (command === "bumi_box_audio") {
          audioCalls.push({ request: JSON.parse(JSON.stringify(args.request)), events: args.events });
          return await audio(args.request, args.events);
        }
        assert.equal(command, "bumi_box_link");
        const call = JSON.parse(JSON.stringify(args.request));
        calls.push(call);
        return await respond(call, args.progress);
      } };
    },
  });
  let defaultCredentials = { ssid: "", password: "" };
  let wifiRefreshes = 0;
  const boxLink = exports.setupBumiBoxLink(() => defaultCredentials, () => { wifiRefreshes++; });
  const field = id => fields.get("box-link-" + id);
  const mediaField = id => fields.get("box-media-" + id);
  return {
    calls, audioCalls, cameraCalls, field, mediaField, robotWifiField: id => fields.get("wifi-" + id),
    setDefaultCredentials(ssid, password = "") {
      defaultCredentials = { ssid, password };
      boxLink.syncWifiCredentials();
    },
    wifiRefreshes: () => wifiRefreshes,
    boxCamera: () => window.__keepworkBoxCamera,
    emitAudio(event, session = 0) { audioCalls[session].events.onmessage(event); },
    async fire(id, event, media = false) { (media ? mediaField : field)(id).fire(event); await settle(); },
    async poll() { for (const callback of pendingPolls.values()) callback(); await settle(); },
    async advanceTimers() {
      const callbacks = [...pendingTimers.values()];
      pendingTimers.clear();
      for (const callback of callbacks) callback();
      await settle();
    },
  };
}

const hotspotBox = { ip: "192.168.5.1", port: 8080, id: "8D91", name: "Bumi 8D91", firmware: "1.0.0" };
const routerBox = { ip: "192.168.1.23", port: 8080, id: "8D92", name: "Bumi 8D92" };
const boxHotspot = { ssid: "xiaozhi-box-8D91", rssi: -52, channel: 6, band: "ghz2", security: "open", isBox: true };
const routerNetwork = { ssid: "Home-5G", rssi: -61, channel: 36, band: "ghz5", security: "wpa2", isBox: false };

test("hotspot names need the usage description, location entitlement, and main-thread prompt", () => {
  const plist = read("src-tauri/Info.plist");
  const entitlements = read("src-tauri/entitlements.mac.plist");
  const macScanner = read("src-tauri/src/app/box_wifi_macos.m");
  assert.match(plist, /CFBundleIdentifier/);
  assert.match(plist, /NSLocationUsageDescription/);
  assert.match(plist, /NSLocationWhenInUseUsageDescription/);
  assert.match(entitlements, /com\.apple\.security\.personal-information\.location/);
  assert.match(read("src-tauri/build.rs"), /src\/app\/box_wifi_macos\.m/);
  assert.match(macScanner, /dispatch_get_main_queue\(\)/);
  assert.match(macScanner, /requestWhenInUseAuthorization/);
  assert.doesNotMatch(macScanner, /\[NSDate\s+date\]\s*</);
  assert.match(html, /id="box-link-wifi-scan"/);
  assert.match(html, /<ul id="box-link-wifi-list" class="wifi-list"/);
  assert.match(read("src/bumi-control.css"), /\.wifi-list li\.box \.wifi-name/);
});

test("the video and voice box panel can scan, select and connect independently from BLE", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "scan") return [routerBox, hotspotBox];
    if (operation === "connect") return hotspotBox;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("scan", "click");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "scan"]);
  assert.equal(ui.field("devices").hidden, false);
  assert.ok(ui.field("picker").children.some(option => option.value === hotspotBox.ip));
  ui.field("picker").value = hotspotBox.ip;
  await ui.fire("picker", "change");
  assert.equal(ui.field("ip").value, hotspotBox.ip);
  assert.equal(ui.calls.length, 2);

  await ui.fire("form", "submit");
  assert.equal(ui.calls.at(-1).operation, "connect");
  assert.equal(ui.calls.at(-1).ip, hotspotBox.ip);
  assert.match(ui.field("state").textContent, /已连接/);
  assert.equal(ui.field("disconnect").hidden, false);
});

test("an empty scan leaves manual entry available and a single result fills the address", async () => {
  let discoveries = [];
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "scan") return discoveries;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("scan", "click");
  assert.equal(ui.field("devices").hidden, true);
  assert.equal(ui.field("ip").disabled, false);
  assert.match(ui.field("status").textContent, /手动输入/);

  discoveries = [hotspotBox];
  await ui.fire("scan", "click");
  assert.equal(ui.field("ip").value, hotspotBox.ip);
  assert.equal(ui.field("connect").disabled, false);
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "scan", "scan"]);
});

test("a remembered box reconnects once and stops showing connected when the native link drops", async () => {
  let connected;
  let dropped = false;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {
      last: { ip: routerBox.ip, id: routerBox.id }, connected,
      ...(dropped && { disconnectReason: "盒子网络已中断。" }),
    };
    if (operation === "connect") return connected = routerBox;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "connect"]);
  assert.equal(ui.calls[1].ip, routerBox.ip);
  assert.equal(ui.calls[1].expectedId, routerBox.id);
  assert.match(ui.field("state").textContent, /已连接/);

  connected = undefined;
  dropped = true;
  await ui.poll();
  assert.doesNotMatch(ui.field("state").textContent, /已连接/);
  assert.match(ui.field("status").textContent, /网络已中断/);
  assert.equal(ui.calls.filter(call => call.operation === "connect").length, 1);
});

test("scanning reconnects the remembered box by ID at its new address and respects manual disconnect", async () => {
  const moved = { ...routerBox, ip: "192.168.1.24" };
  const replacement = { ...routerBox, id: "other-box" };
  let found = [replacement];
  const ui = loadRenderer(({ operation, ip }) => {
    if (operation === "status") return { last: { ip: routerBox.ip, id: routerBox.id } };
    if (operation === "scan") return found;
    if (operation === "connect" && ip === routerBox.ip) throw "盒子暂时离线。";
    if (operation === "connect" && ip === moved.ip) return moved;
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("scan", "click");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "connect", "scan"]);

  found = [replacement, moved];
  await ui.fire("scan", "click");
  assert.deepEqual(ui.calls.at(-1), {
    operation: "connect", ip: moved.ip, expectedId: moved.id, key: "", lan: false,
  });
  assert.equal(ui.field("ip").value, moved.ip);
  assert.equal(ui.field("state").dataset.state, "connected");

  await ui.fire("disconnect", "click");
  await ui.fire("scan", "click");
  assert.equal(ui.calls.at(-1).operation, "scan");
  assert.equal(ui.field("state").dataset.state, "offline");
});

test("a remembered protected box waits for a key and a failed connection can be retried", async () => {
  let attempts = 0;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { last: { ip: hotspotBox.ip, id: hotspotBox.id, requiresKey: true } };
    if (operation === "scan") return [hotspotBox];
    if (operation === "connect") {
      if (++attempts === 1) throw "盒子拒绝了配对密钥。";
      return hotspotBox;
    }
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.equal(ui.field("ip").value, hotspotBox.ip);
  assert.equal(ui.field("key").value, "");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status"]);

  await ui.fire("scan", "click");
  assert.equal(ui.calls.at(-1).operation, "scan");
  ui.field("key").value = "wrong-test-key";
  await ui.fire("form", "submit");
  assert.equal(ui.calls.at(-1).key, "wrong-test-key");
  assert.match(ui.field("status").textContent, /拒绝了配对密钥/);
  assert.equal(ui.field("connect").disabled, false);
  assert.doesNotMatch(ui.field("state").textContent, /已连接/);

  ui.field("key").value = "correct-test-key";
  await ui.fire("form", "submit");
  assert.equal(ui.calls.at(-1).key, "correct-test-key");
  assert.match(ui.field("state").textContent, /已连接/);
  await ui.fire("disconnect", "click");
  assert.equal(ui.calls.at(-1).operation, "disconnect");
  assert.doesNotMatch(ui.field("state").textContent, /已连接/);
});

test("cancelling a pending connection ignores a late reply and allows another attempt", async () => {
  let resolveConnection;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "connect") return new Promise(resolve => { resolveConnection = resolve; });
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  ui.field("ip").value = routerBox.ip;
  await ui.fire("form", "submit");
  assert.equal(ui.field("cancel").hidden, false);
  await ui.fire("cancel", "click");
  resolveConnection(routerBox);
  await settle();
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "connect", "disconnect"]);
  assert.match(ui.field("status").textContent, /已取消/);
  assert.doesNotMatch(ui.field("state").textContent, /已连接/);
  assert.equal(ui.field("connect").disabled, false);
});

test("an empty address lets the desktop search the network before connecting", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "connect") return routerBox;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  ui.field("ip").value = "999.1.1.1";
  await ui.fire("form", "submit");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status"]);
  assert.match(ui.field("status").textContent, /请输入盒子的 IPv4 地址/);

  ui.field("ip").value = "";
  await ui.fire("form", "submit");
  const call = ui.calls.at(-1);
  assert.equal(call.operation, "connect");
  assert.equal(call.lan, true);
  assert.ok(!("ip" in call));
  assert.match(ui.field("state").textContent, /已连接/);
});

test("a box that moved to another network is searched for and connected at its new address", async () => {
  const moved = { ...routerBox, id: hotspotBox.id };
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { last: { ip: hotspotBox.ip, id: hotspotBox.id } };
    if (operation === "connect") return moved;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "connect"]);
  assert.equal(ui.calls[1].ip, hotspotBox.ip);
  assert.equal(ui.calls[1].expectedId, hotspotBox.id);
  assert.equal(ui.calls[1].lan, true);
  assert.match(ui.field("state").textContent, /已连接/);
  assert.match(ui.field("details").textContent, /192\.168\.1\.23:8080/);
});

test("a stale address with several boxes on the network asks which one to connect to", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { last: { ip: hotspotBox.ip, id: hotspotBox.id } };
    if (operation === "connect") return [routerBox, { ...hotspotBox, ip: "192.168.1.40", id: "8D93" }];
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.equal(ui.field("devices").hidden, false);
  assert.equal(ui.field("ip").value, "");
  assert.match(ui.field("status").textContent, /^无法访问盒子 192\.168\.5\.1。局域网中有 2 个盒子，请选择后连接。$/);
  assert.doesNotMatch(ui.field("state").textContent, /已连接/);
  assert.equal(ui.field("connect").disabled, false);

  ui.field("picker").value = routerBox.ip;
  await ui.fire("picker", "change");
  await ui.fire("form", "submit");
  assert.equal(ui.calls.at(-1).ip, routerBox.ip);
  assert.equal(ui.calls.at(-1).expectedId, routerBox.id);
  assert.equal(ui.calls.at(-1).lan, true);
});

test("the box panel lists nearby hotspots and points at the box hotspot", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "scanWifi") return [boxHotspot, routerNetwork];
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.equal(ui.field("wifi").hidden, true);
  await ui.fire("wifi-scan", "click");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "scanWifi"]);
  assert.equal(ui.field("wifi").hidden, false);
  assert.equal(ui.field("wifi-title").textContent, "附近 Wi-Fi 热点（2）");
  const [box, router] = ui.field("wifi-list").children;
  assert.equal(box.className, "box");
  assert.deepEqual(box.children.map(child => child.textContent), [
    "xiaozhi-box-8D91", "盒子热点 · 强 -52 dBm · 开放 · 2.4G 通道 6",
  ]);
  assert.equal(router.className, "");
  assert.deepEqual(router.children.map(child => child.textContent), [
    "Home-5G", "中 -61 dBm · WPA2 · 5G 通道 36",
  ]);
  assert.match(ui.field("status").textContent, /^发现盒子热点 xiaozhi-box-8D91（信号强）。.*扫描设备/);
  assert.equal(ui.field("wifi-scan").disabled, false);
  assert.equal(ui.field("connect").disabled, false);
});

test("hotspot results explain when no box hotspot is in range and refresh on a new scan", async () => {
  let found = [];
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "scanWifi") return found;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("wifi-scan", "click");
  assert.equal(ui.field("wifi").hidden, true);
  assert.match(ui.field("status").textContent, /未发现 Wi-Fi 热点/);

  found = [routerNetwork];
  await ui.fire("wifi-scan", "click");
  assert.equal(ui.field("wifi").hidden, false);
  assert.match(ui.field("status").textContent, /发现 1 个 Wi-Fi 热点，未发现 xiaozhi-box 热点/);
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "scanWifi", "scanWifi"]);

  found = [boxHotspot, { ...boxHotspot, ssid: "xiaozhi-box-2A00", rssi: -88 }];
  await ui.fire("wifi-scan", "click");
  assert.match(ui.field("status").textContent, /发现 2 个盒子热点/);
});

test("a denied hotspot scan reports the reason and keeps box connection controls available", async () => {
  let scans = 0;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "scanWifi") {
      if (++scans > 1) throw "读取热点名称需要定位权限。请在系统设置中允许 Keepwork。";
      return [routerNetwork];
    }
    if (operation === "scan") return [];
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("wifi-scan", "click");
  assert.equal(ui.field("wifi").hidden, false);
  await ui.fire("wifi-scan", "click");
  assert.equal(ui.field("wifi").hidden, true);
  assert.match(ui.field("status").textContent, /需要定位权限/);
  await ui.fire("scan", "click");
  assert.equal(ui.calls.at(-1).operation, "scan");
  assert.match(ui.field("status").textContent, /手动输入/);
  assert.doesNotMatch(ui.field("state").textContent, /处理中|已连接/);
});

test("a pending hotspot scan can be cancelled and ignores its late reply", async () => {
  let resolveScan;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "scanWifi") return new Promise(resolve => { resolveScan = resolve; });
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("wifi-scan", "click");
  assert.equal(ui.field("wifi-scan").disabled, true);
  assert.equal(ui.field("cancel").hidden, false);
  await ui.fire("scan", "click");
  assert.equal(ui.calls.length, 2);
  await ui.fire("cancel", "click");
  resolveScan([boxHotspot]);
  await settle();
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "scanWifi", "disconnect"]);
  assert.match(ui.field("status").textContent, /已取消/);
  assert.equal(ui.field("wifi").hidden, true);
  assert.equal(ui.field("wifi-scan").disabled, false);
});

const bleBox = { id: "ble-box-1", name: "BUMI_001122338D91" };

test("the offline box prefills Wi-Fi as network info arrives and preserves provisioning edits", async () => {
  for (const editedField of ["ble-ssid", "ble-password"]) {
    const ui = loadRenderer(({ operation }) => {
      if (operation === "status") return { bleProvisionVersion: 1 };
      if (operation === "bleScan") return [bleBox];
      assert.fail(`Unexpected operation ${operation}`);
    });
    ui.setDefaultCredentials("Saved network", "saved-password");
    await settle();
    assert.equal(ui.field("ble-ssid").value, "Saved network");
    assert.equal(ui.field("ble-password").value, "saved-password");
    ui.field("ble").open = true;
    await ui.fire("ble", "toggle");
    assert.equal(ui.wifiRefreshes(), 1);
    ui.setDefaultCredentials("Current network");
    assert.equal(ui.field("ble-ssid").value, "Current network");
    assert.equal(ui.field("ble-password").value, "");
    ui.setDefaultCredentials("Current network", "current-password");
    assert.equal(ui.field("ble-password").value, "current-password");
    await ui.fire("ble-scan", "click");
    ui.field(editedField).value = editedField === "ble-ssid" ? "" : "typed-password";
    await ui.fire(editedField, "input");
    ui.setDefaultCredentials("Changed network", "changed-password");
    assert.equal(ui.field("ble-ssid").value, editedField === "ble-ssid" ? "" : "Current network");
    assert.equal(ui.field("ble-password").value, editedField === "ble-password" ? "typed-password" : "");
    assert.deepEqual(ui.calls.map(call => call.operation), ["status", "bleScan"]);
  }
});

test("box provisioning can reuse the current Bumi Wi-Fi fields before explicit submission", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { bleProvisionVersion: 1 };
    if (operation === "bleScan") return [bleBox];
    if (operation === "bleProvision") return null;
    if (operation === "scan") return [];
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.equal(ui.field("ble-use-bumi-wifi").disabled, true);
  await ui.fire("ble-scan", "click");
  ui.field("ble-picker").value = bleBox.id;
  await ui.fire("ble-picker", "change");

  ui.field("ble-ssid").value = "Manual network";
  await ui.fire("ble-ssid", "input");
  ui.field("ble-password").value = "manual-password";
  await ui.fire("ble-password", "input");
  await ui.fire("ble-use-bumi-wifi", "click");
  assert.equal(ui.field("ble-ssid").value, "Manual network");
  assert.equal(ui.field("ble-password").value, "manual-password");

  ui.robotWifiField("ssid").value = "Open network";
  await ui.fire("ble-use-bumi-wifi", "click");
  assert.equal(ui.field("ble-ssid").value, "Open network");
  assert.equal(ui.field("ble-password").value, "");

  ui.robotWifiField("ssid").value = "Bumi network";
  ui.robotWifiField("password").value = " test password ";
  await ui.fire("ble-use-bumi-wifi", "click");
  assert.equal(ui.field("ble-ssid").value, "Bumi network");
  assert.equal(ui.field("ble-password").value, " test password ");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "bleScan"]);

  ui.field("ble-ssid").value = "Other network";
  await ui.fire("ble-ssid", "input");
  assert.equal(ui.field("ble-password").value, "");
  await ui.fire("ble-use-bumi-wifi", "click");
  await ui.fire("ble-form", "submit");
  assert.deepEqual(ui.calls.find(call => call.operation === "bleProvision"), {
    operation: "bleProvision", deviceId: bleBox.id, ssid: "Bumi network", password: " test password ",
  });
  assert.equal(ui.field("ble-password").value, "");
});
const otherBleBox = { id: "ble-box-2", name: "BUMI_001122338D92" };

test("box provisioning is hidden on old or unknown native capabilities while LAN scanning works", async () => {
  for (const snapshot of [{}, { bleProvisionVersion: 2 }]) {
    const ui = loadRenderer(({ operation }) => {
      if (operation === "status") return snapshot;
      if (operation === "scan") return [routerBox];
      assert.fail(`Unexpected operation ${operation}`);
    });
    await settle();
    assert.equal(ui.field("ble").hidden, true);
    await ui.fire("ble-scan", "click");
    await ui.fire("scan", "click");
    assert.deepEqual(ui.calls.map(call => call.operation), ["status", "scan"]);
    assert.equal(ui.field("ip").value, routerBox.ip);
  }
});

test("BluFi provisions the selected box and waits for explicit LAN selection after confirmation", async () => {
  let confirmWifi;
  let rejectWifi;
  let firstConnect = true;
  let lanScans = 0;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {
      bleProvisionVersion: 1, extraField: true, last: { ip: routerBox.ip, id: routerBox.id },
    };
    if (operation === "bleScan") return [bleBox, otherBleBox];
    if (operation === "bleProvision") return new Promise((resolve, reject) => {
      confirmWifi = resolve;
      rejectWifi = reject;
    });
    if (operation === "scan") return ++lanScans === 3 ? [routerBox] : [];
    if (operation === "connect") {
      if (firstConnect) {
        firstConnect = false;
        throw "盒子暂时离线。";
      }
      return routerBox;
    }
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.equal(ui.field("ble").hidden, false);
  await ui.fire("ble-scan", "click");
  const picker = ui.field("ble-picker");
  assert.ok(picker.children.some(option => option.value === bleBox.id && option.textContent.includes(bleBox.name)));
  assert.ok(picker.children.some(option => option.value === otherBleBox.id));
  ui.field("ble-ssid").value = "  教室 Wi-Fi  ";
  ui.field("ble-password").value = " test password ";
  await ui.fire("ble-form", "submit");
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "connect", "bleScan"]);

  picker.value = otherBleBox.id;
  await ui.fire("ble-picker", "change");
  await ui.fire("ble-form", "submit");
  assert.deepEqual(ui.calls.at(-1), {
    operation: "bleProvision", deviceId: otherBleBox.id, ssid: "  教室 Wi-Fi  ", password: " test password ",
  });
  const provisionRequest = ui.calls.at(-1);
  assert.equal(ui.field("ble-password").value, " test password ");
  assert.equal(ui.field("ble-password").disabled, true);
  assert.equal(ui.field("scan").disabled, true);
  assert.equal(ui.calls.some(call => call.operation === "scan"), false);

  rejectWifi("盒子未能连接 Wi-Fi。");
  await settle();
  assert.match(ui.field("status").textContent, /未能连接/);
  assert.equal(ui.field("ble-password").value, " test password ");
  assert.equal(ui.field("ble-password").disabled, false);
  assert.equal(ui.field("ble-provision").disabled, false);
  await ui.fire("ble-form", "submit");
  assert.deepEqual(ui.calls.at(-1), provisionRequest);

  confirmWifi(null);
  await settle();
  assert.equal(ui.field("ble-password").value, "");
  assert.deepEqual(ui.calls.map(call => call.operation), [
    "status", "connect", "bleScan", "bleProvision", "bleProvision", "scan", "scan", "scan",
  ]);
  assert.match(ui.field("log").textContent, /第 3 轮发现盒子 192\.168\.1\.23:8080/);
  assert.equal(ui.field("devices").hidden, false);
  assert.equal(ui.field("ip").value, "");
  assert.equal(ui.field("picker").value, "");
  assert.doesNotMatch(ui.field("state").textContent, /已连接/);
  await ui.fire("form", "submit");
  assert.equal(ui.calls.at(-1).operation, "scan");

  ui.field("picker").value = routerBox.ip;
  await ui.fire("picker", "change");
  await ui.fire("form", "submit");
  assert.equal(ui.calls.at(-1).expectedId, routerBox.id);
  assert.equal(ui.calls.at(-1).ip, routerBox.ip);
  assert.equal(ui.calls.at(-1).lan, false);
  assert.match(ui.field("state").textContent, /已连接/);
});

test("cancelling BluFi provisioning discards a late confirmation and keeps LAN available", async () => {
  let confirmWifi;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { bleProvisionVersion: 1 };
    if (operation === "bleScan") return [bleBox];
    if (operation === "bleProvision") return new Promise(resolve => { confirmWifi = resolve; });
    if (operation === "bleCancel") return null;
    if (operation === "scan") return [];
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("ble-scan", "click");
  ui.field("ble-picker").value = bleBox.id;
  await ui.fire("ble-picker", "change");
  ui.field("ble-ssid").value = "Open network";
  await ui.fire("ble-form", "submit");
  assert.equal(ui.calls.at(-1).password, "");
  assert.equal(ui.field("cancel").hidden, false);
  await ui.fire("cancel", "click");
  confirmWifi(null);
  await settle();
  assert.deepEqual(ui.calls.map(call => call.operation), ["status", "bleScan", "bleProvision", "bleCancel"]);
  assert.match(ui.field("status").textContent, /已取消/);
  assert.equal(ui.field("scan").disabled, false);
  await ui.fire("scan", "click");
  assert.equal(ui.calls.at(-1).operation, "scan");
});

test("the box panel shows live BluFi progress and retains the failure for retry", async () => {
  let progress;
  let rejectWifi;
  const ui = loadRenderer(({ operation }, channel) => {
    if (operation === "status") return { bleProvisionVersion: 1, bleProvisionProgress: true };
    if (operation === "bleScan") return [bleBox];
    if (operation === "bleProvision") {
      progress = channel;
      return new Promise((_, reject) => { rejectWifi = reject; });
    }
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("ble-scan", "click");
  ui.field("ble-picker").value = bleBox.id;
  await ui.fire("ble-picker", "change");
  ui.field("ble-ssid").value = "Wi-Fi";
  ui.field("ble-password").value = "test secret";
  await ui.fire("ble-form", "submit");
  assert.equal(ui.field("log-panel").open, true);
  progress.onmessage("蓝牙写入成功");
  assert.match(ui.field("log").textContent, /蓝牙写入成功/);
  rejectWifi("盒子未能连接 Wi-Fi（状态 1，原因码 201）。");
  await settle();
  progress.onmessage("迟到的蓝牙日志");
  assert.match(ui.field("log").textContent, /蓝牙写入成功[\s\S]*原因码 201/);
  assert.doesNotMatch(ui.field("log").textContent, /test secret|迟到的蓝牙日志/);
  assert.equal(ui.field("ble-password").value, "test secret");
});

test("send-only provisioning checks the LAN ten times before sending settings again", async () => {
  let connects = 0;
  const progressChannels = [];
  const ui = loadRenderer(({ operation }, progress) => {
    if (operation === "status") {
      return { bleProvisionVersion: 1, bleProvisionProgress: true, bleProvisionSendOnly: true };
    }
    if (operation === "bleScan") return [bleBox];
    if (operation === "bleProvision") {
      progressChannels.push(progress);
      return null;
    }
    if (operation === "connect") {
      if (++connects <= 10) throw "盒子暂时离线。";
      return routerBox;
    }
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("ble-scan", "click");
  ui.field("ble-picker").value = bleBox.id;
  ui.field("ble-ssid").value = "Wi-Fi";
  ui.field("ble-password").value = " test password ";
  ui.field("ip").value = routerBox.ip;
  await ui.fire("ble-form", "submit");
  assert.equal(ui.field("ble-password").value, " test password ");
  for (let retry = 1; retry < 10; retry++) await ui.advanceTimers();
  assert.deepEqual(ui.calls.map(call => call.operation), [
    "status", "bleScan", "bleProvision", ...Array(10).fill("connect"), "bleProvision", "connect",
  ]);
  assert.deepEqual(ui.calls[2], ui.calls.at(-2));
  assert.equal(ui.calls[2].sendOnly, true);
  assert.equal(ui.calls[2].password, " test password ");
  assert.notEqual(progressChannels[0], progressChannels[1]);
  assert.deepEqual(ui.calls.at(-1), {
    operation: "connect", ip: routerBox.ip, key: "", lan: true, provisionedName: bleBox.name,
  });
  assert.equal(ui.field("ble-password").value, "");
  assert.match(ui.field("state").textContent, /已连接/);
});

test("cancelling LAN verification prevents another connection or provisioning round", async () => {
  let rejectConnection;
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { bleProvisionVersion: 1, bleProvisionSendOnly: true };
    if (operation === "bleScan") return [bleBox];
    if (operation === "bleProvision" || operation === "disconnect") return null;
    if (operation === "connect") return new Promise((_, reject) => { rejectConnection = reject; });
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("ble-scan", "click");
  ui.field("ble-picker").value = bleBox.id;
  ui.field("ble-ssid").value = "Wi-Fi";
  await ui.fire("ble-form", "submit");
  await ui.fire("cancel", "click");
  rejectConnection("盒子暂时离线。");
  await settle();
  await ui.advanceTimers();
  assert.deepEqual(ui.calls.map(call => call.operation), [
    "status", "bleScan", "bleProvision", "connect", "disconnect",
  ]);
  assert.match(ui.field("status").textContent, /已取消/);
});

test("a connected xiaozhi box camera is offered under its device name and can be opened", async () => {
  const box = { ...hotspotBox, name: "xiaozhi-box", camera: true };
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "connect") return box;
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  assert.equal(ui.boxCamera().current(), null);
  ui.field("ip").value = box.ip;
  await ui.fire("form", "submit");
  assert.equal(ui.boxCamera().current().label, "xiaozhi-box");

  const seen = [];
  const stop = await ui.boxCamera().open(
    jpeg => seen.push(jpeg),
    reason => seen.push(reason),
  );
  assert.equal(ui.cameraCalls.at(-1).enabled, true);
  assert.equal(ui.cameraCalls.at(-1).options, undefined);
  const frames = ui.cameraCalls.at(-1).frames;
  frames.onmessage({ jpeg: "frame" });
  frames.onmessage({ ended: "盒子摄像头已断开。" });
  assert.deepEqual(seen, ["frame", "盒子摄像头已断开。"]);
  stop();
  await settle();
  assert.equal(ui.cameraCalls.at(-1).enabled, false);
  assert.equal(ui.cameraCalls.at(-1).options, undefined);
  frames.onmessage({ jpeg: "late" });
  assert.deepEqual(seen, ["frame", "盒子摄像头已断开。"]);

  await ui.fire("disconnect", "click");
  assert.equal(ui.boxCamera().current(), null);
});

test("box microphone relay stays hidden while playback keeps its stop button", () => {
  const sections = html.split('<div class="box-audio-section"');
  const relay = sections.find(section => section.includes('id="box-media-live"'));
  const playback = sections.find(section => section.includes('id="box-media-play-file"'));
  assert.match(relay, /^[^>]*\bhidden\b[^>]*>\s*<h4>电脑麦克风<\/h4>/);
  assert.doesNotMatch(playback, /^[^>]*\bhidden\b/);
  assert.match(playback, /id="box-media-stop"/);
});

test("box test audio can stop and its volume waits for the requested readback", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { connected: { ...routerBox, volume: 55 } };
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  }, async request => {
    if (request.operation === "volume") await settle();
    return null;
  });
  await settle();
  assert.equal(ui.audioCalls[0].request.operation, "start");
  assert.equal(ui.mediaField("volume").value, "55");
  assert.equal(ui.mediaField("volume-value").textContent, "55%");
  assert.equal(ui.mediaField("test").disabled, false);
  assert.equal(ui.mediaField("stop").disabled, true);

  await ui.fire("test", "click", true);
  const play = ui.audioCalls.find(call => call.request.operation === "play");
  assert.equal(play.request.live, false);
  assert.equal(play.request.samples.length, 32_000);
  assert.ok(play.request.samples.some(sample => sample !== 0));
  assert.match(html, /id="box-media-test"[^>]*>盒子试音<\/button>/);
  assert.match(html, /id="box-media-play"[^>]*>盒子播放<\/button>/);
  assert.match(read("src/bumi-box-media.ts"), /盒子正在播放电脑麦克风音频/);
  // The native command reports playback through its audio event channel.
  ui.emitAudio({ type: "state", phase: "playing", message: "盒子正在播放…" });
  assert.equal(ui.mediaField("stop").disabled, false);
  assert.equal(ui.mediaField("test").disabled, true);
  await ui.fire("stop", "click", true);
  assert.equal(ui.audioCalls.at(-1).request.operation, "stop");
  ui.emitAudio({ type: "state", phase: "idle", message: "音频操作已停止。" });
  assert.equal(ui.mediaField("test").disabled, false);
  assert.match(ui.mediaField("status").textContent, /已停止/);

  ui.mediaField("volume").value = "28";
  await ui.fire("volume", "input", true);
  assert.equal(ui.mediaField("volume-value").textContent, "28%");
  await ui.fire("volume", "change", true);
  const request = ui.audioCalls.at(-1).request;
  assert.deepEqual(request, { operation: "volume", percent: 28 });
  assert.equal(ui.mediaField("volume").disabled, true);
  ui.emitAudio({ type: "volume", percent: 55 });
  assert.equal(ui.mediaField("volume").value, "28");
  assert.equal(ui.mediaField("volume").disabled, true);
  assert.doesNotMatch(ui.mediaField("status").textContent, /已设置为/);
  ui.emitAudio({ type: "volume", percent: 28 });
  await settle();
  assert.match(ui.mediaField("status").textContent, /已设置为 28%/);
  assert.equal(ui.mediaField("volume").disabled, false);
  assert.equal(ui.mediaField("volume-value").textContent, "28%");
  assert.equal(ui.audioCalls.some(call => call.request.command?.action === "volume"), false);

  ui.emitAudio({ type: "state", phase: "playing" });
  await ui.fire("disconnect", "click");
  ui.emitAudio({ type: "state", phase: "playing" });
  assert.equal(ui.mediaField("status").textContent, "");
  assert.equal(ui.mediaField("test").disabled, true);
  assert.equal(ui.mediaField("volume").disabled, true);
});

test("a selected audio file plays on the box without a prior recording", async () => {
  const bytes = new ArrayBuffer(8);
  const samples = Float32Array.of(-1, -0.5, 0, 0.5, 1);
  const stereo = { numberOfChannels: 2, length: samples.length, sampleRate: 16_000 };
  let servedPcm = false;
  class AudioContext {
    constructor(channels, length, rate) {
      assert.equal(channels, 1);
      assert.equal(rate, 16_000);
      this.length = length;
      this.destination = {};
    }
    async decodeAudioData(data) {
      assert.equal(data, bytes);
      return stereo;
    }
    createBufferSource() {
      const destination = this.destination;
      return {
        buffer: null,
        connect(target) { assert.equal(target, destination); },
        start() { assert.equal(this.buffer, stereo); },
      };
    }
    async startRendering() {
      assert.equal(this.length, samples.length);
      servedPcm = true;
      return { getChannelData(channel) { assert.equal(channel, 0); return samples; } };
    }
  }
  const ui = loadRenderer(() => ({ connected: routerBox }), async (request, events) => {
    if (request.operation === "fileStart") events.onmessage({ type: "state", phase: "playing", message: "盒子正在播放…" });
    if (request.operation === "fileStop") events.onmessage({ type: "state", phase: "idle", message: "音频操作已停止。" });
  }, AudioContext);
  await settle();
  const input = ui.mediaField("file");
  let pickerOpened = false;
  input.addEventListener("click", () => { pickerOpened = true; });
  assert.equal(ui.mediaField("play").disabled, true);
  assert.equal(ui.mediaField("play-file").disabled, false);
  await ui.fire("play-file", "click", true);
  assert.equal(pickerOpened, true);
  await ui.fire("file", "change", true);
  assert.deepEqual(ui.audioCalls.map(call => call.request.operation), ["start"]);

  await ui.fire("play-file", "click", true);
  input.files = [{ name: "test.wav", size: bytes.byteLength, arrayBuffer: async () => bytes }];
  input.value = "test.wav";
  await ui.fire("file", "change", true);
  assert.equal(input.value, "");
  assert.equal(servedPcm, true);
  const { streamId } = ui.audioCalls[1].request;
  assert.ok(streamId);
  assert.deepEqual(ui.audioCalls.slice(1).map(call => call.request), [
    { operation: "fileStart", streamId },
    { operation: "fileChunk", streamId, samples: [-32_768, -16_384, 0, 16_384, 32_767] },
    { operation: "fileFinish", streamId },
  ]);
  assert.equal(ui.mediaField("play").disabled, true);
  assert.equal(ui.mediaField("play-file").disabled, true);
  assert.equal(ui.mediaField("stop").disabled, false);
  assert.match(ui.mediaField("file-status").textContent, /盒子正在播放/);
  await ui.fire("stop", "click", true);
  assert.deepEqual(ui.audioCalls.at(-1).request, { operation: "fileStop", streamId });
  assert.equal(ui.mediaField("play-file").disabled, false);
  assert.match(ui.mediaField("file-status").textContent, /已停止/);
});

test("the box file player pauses and seeks from the reported playback position", async () => {
  const pcm = new Float32Array(2 * 16_000);
  pcm[0] = 0.25;
  pcm[0.3 * 16_000] = -1;
  pcm[0.6 * 16_000] = 0.5;
  pcm[1.4 * 16_000] = 1;
  let decodes = 0;
  class AudioContext {
    async decodeAudioData() {
      decodes++;
      return { length: pcm.length, sampleRate: 16_000, numberOfChannels: 1, getChannelData: () => pcm };
    }
  }
  let stopSamples = 0.6 * 16_000;
  let holdStop = false;
  let deferStopEvents = false;
  let acceptStop;
  const ui = loadRenderer(() => ({ connected: routerBox }), async (request, events) => {
    const { operation, streamId } = request;
    if (operation === "fileStart") {
      events.onmessage({ type: "state", phase: "playing", fileStreamId: streamId, message: "盒子正在播放…" });
    }
    if (operation === "fileStop") {
      if (holdStop) await new Promise(resolve => { acceptStop = resolve; });
      if (!deferStopEvents) {
        events.onmessage({ type: "state", phase: "idle", fileStreamId: streamId });
        events.onmessage({ type: "fileEnded", streamId, samples: stopSamples, completed: false });
      }
      return stopSamples;
    }
  }, AudioContext);
  const player = ui.mediaField("file-player");
  const position = ui.mediaField("file-position");
  const toggle = ui.mediaField("file-toggle");
  const starts = () => ui.audioCalls.filter(call => call.request.operation === "fileStart").map(call => call.request.streamId);
  const firstSample = streamId => ui.audioCalls.find(call =>
    call.request.operation === "fileChunk" && call.request.streamId === streamId).request.samples[0];
  const report = (streamId, samples) => ui.emitAudio({ type: "fileProgress", streamId, samples });
  const seek = async seconds => {
    position.value = String(seconds);
    await ui.fire("file-position", "input", true);
    await ui.fire("file-position", "change", true);
  };

  await settle();
  assert.equal(player.hidden, true);
  await ui.fire("play-file", "click", true);
  ui.mediaField("file").files = [{
    name: "seekable.m4a", size: 1, arrayBuffer: async () => new ArrayBuffer(1),
  }];
  await ui.fire("file", "change", true);
  assert.equal(player.hidden, false);
  assert.equal(Number(position.max), 2);
  assert.match(toggle.textContent, /暂停/);
  const [original] = starts();
  assert.equal(firstSample(original), 8_192);
  assert.equal(ui.audioCalls.at(-1).request.operation, "fileFinish");
  assert.equal(Number(position.value), 0);
  report(original, 0.4 * 16_000);
  assert.equal(Number(position.value), 0.4);

  await ui.fire("file-toggle", "click", true);
  assert.deepEqual(ui.audioCalls.at(-1).request, { operation: "fileStop", streamId: original });
  assert.equal(Number(position.value), 0.6);
  assert.match(toggle.textContent, /播放/);
  await ui.fire("file-toggle", "click", true);
  const [, resumed] = starts();
  assert.notEqual(resumed, original);
  assert.equal(firstSample(resumed), 16_384);
  report(original, 1.2 * 16_000);
  ui.emitAudio({ type: "fileEnded", streamId: original, samples: 16_000, completed: true });
  assert.equal(Number(position.value), 0.6);
  report(resumed, 0.2 * 16_000);
  assert.equal(Number(position.value), 0.8);

  holdStop = true;
  position.value = "0.3";
  const callsBeforeSeek = ui.audioCalls.length;
  await ui.fire("file-position", "input", true);
  report(resumed, 0.3 * 16_000);
  assert.equal(Number(position.value), 0.3);
  assert.equal(ui.audioCalls.length, callsBeforeSeek);
  await ui.fire("file-position", "change", true);
  assert.deepEqual(starts(), [original, resumed]);
  assert.deepEqual(ui.audioCalls.at(-1).request, { operation: "fileStop", streamId: resumed });
  holdStop = false;
  deferStopEvents = true;
  acceptStop();
  await settle();
  const [, , seeked] = starts();
  assert.notEqual(seeked, resumed);
  assert.equal(firstSample(seeked), -32_768);
  assert.equal(Number(position.value), 0.3);
  ui.emitAudio({ type: "state", phase: "idle", fileStreamId: resumed, message: "旧播放已停止。" });
  ui.emitAudio({ type: "fileEnded", streamId: resumed, samples: 16_000, completed: false });
  assert.match(ui.mediaField("file-status").textContent, /盒子正在播放/);
  report(resumed, 0.7 * 16_000);
  assert.equal(Number(position.value), 0.3);
  report(seeked, 0.2 * 16_000);
  assert.equal(Number(position.value), 0.5);

  deferStopEvents = false;
  stopSamples = 0.2 * 16_000;
  await ui.fire("file-toggle", "click", true);
  const callsWhilePaused = ui.audioCalls.length;
  await seek(1.4);
  assert.equal(Number(position.value), 1.4);
  assert.equal(ui.mediaField("file-time").textContent, "0:01 / 0:02");
  assert.equal(ui.audioCalls.length, callsWhilePaused);
  await ui.fire("file-toggle", "click", true);
  assert.equal(firstSample(starts().at(-1)), 32_767);

  await ui.fire("stop", "click", true);
  assert.equal(player.hidden, false);
  assert.equal(Number(position.value), 0);
  await ui.fire("file-toggle", "click", true);
  const restarted = starts().at(-1);
  assert.equal(firstSample(restarted), 8_192);
  ui.emitAudio({ type: "state", phase: "idle", fileStreamId: restarted });
  ui.emitAudio({ type: "fileEnded", streamId: restarted, samples: pcm.length, completed: true });
  assert.equal(Number(position.value), 2);
  assert.match(toggle.textContent, /播放/);
  await ui.fire("file-toggle", "click", true);
  assert.equal(firstSample(starts().at(-1)), 8_192);
  await ui.fire("file-toggle", "click", true);
  assert.equal(Number(position.value), 0.2);
  const callsBeforePausedStop = ui.audioCalls.length;
  await ui.fire("stop", "click", true);
  assert.equal(Number(position.value), 0);
  assert.equal(ui.audioCalls.length, callsBeforePausedStop);
  assert.equal(decodes, 1);
});

test("box file playback handles unreadable and oversized selections", async () => {
  const sizeLimit = 64 * 1024 * 1024;
  let decode = async () => { throw new Error("Invalid audio"); };
  class AudioContext { decodeAudioData(data) { return decode(data); } }
  const ui = loadRenderer(() => ({ connected: routerBox }), async request => {
    if (request.operation === "fileStart") throw "盒子音频通道暂时不可用，请重新连接。";
  }, AudioContext);
  await settle();
  const input = ui.mediaField("file");
  const file = {
    name: "test.wav", size: 1, arrayBuffer: async () => new ArrayBuffer(1),
  };
  const select = async selected => {
    await ui.fire("play-file", "click", true);
    input.files = [selected];
    await ui.fire("file", "change", true);
  };
  await select({
    ...file, size: sizeLimit + 1, arrayBuffer: () => assert.fail("Oversized file should not be read"),
  });
  assert.match(ui.mediaField("file-status").textContent, /64/);

  await select(file);
  assert.match(ui.mediaField("file-status").textContent, /解码|读取|格式/);

  decode = async () => ({ length: 16_000 * 60 * 20 + 1, sampleRate: 16_000, numberOfChannels: 1 });
  await select(file);
  assert.match(ui.mediaField("file-status").textContent, /20 分钟/);
  assert.deepEqual(ui.audioCalls.map(call => call.request.operation), ["start"]);
  decode = async () => ({
    length: 1, numberOfChannels: 1, getChannelData: () => Float32Array.of(0.5),
  });
  await select(file);
  assert.match(ui.mediaField("file-status").textContent, /通道暂时不可用/);
  assert.equal(ui.mediaField("play-file").disabled, false);
});

test("a file longer than two minutes streams sequential PCM chunks", async () => {
  const decoded = new Float32Array(16_000 * 120 + 321);
  decoded[0] = -0.5;
  decoded[3_200] = 1;
  decoded[decoded.length - 1] = 0.5;
  class AudioContext {
    async decodeAudioData() {
      return { length: decoded.length, numberOfChannels: 1, sampleRate: 16_000, getChannelData: () => decoded };
    }
  }
  let acceptStart;
  let acceptFirstChunk;
  let firstChunk = true;
  const ui = loadRenderer(() => ({ connected: routerBox }), (request, events) => {
    if (request.operation === "fileStart") {
      events.onmessage({ type: "state", phase: "playing", message: "盒子正在播放…" });
      return new Promise(resolve => { acceptStart = resolve; });
    }
    if (request.operation === "fileChunk" && firstChunk) {
      firstChunk = false;
      return new Promise(resolve => { acceptFirstChunk = resolve; });
    }
  }, AudioContext);
  await settle();
  await ui.fire("play-file", "click", true);
  ui.mediaField("file").files = [{
    name: "long.m4a", size: 1, arrayBuffer: async () => new ArrayBuffer(1),
  }];
  await ui.fire("file", "change", true);
  const requests = () => ui.audioCalls.slice(1).map(call => call.request);
  const { streamId } = requests()[0];
  assert.ok(streamId);
  assert.deepEqual(requests(), [{ operation: "fileStart", streamId }]);
  acceptStart();
  await settle();
  assert.deepEqual(requests().map(request => request.operation), ["fileStart", "fileChunk"]);
  assert.equal(ui.mediaField("stop").disabled, false);
  acceptFirstChunk();
  await settle();

  const chunks = requests().slice(1, -1);
  assert.ok(chunks.length > 600);
  let sampleCount = 0;
  for (const [index, chunk] of chunks.entries()) {
    assert.equal(chunk.operation, "fileChunk");
    assert.equal(chunk.streamId, streamId);
    assert.ok(chunk.samples.length > 0 && chunk.samples.length <= 3_200);
    if (index < chunks.length - 1) assert.equal(chunk.samples.length % 320, 0);
    for (const sample of chunk.samples) {
      if (sampleCount === 0) assert.equal(sample, -16_384);
      else if (sampleCount === 3_200) assert.equal(sample, 32_767);
      else if (sampleCount === decoded.length - 1) assert.equal(sample, 16_384);
      sampleCount++;
    }
  }
  assert.equal(sampleCount, decoded.length);
  assert.deepEqual(requests().at(-1), { operation: "fileFinish", streamId });
});

test("stopping file playback cancels a pending chunk without affecting the next file", async () => {
  const decoded = new Float32Array(6_400);
  class AudioContext {
    async decodeAudioData() {
      return { length: decoded.length, numberOfChannels: 1, sampleRate: 16_000, getChannelData: () => decoded };
    }
  }
  let resumeChunk;
  let stoppedStream;
  const ui = loadRenderer(() => ({ connected: routerBox }), async (request, events) => {
    if (request.operation === "fileStart") {
      events.onmessage({ type: "state", phase: "playing", message: "盒子正在播放…" });
    }
    if (request.operation === "fileChunk" && !stoppedStream) {
      await new Promise(resolve => { resumeChunk = resolve; });
    }
    if (request.operation === "fileStop") {
      stoppedStream = request.streamId;
      events.onmessage({ type: "state", phase: "idle", message: "音频操作已停止。" });
    }
  }, AudioContext);
  const selectFile = async () => {
    await ui.fire("play-file", "click", true);
    ui.mediaField("file").files = [{
      name: "test.mp3", size: 1, arrayBuffer: async () => new ArrayBuffer(1),
    }];
    await ui.fire("file", "change", true);
  };
  await settle();
  await selectFile();
  const requests = () => ui.audioCalls.slice(1).map(call => call.request);
  const { streamId } = requests()[0];
  assert.deepEqual(requests().map(request => request.operation), ["fileStart", "fileChunk"]);
  assert.equal(ui.mediaField("stop").disabled, false);
  await ui.fire("stop", "click", true);
  assert.deepEqual(requests().at(-1), { operation: "fileStop", streamId });
  assert.equal(ui.mediaField("play-file").disabled, false);
  assert.match(ui.mediaField("file-status").textContent, /已停止/);

  await selectFile();
  const newRequest = requests().at(-1);
  assert.equal(newRequest.operation, "fileFinish");
  assert.notEqual(newRequest.streamId, streamId);
  const expectedCount = requests().length;
  resumeChunk();
  await settle();
  assert.equal(requests().length, expectedCount);
  assert.match(ui.mediaField("file-status").textContent, /盒子正在播放/);
});

test("stopping during file start waits for scoped cleanup before enabling a new operation", async () => {
  let acceptStart;
  let acceptStop;
  class AudioContext {
    async decodeAudioData() {
      return { length: 1, numberOfChannels: 1, sampleRate: 16_000, getChannelData: () => Float32Array.of(0.5) };
    }
  }
  const ui = loadRenderer(() => ({ connected: routerBox }), (request, events) => {
    if (request.operation === "fileStart") {
      return new Promise(resolve => {
        acceptStart = () => { events.onmessage({ type: "state", phase: "playing" }); resolve(); };
      });
    }
    if (request.operation === "fileStop") {
      return new Promise(resolve => {
        acceptStop = () => { events.onmessage({ type: "state", phase: "idle" }); resolve(); };
      });
    }
  }, AudioContext);
  await settle();
  await ui.fire("play-file", "click", true);
  ui.mediaField("file").files = [{
    name: "start-pending.mp3", size: 1, arrayBuffer: async () => new ArrayBuffer(1),
  }];
  await ui.fire("file", "change", true);
  const requests = () => ui.audioCalls.slice(1).map(call => call.request);
  const { streamId } = requests()[0];
  assert.equal(ui.mediaField("stop").disabled, false);
  await ui.fire("stop", "click", true);
  assert.deepEqual(requests(), [{ operation: "fileStart", streamId }]);
  assert.equal(ui.mediaField("play-file").disabled, true);
  assert.equal(ui.mediaField("record").disabled, true);

  acceptStart();
  await settle();
  assert.deepEqual(requests(), [{ operation: "fileStart", streamId }, { operation: "fileStop", streamId }]);
  assert.equal(ui.mediaField("play-file").disabled, true);
  acceptStop();
  await settle();
  assert.equal(requests().length, 2);
  assert.equal(ui.mediaField("play-file").disabled, false);
  assert.equal(ui.mediaField("record").disabled, false);
});

test("disconnecting discards a file selected for an earlier box connection", async () => {
  let finishDecode;
  class AudioContext {
    decodeAudioData() { return new Promise(resolve => { finishDecode = resolve; }); }
  }
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { connected: routerBox };
    if (operation === "disconnect") return null;
    if (operation === "connect") return hotspotBox;
    assert.fail(`Unexpected operation ${operation}`);
  }, undefined, AudioContext);
  await settle();
  await ui.fire("play-file", "click", true);
  ui.mediaField("file").files = [{
    name: "before-reconnect.wav", size: 1, arrayBuffer: async () => new ArrayBuffer(1),
  }];
  await ui.fire("file", "change", true);
  assert.equal(ui.mediaField("play-file").disabled, true);
  assert.equal(ui.mediaField("record").disabled, true);
  await ui.fire("disconnect", "click");
  assert.equal(ui.mediaField("play-file").disabled, true);
  ui.field("ip").value = hotspotBox.ip;
  await ui.fire("form", "submit");
  assert.equal(ui.mediaField("play-file").disabled, false);
  finishDecode({
    numberOfChannels: 1, length: 1, sampleRate: 16_000,
    getChannelData: () => Float32Array.of(0.5),
  });
  await settle();
  assert.deepEqual(ui.audioCalls.map(call => call.request.operation), ["start", "start"]);
  assert.equal(ui.mediaField("play-file").disabled, false);

  await ui.fire("play-file", "click", true);
  await ui.fire("disconnect", "click");
  await ui.fire("form", "submit");
  let staleFileRead = false;
  ui.mediaField("file").files = [{
    name: "stale-picker.wav", size: 1,
    async arrayBuffer() { staleFileRead = true; return new ArrayBuffer(1); },
  }];
  await ui.fire("file", "change", true);
  assert.equal(staleFileRead, false);
  assert.match(ui.mediaField("file-status").textContent, /连接已变化/);
  assert.deepEqual(ui.audioCalls.map(call => call.request.operation), ["start", "start", "start"]);
  assert.equal(ui.mediaField("play-file").disabled, false);
});

test("box volume failures remain visible, restore confirmed values and can be retried", async () => {
  let failure = "等待盒子确认音量超时。";
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { connected: routerBox };
    assert.fail(`Unexpected operation ${operation}`);
  }, async request => {
    if (request.operation === "volume" && failure) throw failure;
  });
  await settle();
  ui.mediaField("volume").value = "50";
  await ui.fire("volume", "change", true);
  assert.match(ui.mediaField("status").textContent, /超时/);
  assert.equal(ui.mediaField("volume").disabled, false);
  failure = "";
  ui.mediaField("volume").value = "32";
  await ui.fire("volume", "change", true);
  assert.equal(ui.mediaField("volume").disabled, true);
  await ui.advanceTimers();
  assert.match(ui.mediaField("status").textContent, /未收到盒子音量确认/);
  assert.equal(ui.mediaField("volume").disabled, false);
  ui.emitAudio({ type: "volume", percent: 32 });
  assert.doesNotMatch(ui.mediaField("status").textContent, /已设置为/);

  ui.mediaField("volume").value = "32";
  await ui.fire("volume", "change", true);
  ui.emitAudio({ type: "volume", percent: 32 });
  assert.match(ui.mediaField("status").textContent, /已设置为 32%/);
  assert.equal(ui.mediaField("volume").disabled, false);
});

test("box audio and camera preview use independent controls and disconnect together", async () => {
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return { connected: { ...routerBox, camera: true, volume: 40 } };
    if (operation === "disconnect") return null;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  await ui.fire("camera", "click", true);
  assert.equal(ui.cameraCalls.at(-1).enabled, true);
  ui.cameraCalls.at(-1).frames.onmessage({ jpeg: "preview" });
  assert.equal(ui.mediaField("stage").hidden, false);
  assert.equal(ui.mediaField("mjpeg").src, "data:image/jpeg;base64,preview");
  await ui.fire("test", "click", true);
  ui.emitAudio({ type: "state", phase: "playing" });
  assert.equal(ui.mediaField("camera").disabled, false);
  assert.equal(ui.mediaField("codec").textContent, "MJPEG");
  assert.equal(ui.mediaField("stage").hidden, false);
  await ui.fire("camera", "click", true);
  assert.equal(ui.cameraCalls.at(-1).enabled, false);
  assert.equal(ui.mediaField("stage").hidden, true);
  await ui.fire("stop", "click", true);
  await ui.fire("disconnect", "click");
  assert.equal(ui.mediaField("camera").disabled, true);
  assert.equal(ui.mediaField("volume").disabled, true);
  assert.equal(ui.boxCamera().current(), null);
});

test("a connected box without a camera is not offered in the camera list", async () => {
  const box = { ...hotspotBox, name: "xiaozhi-box", camera: false };
  const ui = loadRenderer(({ operation }) => {
    if (operation === "status") return {};
    if (operation === "connect") return box;
    assert.fail(`Unexpected operation ${operation}`);
  });
  await settle();
  ui.field("ip").value = box.ip;
  await ui.fire("form", "submit");
  assert.match(ui.field("state").textContent, /已连接/);
  assert.equal(ui.boxCamera().current(), null);
});
