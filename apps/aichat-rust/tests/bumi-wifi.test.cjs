const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const read = relative => fs.readFileSync(path.join(root, relative), "utf8");

test("Bumi Wi-Fi provisioning and TCP 8888 protocol match NOETIX Run 3.2.2", () => {
  const proto = read("src-tauri/src/app/bumi/wifi_protocol.rs");
  const wifi = read("src-tauri/src/app/bumi/wifi.rs");
  const bluetooth = read("src-tauri/src/app/bumi/bluetooth.rs");
  const host = read("src-tauri/src/app/bumi.rs");

  // BLE Wi-Fi v2 HKDF-SHA256 + AES-256-GCM constants and BLE opcodes
  assert.ok(proto.includes('b"noetix-bumi-ble-wifi-v2"'));
  assert.ok(proto.includes('b"aes-256-gcm wifi credentials"'));
  assert.ok(proto.includes("BLE_CMD_WIFI_CONNECT: u8 = 0x1D"));
  assert.ok(proto.includes("BLE_CMD_GET_NET_RESULT: u8 = 0x1F"));
  assert.ok(proto.includes("BLE_EVT_NET_RESULT: u8 = 0x24"));
  assert.ok(proto.includes("BLE_EVT_ROBOT_IP_RESULT: u8 = 0x53"));

  // UDP 9090 passive discovery & TCP 8888 framing constants
  assert.ok(proto.includes("UDP_DISCOVERY_PORT: u16 = 9090"));
  assert.ok(proto.includes("TCP_CONTROL_PORT: u16 = 8888"));
  assert.ok(proto.includes("[0xBE, 0xBA, 0xFE, 0xCA, 0xEF, 0xBE, 0xAD, 0xDE]"));
  assert.ok(proto.includes("Duration::from_secs(15)"));
  assert.ok(proto.includes("TCP_CONNECT_RETRIES: usize = 3"));
  assert.ok(proto.includes("Duration::from_secs(2)"));

  // Windows WLAN current SSID reader + WinRT Notify CCCD bridge + auto-disconnect
  assert.ok(wifi.includes("WlanQueryInterface"));
  assert.ok(wifi.includes("wlan_intf_opcode_current_connection"));
  assert.ok(wifi.includes("tcp_keepalive_json"));
  assert.ok(bluetooth.includes("windows_discovery::spawn_notify_listener"));
  assert.ok(bluetooth.includes("winrt_handle.stop().await"));
  assert.ok(bluetooth.includes("disconnect_bluetooth_after_wifi"));
  assert.ok(bluetooth.includes("wifi::wait_for_udp_robot"));
  const winBle = read("src-tauri/src/app/bumi/bluetooth_windows.rs");
  assert.ok(winBle.includes("self._service.Close()"));
  assert.ok(winBle.includes("self._device.Close()"));
  assert.ok(winBle.includes("disconnect_connected_robots"));

  // Capability negotiation & request variants
  assert.ok(host.includes("wifi_control_version"));
  assert.ok(host.includes("WifiInfo"));
  assert.ok(host.includes("WifiScan"));
  assert.ok(host.includes("WifiConnect"));
  assert.ok(host.includes("WifiProvision"));
});

test("Bumi control UI exposes capability-gated Wi-Fi provisioning and LAN connect safely", () => {
  const html = read("bumi-control.html");
  const wifiTs = read("src/bumi-wifi.ts");
  const controlTs = read("src/bumi-control.ts");
  const workspaceTs = read("src/bumi-workspace.ts");

  assert.match(html, /id="wifi-panel"[^>]*\bhidden\b/);
  for (const id of [
    "wifi-current-info",
    "wifi-refresh-info",
    "wifi-ssid",
    "wifi-password",
    "wifi-use-encryption",
    "wifi-provision",
    "wifi-scan",
    "wifi-cancel",
    "wifi-device-picker",
    "wifi-ip",
    "wifi-connect",
    "wifi-status",
  ]) {
    assert.ok(html.includes(`id="${id}"`), `missing #${id} in bumi-control.html`);
  }
  assert.match(html, /id="wifi-password"[^>]*type="password"/);
  assert.ok(wifiTs.includes("state.snapshot.wifiControlVersion === 1"));
  assert.doesNotMatch(wifiTs, /localStorage|writeFile|innerHTML/);
  assert.ok(controlTs.includes("createBumiWifi("));
  assert.ok(controlTs.includes("wifi.render()"));
  assert.ok(controlTs.includes("void wifi.cancel()"));
  assert.ok(controlTs.includes('gaitError = ""'));
  assert.ok(wifiTs.includes('state.snapshot.transport === "wifi"'));
  assert.ok(workspaceTs.includes('snapshot.transport === "wifi"'));
});
