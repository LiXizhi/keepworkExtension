const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { execFile } = require('node:child_process');
const { promisify } = require('node:util');
const execute = promisify(execFile);
const appRoot = path.resolve(__dirname, '..');
const read = relative => fs.readFileSync(path.join(appRoot, relative), 'utf8');

test('begin-input is an explicit local settings action without a remote keyboard command', () => {
  const main = JSON.parse(read('src-tauri/capabilities/default.json'));
  const settings = JSON.parse(read('src-tauri/capabilities/remote-voice.json'));
  assert.deepEqual(main.windows, ['main', 'pet', 'updates']);
  assert.equal(main.permissions.includes('allow-remote-voice-settings'), false);
  assert.deepEqual(settings.windows, ['remote-voice']);
  assert.equal(settings.local, true);
  assert.equal(Object.hasOwn(settings, 'remote'), false);
  const permissions = read('src-tauri/permissions/desktop-commands.toml').split('[[permission]]');
  const legacy = permissions.find(part => part.includes('identifier = "allow-desktop-commands"'));
  const local = permissions.find(part => part.includes('identifier = "allow-remote-voice-settings"'));
  assert.ok(local.includes('"remote_voice_begin_input"'));
  assert.equal(legacy.includes('remote_voice_begin_input'), false);
  const host = read('src-tauri/src/app/remote_voice_host.rs');
  const begin = host.slice(host.indexOf('fn remote_voice_begin_input(')).split('#[cfg(test)]')[0];
  assert.match(begin, /verify\(&window\)\?/);
  assert.match(begin, /show_main_window/);
  assert.match(begin, /window\.hide\(\)/);
  assert.doesNotMatch(begin, /SendInput|CGEventPost|\.submit\(|\.clear\(|\.deliver\(/);
  const bridge = read('src/bridge.ts') + read('src-tauri/src/bridge.rs');
  assert.doesNotMatch(bridge, /remote_voice_begin_input/);
});

test('Home and Back/TV are independent device-scoped controls and the HID reader never synthesizes Enter', () => {
  const source = read('src-tauri/src/remote_voice/buttons.rs');
  const mac = read('src-tauri/src/remote_voice/buttons_macos.m');
  const windows = read('src-tauri/src/remote_voice/home_windows.rs');
  const startup = read('src-tauri/src/app/startup.rs');
  const host = read('src-tauri/src/app/remote_voice_host.rs');
  assert.doesNotMatch(source + mac + windows, /CGEventPost|SendInput|SetWindowsHookEx|WH_KEYBOARD_LL/);
  assert.match(source, /keepwork_remote_home_poll/);
  assert.match(source, /keepwork_remote_buttons_poll/);
  assert.match(source, /pub fn poll_home\(listener: &Listener\) -> bool\s*\{\s*listener\.poll\(\)/);
  assert.match(source, /pub fn poll_clear\(listener: &Listener\) -> bool\s*\{\s*listener\.poll_clear\(\)/);
  assert.match(windows, /attrs\.VendorID == 0x2717[\s\S]*?attrs\.ProductID == 0x32b8/);
  assert.match(windows, /VK_OEM_3\s*=>\s*\(RemoteButton::Clear/);
  assert.doesNotMatch(windows, /VK_APPS\s*=>\s*\(RemoteButton::Clear/);
  assert.match(windows, /VK_OEM_3[\s\S]*?GetAsyncKeyState\(VK_OEM_3\.into\(\)\)/);
  assert.match(windows, /!self\.has_handle\(device\)[\s\S]*?return false/);
  assert.match(windows, /GetAsyncKeyState\(VK_OEM_3\.into\(\)\)/);
  assert.match(windows, /clear_key: "TV 键"/);
  assert.match(startup, /remote_voice_host::route_back\(&back_app, pressed, move \|\|/);
  assert.match(host, /#\[cfg\(any\(target_os = "macos", windows\)\)\]\s*if clear_main_composer\(app, pressed, is_current\)/);
  assert.match(host, /#\[cfg\(any\(target_os = "macos", windows\)\)\]\r?\npub\(super\) fn clear_main_composer/);
  const fallback = source.slice(source.indexOf('#[cfg(not(any(target_os = "macos", windows)))]'));
  assert.match(fallback, /pub fn poll_clear\(_:\s*&Listener\) -> bool\s*\{\s*false\s*\}/);
  const input = read('src-tauri/src/remote_voice/native_input.rs');
  assert.match(input, /home_windows::take_key_keyup_suppression\(vk\)/);
  assert.match(input, /home_windows::is_tv_scan_code\(\s*kb\.scanCode,\s*kb\.flags & LLKHF_EXTENDED != 0,/);
  assert.match(input, /home_windows::should_suppress_tv_edge\(kb\.time, release\)/);
  assert.match(input, /home_windows::should_suppress_key_keydown\(vk\)/);
  assert.match(windows, /wait_for_raw_edge\(\s*&RAW_TV_STAMP\[usize::from\(release\)\],\s*stamp,/);
  assert.match(windows, /stamp_slot\s*\.compare_exchange\(\s*u64::from\(stamp\) \+ 1,\s*0,/);
  assert.match(input, /home_windows::should_suppress_remote_edge\(vk, kb\.time, release\)/);
  assert.match(windows, /record_remote_key\(vk, release, GetMessageTime\(\) as u32\)/);
  assert.ok(source.includes('清除提示词'));
  assert.ok(input.includes('is_command(text, "清除提示词")'));
  assert.doesNotMatch(source, /可说“清空输入”/);
});

test('GATT wake recovery continues polling the Home queue during both subscriptions', () => {
  const ble = read('src-tauri/src/remote_voice/ble.rs');
  const wakeSource = read('src-tauri/src/remote_voice/ble_wake.rs');
  const idle = wakeSource.slice(wakeSource.indexOf('async fn with_idle_buttons'));
  assert.match(idle, /key_changes\.changed\(\)\s*=>\s*service\.dispatch_idle_buttons\(generation\)/);
  assert.match(idle, /tick\.tick\(\)\s*=>\s*service\.dispatch_idle_buttons\(generation\)/);
  const wake = ble.slice(ble.indexOf('_=wake::link_changed(&mut link)=>{'));
  assert.match(wake, /let restored = with_idle_buttons\(service, generation, async \{\s*retry_wake_restore\(/);
  assert.match(wake, /transport\.subscribe\(&control, cancel\)\.await\.is_ok\(\)\s*&& transport\.subscribe\(&audio, cancel\)\.await\.is_ok\(\)/);
});

test('clearing drops the owned ASR future before mutating the current input', () => {
  const ble = read('src-tauri/src/remote_voice/ble.rs');
  const start = ble.indexOf('fn cancel_utterance(');
  const end = ble.indexOf('\nfn handle_record_control(', start);
  assert.ok(start >= 0 && end > start, 'locate the production cancellation helper');
  const cancel = ble.slice(start, end);
  assert.match(cancel, /\*recognition\s*=\s*None/);
  assert.match(cancel, /ptt\.cancel_current\(\)/);
  assert.doesNotMatch(ble, /tokio::spawn|tauri::async_runtime::spawn/);
  const clearSites = [...ble.matchAll(/if service\.poll_clear\(generation\)\s*\{([\s\S]*?)\n\s*\}/g)];
  assert.ok(clearSites.length >= 2, 'clear must win both while waiting and immediately before final delivery');
  for (const [, body] of clearSites) {
    const revoke = body.indexOf('cancel_utterance(');
    const mutate = body.indexOf('service.clear(');
    assert.ok(revoke >= 0 && mutate > revoke, 'invalidate the utterance before clearing');
  }
});

test('macOS button classifier isolates device identity and short-release deduplication without a native listener', {
  skip: process.platform !== 'darwin', timeout: 30000,
}, async () => {
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-remote-buttons-'));
  try {
    const executable = path.join(temporary, 'buttons');
    const compiled = await execute('clang', ['-fobjc-arc', '-framework', 'Foundation',
      '-framework', 'IOKit', '-framework', 'ApplicationServices',
      path.join(__dirname, 'fixtures/remote_voice_buttons_macos.m'), '-o', executable], { timeout: 15000 });
    assert.equal(compiled.stderr, '');
    const result = await execute(executable, [], { timeout: 5000 });
    assert.match(result.stdout, /device-scoped remote button fixtures passed/);
    assert.equal(result.stderr, '');
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
});

test('physical Record distinguishes completed double taps, held dictation and dialogue controls', async () => {
  const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'keepwork-remote-record-'));
  try {
    const executable = path.join(temporary, process.platform === 'win32' ? 'gestures.exe' : 'gestures');
    await execute('rustc', ['--test', '--edition=2021',
      path.join(__dirname, 'fixtures/remote_voice_record_gestures.rs'), '-o', executable], { timeout: 20000 });
    await execute(executable, [], { timeout: 5000 });
  } finally {
    fs.rmSync(temporary, { recursive: true, force: true });
  }
});

test('remote Home round-trip returns from pet mode to main window on both macOS and Windows', () => {
  const main = read('src-tauri/src/app/main_window.rs');
  const toggle = main.slice(
    main.indexOf('pub(super) fn toggle_remote_home('),
    main.indexOf('fn main_did_minimize(', main.indexOf('pub(super) fn toggle_remote_home(')),
  );
  const queueMinimize = toggle.indexOf('queue_restore_after_remote_minimize');
  const returnCheck = toggle.indexOf('remote_home_return_to_main.swap(false, Ordering::Relaxed) && !visible');
  const overlayCheck = toggle.indexOf('pet_home_overlay::handle_home');
  assert.ok(queueMinimize >= 0 && returnCheck > queueMinimize && overlayCheck > returnCheck,
    'macOS Home must check pending minimize and chat round-trip return before external fullscreen pet overlay');
  assert.match(toggle, /remote_home_return_to_main\s*\.store\(true, Ordering::Relaxed\)/);

  const present = main.slice(
    main.indexOf('fn present_main_window('),
    main.indexOf('pub(super) fn hide_main_window('),
  );
  assert.match(present, /remote_home_return_to_main\s*\.store\(false, Ordering::Relaxed\)/);

  const focus = main.slice(
    main.indexOf('fn focus_presented_main('),
    main.indexOf('pub(super) fn sync_window_presentation('),
  );
  const activation = main.slice(main.indexOf('fn activate_remote_window('), main.indexOf('fn focus_presented_main('));
  assert.match(focus, /activate_remote_window\(hwnd\.0\)/);
  assert.match(activation, /AttachThreadInput\(current_thread, foreground_thread, 1\)/);
  assert.match(activation, /AttachThreadInput\(current_thread, foreground_thread, 0\)/);
  assert.match(activation, /BringWindowToTop\(hwnd\)/);
  assert.match(activation, /SetForegroundWindow\(hwnd\)/);
  assert.match(activation, /SetActiveWindow\(hwnd\)/);
  assert.match(focus, /HWND_TOPMOST[\s\S]*HWND_NOTOPMOST/);
  assert.doesNotMatch(activation + focus, /SendInput/);
});
