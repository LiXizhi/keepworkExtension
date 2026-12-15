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
  const provision = read("src-tauri/src/app/bumi/bluetooth/provision.rs");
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
  assert.ok(wifi.includes("wlan_intf_opcode_channel_number"));
  assert.ok(wifi.includes("NetworkOperatorTetheringManager"));
  assert.ok(wifi.includes("TetheringOperationalState::On"));
  assert.ok(wifi.includes("NetworkInformation::GetConnectionProfiles()"));
  assert.ok(wifi.includes("preferred_wifi_info(shared_hotspot_info, connected_wifi_info)"));
  assert.ok(wifi.includes("tcp_keepalive_json"));
  assert.ok(bluetooth.includes("merge_adapter_peripherals"));
  assert.ok(bluetooth.includes("connect_peripheral_with_retry"));
  assert.ok(provision.includes("windows_discovery::spawn_notify_listener"));
  assert.ok(provision.includes("winrt_handle.wait_ready().await"));
  assert.ok(provision.includes("winrt_handle.stop().await"));
  assert.ok(provision.includes("udp_res = &mut udp_wait, if udp_active"));
  assert.ok(bluetooth.includes("disconnect_bluetooth_after_wifi"));
  assert.ok(provision.includes("wifi::wait_for_udp_robot"));
  const winBle = read("src-tauri/src/app/bumi/bluetooth_windows.rs");
  assert.ok(winBle.includes("self._service.Close()"));
  assert.ok(winBle.includes("self._device.Close()"));
  assert.ok(winBle.includes("disconnect_connected_robots"));
  assert.ok(winBle.includes("async fn wait_ready"));

  // Capability negotiation & request variants
  assert.ok(host.includes("wifi_control_version"));
  assert.ok(host.includes("wifi_history_version"));
  assert.ok(host.includes("wifi_credentials"));
  assert.ok(host.includes("WifiInfo"));
  assert.ok(host.includes("WifiScan"));
  assert.ok(host.includes("WifiConnect"));
  assert.ok(host.includes("WifiProvision"));
  assert.ok(host.includes("DeleteWifiCredential"));
});

test("Bumi control UI exposes capability-gated Wi-Fi provisioning and LAN connect safely", () => {
  const html = read("bumi-control.html");
  const wifiTs = read("src/bumi-wifi.ts");
  const controlTs = read("src/bumi-control.ts");
  const workspaceTs = read("src/bumi-workspace.ts");
  const historyRs = read("src-tauri/src/app/bumi/wifi_history.rs");

  assert.match(html, /id="wifi-panel"[^>]*\bhidden\b/);
  assert.match(html, /id="wifi-history-row"[^>]*\bhidden\b/);
  for (const id of [
    "wifi-current-info",
    "wifi-refresh-info",
    "wifi-scan-networks",
    "wifi-network-choice",
    "wifi-network-picker",
    "wifi-band-hint",
    "wifi-history-row",
    "wifi-history-picker",
    "wifi-history-delete",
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
  assert.ok(wifiTs.includes("state.snapshot.wifiHistoryVersion === 1"));
  assert.ok(wifiTs.includes('operation: "deleteWifiCredential"'));
  assert.ok(wifiTs.includes('operation: "scanWifi"'));
  assert.match(html, /class="wifi-ssid-row">\s*<input id="wifi-ssid"[^>]*>\s*<details id="wifi-network-choice">/);
  assert.match(wifiTs, /networkChoice.addEventListener\("toggle", \(\) => \{\s*if \(networkChoice.open\) void scanNetworks\(\);/);
  assert.ok(wifiTs.includes('setSsid(ssid, true)'));
  assert.ok(wifiTs.includes('info.isHotspot ? "本机热点 Wi-Fi" : "当前电脑 Wi-Fi"'));
  assert.match(html, /id="wifi-edit-hotspot-password" type="button" hidden>修改密码/);
  assert.ok(wifiTs.includes("editHotspotPassword.hidden = !(info?.isHotspot && info.ssid === ssidInput.value.trim())"));
  assert.ok(wifiTs.includes('operation: "openHotspotSettings"'));
  assert.ok(read("src-tauri/src/app/bumi/wifi.rs").includes("ms-settings:network-mobilehotspot"));
  assert.ok(historyRs.includes("bumi-wifi-credentials.json"));
  assert.ok(historyRs.includes("atomic_json_write"));
  assert.doesNotMatch(wifiTs, /localStorage|writeFile|innerHTML/);
  assert.ok(controlTs.includes("createBumiWifi("));
  assert.ok(controlTs.includes("wifi.render()"));
  assert.ok(controlTs.includes("void wifi.cancel()"));
  assert.ok(controlTs.includes('gaitError = ""'));
  assert.ok(wifiTs.includes('state.snapshot.transport === "wifi"'));
  assert.ok(workspaceTs.includes('snapshot.transport === "wifi"'));
});

test("Bumi Wi-Fi auto discovery, persisted reconnect and explicit opt-out are wired end to end", () => {
  const host = read("src-tauri/src/app/bumi.rs");
  const bluetooth = read("src-tauri/src/app/bumi/bluetooth.rs");
  const autoRs = read("src-tauri/src/app/bumi/bluetooth/wifi_auto.rs");
  const discovery = read("src-tauri/src/app/bumi/wifi_discovery.rs");
  const history = read("src-tauri/src/app/bumi/wifi_history.rs");
  const membership = read("src-tauri/src/app/membership.rs");
  const wifiTs = read("src/bumi-wifi.ts");
  const workspaceTs = read("src/bumi-workspace.ts");
  const html = read("bumi-control.html");

  assert.ok(host.includes("mod wifi_discovery"));
  assert.ok(host.includes("wifi_auto_discovery_version"));
  assert.ok(host.includes("wifi_auto_reconnect_name"));
  assert.ok(host.includes("restore_saved_wifi"));
  assert.ok(host.includes("bluetooth::start_wifi_discovery"));
  assert.ok(membership.includes("super::bumi::restore_saved_wifi(app)"));
  assert.ok(autoRs.includes("schedule_wifi_reconnect"));
  assert.ok(autoRs.includes("auto_reconnect_target"));
  assert.ok(autoRs.includes("record_last_robot"));
  assert.ok(autoRs.includes("clear_last_robot"));
  assert.match(bluetooth, /Request::Disconnect => \{[\s\S]*?self\.disable_wifi_reconnect\(app\);[\s\S]*?self\.disconnect\(\)\.await/);
  assert.ok(discovery.includes("DEVICE_TTL"));
  assert.ok(discovery.includes("registry.prune"));
  assert.ok(discovery.includes("on_announcement(device)"));
  assert.ok(history.includes("last_robot"));
  assert.ok(history.includes("load_last_robot"));
  assert.ok(history.includes("clear_last_robot"));

  assert.ok(html.includes('id="wifi-discovery-status"'));
  assert.ok(wifiTs.includes('listen<WifiDiscoveryEvent>("bumi:wifi-discovery"'));
  assert.ok(wifiTs.includes('listen<WifiAutoConnectEvent>("bumi:wifi-auto-connect"'));
  assert.ok(wifiTs.includes("state.snapshot.wifiAutoDiscoveryVersion !== 1"));
  assert.ok(wifiTs.includes("state.snapshot.wifiAutoReconnectName"));
  assert.ok(wifiTs.includes("禁用自动重连"));
  assert.ok(wifiTs.includes("syncConnection"));
  assert.ok(workspaceTs.includes("Wi-Fi 在线"));
});

test("Bumi built-in camera matches NOETIX Run 3.2.2 TCP 8888 + UDP 8080 protocol and capability gating", () => {
  const proto = read("src-tauri/src/app/bumi/wifi_protocol.rs");
  const cam = read("src-tauri/src/app/bumi/robot_camera.rs");
  const host = read("src-tauri/src/app/bumi.rs");
  const startup = read("src-tauri/src/app/startup.rs");
  const html = read("bumi-control.html");
  const wifiTs = read("src/bumi-wifi.ts");
  const visionTs = read("src/bumi-vision.ts");

  // Protocol constants & commands verified against NOETIX Run 3.2.2
  assert.ok(proto.includes("UDP_CAMERA_PORT: u16 = 8080"));
  assert.ok(proto.includes("UDP_CAMERA_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1)"));
  assert.ok(proto.includes('"start_image"'));
  assert.ok(proto.includes('"stop_image"'));
  assert.ok(cam.includes('"start_stream"'));
  assert.ok(cam.includes('"stop_stream"'));
  assert.ok(cam.includes('"heartbeat"'));
  assert.ok(cam.includes("src.ip() != IpAddr::V4(robot_ip)"));

  // Command registration, capability flag, and lifecycle cleanup
  assert.ok(startup.includes("super::bumi::robot_camera::bumi_robot_camera"));
  assert.ok(host.includes("robot_camera_version"));
  assert.ok(host.includes("self.robot_camera.lock().unwrap().stop(None)"));

  // Frontend capability-gated UI & camera source
  assert.match(html, /id="wifi-open-camera"[^>]*\bhidden\b/);
  assert.ok(wifiTs.includes('state.snapshot.robotCameraVersion === 1'));
  assert.ok(read("src/bumi-robot-camera.ts").includes('invoke("bumi_robot_camera"'));
  assert.ok(visionTs.includes('ROBOT_CAMERA_ID = "bumi-robot"'));
});
