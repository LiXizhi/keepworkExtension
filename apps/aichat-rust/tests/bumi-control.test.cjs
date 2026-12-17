const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const read = relative => fs.readFileSync(path.join(root, relative), "utf8");

test("a desktop pet navigation request cannot create, show or focus the Bumi settings window", () => {
  const bumi = read("src-tauri/src/app/bumi.rs");
  const petRoute = bumi.match(/pub\(super\) async fn pet_route\([\s\S]+?\r?\n\}/)?.[0];
  const handoff = read("src-tauri/src/app/bumi/pet_route.rs");
  assert.match(petRoute, /pet_route::handoff\(/);
  assert.match(handoff, /get_webview_window\(LABEL\)/);
  assert.doesNotMatch(petRoute + handoff, /\bopen_window\(|WebviewWindowBuilder|\.show\(\)|\.set_focus\(\)|\.unminimize\(\)/);
});

test("only live BLE and Wi-Fi links can temporarily select the robot pet", () => {
  const bluetooth = read("src-tauri/src/app/bumi/bluetooth.rs");
  const wifi = read("src-tauri/src/app/bumi/wifi.rs");
  const simulator = read("src-tauri/src/app/bumi/simulator.rs");
  assert.doesNotMatch(bluetooth + wifi + simulator, /set_pet_appearance\(/);
  assert.doesNotMatch(simulator, /track_bumi_pet|broadcast_pet_appearance/);
  assert.equal(bluetooth.match(/set_bumi_link\(link\.clone\(\)\);\s*crate::app::pet_host::track_bumi_pet\(app, &link\);/g)?.length, 2);
  assert.equal(bluetooth.match(/track_bumi_pet\(/g)?.length, 2);
});

test("Bumi IPC is limited to the bundled local robot and virtual classroom windows", () => {
  const capability = JSON.parse(read("src-tauri/capabilities/bumi-control.json"));
  assert.deepEqual(capability.windows, ["bumi-control"]);
  assert.equal(capability.local, true);
  assert.equal(Object.hasOwn(capability, "remote"), false);
  assert.deepEqual(capability.permissions.toSorted(), [
    "allow-bumi-control", "core:event:allow-listen", "core:event:allow-unlisten",
  ]);

  const permissions = read("src-tauri/permissions/desktop-commands.toml").split("[[permission]]");
  const own = permissions.find(part => part.includes('identifier = "allow-bumi-control"'));
  const main = permissions.find(part => part.includes('identifier = "allow-desktop-commands"'));
  const simulator = permissions.find(part => part.includes('identifier = "allow-bumi-classroom"'));
  assert.ok(own && main && simulator);
  const simulatorCapability = JSON.parse(read("src-tauri/capabilities/bumi-classroom.json"));
  assert.deepEqual(simulatorCapability.windows, ["bumi-classroom"]);
  assert.equal(simulatorCapability.local, true);
  assert.equal(Object.hasOwn(simulatorCapability, "remote"), false);
  assert.deepEqual(simulatorCapability.permissions, ["allow-bumi-classroom", "allow-bumi-camera"]);
  const camera = permissions.find(part => part.includes('identifier = "allow-bumi-camera"'));
  assert.deepEqual(Array.from(camera.matchAll(/"(bumi_\w+)"/g), m => m[1]), ["bumi_robot_camera"]);
  assert.ok(read("src-tauri/src/app/bumi/robot_camera.rs").includes("super::simulator::trusted_page(window.label(), &url)"));
  const bridge = read("src/bridge.ts") + read("src-tauri/src/bridge.rs");
  for (const command of ["bumi_control", "bumi_voice_input", "bumi_box_link", "bumi_box_camera", "bumi_robot_camera", "bumi_chat_handoff"]) {
    assert.ok(own.includes(`"${command}"`));
    assert.equal(main.includes(`"${command}"`), false);
    assert.equal(simulator.includes(`"${command}"`), false);
    assert.equal(bridge.includes(command), false);
  }
  for (const command of ["bumi_simulator_close", "bumi_simulator_layout", "bumi_simulator_locate", "bumi_simulator_menu", "bumi_simulator_program", "bumi_simulator_screenshot", "bumi_simulator_twin", "bumi_remote_input"]) {
    assert.ok(simulator.includes(`"${command}"`));
    assert.equal(main.includes(`"${command}"`), false);
    assert.equal(bridge.includes(command), false);
    assert.equal(own.includes(`"${command}"`), command === "bumi_remote_input");
  }
  for (const scope of [own, simulator]) assert.ok(scope.includes('"bumi_open_paracraft"'));
  assert.ok(!main.includes('"bumi_open_paracraft"'));
  assert.ok(!bridge.includes("bumi_open_paracraft"));
  assert.deepEqual(Array.from(simulator.matchAll(/"(bumi_\w+)"/g), m => m[1]).sort(),
    ["bumi_open_paracraft", "bumi_remote_input", "bumi_simulator_close", "bumi_simulator_layout", "bumi_simulator_locate", "bumi_simulator_menu", "bumi_simulator_program", "bumi_simulator_screenshot", "bumi_simulator_twin"]);

  const host = read("src-tauri/src/app/bumi.rs");
  assert.match(host, /fn trusted_page\(label: &str, url: &Url\)/);
  assert.ok(host.includes("trusted_page(window.label(), &url)"));
  const remoteVoiceHost = read("src-tauri/src/app/remote_voice_host.rs");
  for (const panel of [host, remoteVoiceHost]) {
    assert.match(panel, /\.on_new_window\(\|url, _\| super::platform::hardware_guide_popup\(&url\)\)/);
  }
  const platform = read("src-tauri/src/app/platform.rs");
  const popup = platform.match(/fn hardware_guide_popup\([\s\S]+?\r?\n\}/)?.[0];
  assert.ok(popup, "the shared hardware guide popup handler exists");
  assert.match(platform, /const HARDWARE_GUIDE: &str = "https:\/\/cdn\.keepwork\.com\/keepwork\/cdn\/aichat-hardware\/index\.html";/);
  assert.match(popup, /if url\.as_str\(\) == HARDWARE_GUIDE \{\s+if let Err\(error\) = open_in_system_browser\(HARDWARE_GUIDE\)/);
  assert.equal(popup.match(/open_in_system_browser\(/g)?.length, 1);
  assert.match(popup, /\n    tauri::webview::NewWindowResponse::Deny\s*\}$/);
  assert.doesNotMatch(popup, /NewWindowResponse::(?:Allow|Create)/);
  const classroomHost = read("src-tauri/src/app/bumi/simulator.rs");
  assert.match(classroomHost, /fn trusted_page\(label: &str, url: &Url\)/);
  assert.match(classroomHost, /NewWindowResponse::Deny/);
  assert.match(classroomHost, /WindowEvent::Destroyed/);
});

test("Bumi control is available from every desktop menu and packaged as a local page", () => {
  const menu = read("src-tauri/src/menu.rs");
  const hostMenu = read("src-tauri/src/app/host_menu.rs");
  assert.ok(menu.includes('"bumi-control",'));
  assert.ok(menu.includes('{ "id": "bumi-control", "label": "Bumi 机器人…" }'));
  assert.ok(hostMenu.includes('"bumi-control" => super::bumi::open(app, connect_device).await?'));
  assert.ok(hostMenu.includes('MenuItem::with_id(app, "bumi-control"'));
  assert.ok(read("src/bridge.ts").includes('"bumi-control"'));
  assert.ok(read("src/menuChrome.js").includes('"bumi-control": "Bumi Robot…"'));
  assert.ok(read("vite.config.ts").includes('"bumi-control.html"'));

  assert.match(menu, /\{ "id": "bumi-classroom", "label": "虚拟教室…" \},\s*\{ "id": "bumi-control",/);
  assert.match(hostMenu, /"bumi-classroom" =>/);
  const nativeView = hostMenu.match(/let view_sub\s*=\s*Submenu::with_items\([\s\S]+?\n    \)\?;/)?.[0];
  assert.ok(nativeView, "the native View menu is defined");
  assert.match(nativeView, /"bumi-classroom"[\s\S]+?\)\?,\s*&MenuItem::with_id\(\s*app,\s*"bumi-control"/);
  assert.match(hostMenu, /&classroom,\s*&bumi,/);
  assert.match(read("src/bridge.ts"), /"bumi-classroom"/);
  assert.match(read("src/menuChrome.js"), /"bumi-classroom": "Virtual Classroom…"/);
  assert.match(read("vite.config.ts"), /"bumi-classroom.html"/);

  const bluetooth = read("src-tauri/src/app/bumi/bluetooth.rs");
  assert.ok(bluetooth.includes("const SCAN_WINDOW_SECONDS: u64 = 20;"));
  assert.ok(bluetooth.includes("sleep(Duration::from_secs(SCAN_WINDOW_SECONDS))"));
  const html = read("bumi-control.html");
  const renderer = read("src/bumi-control.ts");
  const bindings = read("src/bumi-workspace.ts");
  assert.match(renderer, /bindControlButtons\(actionButtons, queryButtons, moveButtons/);
  const classroomPage = read("bumi-classroom.html");
  assert.match(html, /名称以 NTX 开头/);
  assert.match(html, /frame-src 'none'/);
  assert.match(classroomPage, /frame-src 'self'/);
  assert.match(classroomPage, /script-src 'self'/);
  assert.match(classroomPage, /src="\/src\/bumi-simulator\.ts"/);
  assert.match(read("src/bumi-simulator.ts"), /setAttribute\("sandbox", "allow-scripts"\)/);
  assert.match(read("public/bumi-simulator.html"), /default-src 'none'/);
  assert.match(html, /script-src 'self'/);
  assert.match(html, /src="\/src\/bumi-control\.ts"/);
  assert.match(renderer, /setupBumiBoxLink\(wifi\.defaultCredentials, wifi\.refreshInfo\)/);
  assert.match(renderer, /boxLink\.syncWifiCredentials\(\)/);
  assert.doesNotMatch(html, /<(?:script|link)\b[^>]*(?:src|href)="https?:\/\//);
  for (const action of ["dance", "wave", "handshake", "cheer"]) {
    assert.ok(html.includes(`data-command="${action}" disabled`));
  }
  assert.ok(html.includes('data-command="standUp" disabled'));
  assert.ok(html.includes('data-command="standToFall" disabled'));
  assert.match(html, /一键收纳/);
  assert.match(bindings, /action === "standToFall" && !window\.confirm/);
  assert.match(html, /3m × 3m/);
  assert.match(bindings, /action === "standUp" && !window\.confirm/);
  for (const direction of ["forward", "backward", "left", "right"]) {
    assert.ok(html.includes(`data-move="${direction}"`));
  }
  assert.ok(html.includes('id="stop-move"'));
  assert.ok(html.includes('id="walk-mode"'));
  assert.ok(html.includes('id="run-mode"'));
  assert.ok(html.includes('id="teach-panel"'));
  assert.match(html, /id="teach-panel"[^>]*\bhidden\b/);
  for (const id of ["teach-start", "teach-stop", "teach-save-box", "teach-name", "teach-save", "teach-discard", "teach-refresh", "teach-list"]) {
    assert.ok(html.includes(`id="${id}"`), id);
  }
  assert.ok(html.includes('id="motion-stick"'));
  assert.ok(html.includes('id="direction-pad"'));
  assert.match(html, /id="device-choice"[^>]*\bhidden\b/);
  assert.match(html, /id="connect"/);
  assert.match(html, /src="\/src\/assets\/bumi-robot\.svg"/);
  assert.match(html, /<source media="\(prefers-reduced-motion: reduce\)" srcset="\/src\/assets\/bumi-robot\.svg#still">/);
  const portrait = read("src/assets/bumi-robot.svg");
  assert.match(portrait, /@media\s*\(prefers-reduced-motion:\s*no-preference\)/);
  assert.match(portrait, /id="still"/);
  assert.match(html, /id="voice-command"/);
  assert.match(html, /id="voice-input"/);
  assert.match(html, /没有遥控器时/);
  assert.match(html, /不会自动移动/);
  const voiceControl = read("src/bumi-voice-control.ts");
  assert.match(renderer, /createBumiVoiceControl\(/);
  assert.match(voiceControl, /createLocalBumiVoiceInput\(/);
  assert.match(voiceControl, /command\.value = words\.slice\(0, 128\)\.join/);
  assert.match(voiceControl, /window\.addEventListener\("pagehide", \(\) => input\.cancel\(\)\)/);
  assert.match(renderer, /window\.addEventListener\("pagehide", \(\) => \{[^}]*void connection\.cancel\(\)/);
  const voiceHost = read("src-tauri/src/app/bumi/voice_input.rs");
  assert.match(voiceHost, /trusted_page\(window\.label\(\), &url\)/);
  assert.match(voiceHost, /revoke_window/);
  assert.doesNotMatch(voiceHost, /std::fs|tokio::fs|access_token|Authorization/);
  assert.match(html, /mi-remote-voice/);
  assert.match(html, /20 秒/);
  assert.doesNotMatch(html, /id="scan"/);
  assert.match(read("src/bumi-connection.ts"), /请等待约 20 秒/);
  assert.ok(html.includes('id="speech-text"'));
  assert.match(html, /<section\b[^>]*aria-labelledby="speech-title"[^>]*\bhidden\b/);
  assert.ok(html.includes('id="listen-toggle"'));
  assert.ok(html.includes('id="message-log"'));
  assert.ok(html.includes('id="clear-messages"'));
  assert.match(read("src/bumi-bluetooth-log.ts"), /messages\.length > 200/);
  assert.doesNotMatch(renderer, /localStorage|writeFile|innerHTML/);
  assert.match(bluetooth, /Request::Listen \{ enabled \}/);
  assert.match(bluetooth, /app\.emit_to\(super::LABEL, "bumi:message"/);
  assert.match(bluetooth, /size\.min\(1024\)/);
  assert.match(bindings, /"pointerup", "pointercancel", "lostpointercapture"/);
  assert.match(renderer, /window\.addEventListener\("blur"/);
  assert.match(renderer, /window\.addEventListener\("pagehide"/);
  assert.match(renderer, /action: "move", vx: 0, vyaw: 0/);
  for (const query of ["battery", "status"]) {
    assert.ok(html.includes(`data-query="${query}" disabled`));
  }
});

test("Bumi window follows the desktop theme and disconnects with its owner", () => {
  const host = read("src-tauri/src/app/bumi.rs");
  assert.match(host, /\.theme\(Some\(theme\.native\(\)\)\)/);
  assert.match(host, /\.background_color\(theme\.background\(\)\)/);
  assert.match(host, /\.initialization_script\(&theme\.document_theme_script\(\)\)/);
  assert.match(host, /WindowEvent::Destroyed/);
  assert.match(read("src-tauri/src/app/commands.rs"), /for label in \[\s*"remote-voice",\s*"updates",\s*"bumi-control",\s*super::bumi::simulator::LABEL/);
  const css = read("src/bumi-control.css");
  assert.match(css, /:root\[data-theme="light"\]\s*\{\s*color-scheme:\s*light;\s*\}/);
  assert.match(css, /:root\[data-theme="dark"\]\s*\{[^}]*color-scheme:\s*dark;/);
});

test("Windows Bumi and remote voice settings install the native refresh key guard", () => {
  const constructors = [
    ["src-tauri/src/app/bumi.rs", "fn open_on_window_thread(", "\nimpl Control {"],
    ["src-tauri/src/app/remote_voice_host.rs", "fn build_voice_settings(", "\n#[tauri::command]"],
  ];
  for (const [file, start, end] of constructors) {
    const host = read(file);
    assert.ok(host.includes(start), file);
    const constructor = host.slice(host.indexOf(start)).split(end)[0];
    assert.match(constructor, /WebviewWindowBuilder::new\([\s\S]*?\.build\(\)[\s\S]*?#\[cfg\(windows\)\][\s\S]*?install_remote_accelerator_guard\(&window\)/, file);
  }

  const startup = read("src-tauri/src/app/startup.rs");
  const guard = startup.split("fn install_remote_accelerator_guard(")[1]
    ?.split("fn signal_launcher_webview_ready(")[0];
  assert.ok(guard);
  assert.match(guard, /\.add_AcceleratorKeyPressed\(/);
  assert.match(guard, /matches!\(key, VK_F5 \| VK_BROWSER_REFRESH\)[\s\S]*?\.SetHandled\(true\)/);
  assert.match(guard, /main && matches!\(key, VK_BROWSER_BACK \| VK_APPS\)/);
});

test("Windows recovers connected Bumi BLE records without a cached service and diagnoses Classic Bluetooth without BLE", () => {
  const bluetooth = read("src-tauri/src/app/bumi/bluetooth.rs");
  const discovery = read("src-tauri/src/app/bumi/bluetooth_windows.rs");
  const scan = bluetooth.slice(bluetooth.indexOf("async fn scan("), bluetooth.indexOf("async fn scan_once("));
  const windowsRecovery = bluetooth.match(/#\[cfg\(windows\)\]\s*async fn recover_connected[\s\S]*?(?=#\[cfg)/)?.[0];

  assert.match(windowsRecovery, /windows_discovery::connected_robots\(\)\.await\?/);
  assert.match(windowsRecovery, /add_peripheral\(&id\)[\s\S]*remember_scan_name\(seen.entry\(id\)/);
  assert.doesNotMatch(windowsRecovery, /retrieve_peripherals|classic_robot_connected/);
  assert.match(discovery, /BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus\(BluetoothConnectionStatus::Connected\)/);
  assert.match(discovery, /CLASSIC_ONLY: &str = "Windows 显示 Bumi 的经典蓝牙已连接，但未发现机器人控制所需的低功耗蓝牙/);
  assert.match(discovery, /BluetoothDevice::GetDeviceSelectorFromConnectionStatus\(BluetoothConnectionStatus::Connected\)/);
  assert.match(scan, /if devices.is_empty\(\) \{\s*match during\(lifetime, 3, windows_discovery::classic_robot_connected\(\)\)\.await \{\s*Ok\(true\) => return Err\(windows_discovery::CLASSIC_ONLY.into\(\)\)/);
  assert.match(bluetooth, /async fn open_gatt[\s\S]*?characteristic.service_uuid == SERVICE && characteristic.uuid == WRITE[\s\S]*?characteristic.uuid == NOTIFY/);
});
