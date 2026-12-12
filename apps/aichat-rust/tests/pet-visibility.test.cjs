const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { renderer } = require("./helpers/desktop-renderer.cjs");

const appRoot = path.resolve(__dirname, "..");
const read = relative => fs.readFileSync(path.join(appRoot, relative), "utf8");

test("Client hides page-owned pets without affecting other window types", () => {
  const chat = renderer("rust", "win32", false, false, {
    entryUrl: "http://localhost:57175/", launchCapability: "",
  });
  const style = chat.document.getElementById("keepwork-client-pet-visibility");
  assert.ok(style);
  assert.match(style.textContent, /#petBuddy, #chatEmptyPet\s*\{\s*display:\s*none\s*!important;\s*\}/);

  const otherWindow = renderer("rust", "win32");
  assert.equal(otherWindow.document.getElementById("keepwork-client-pet-visibility"), null);
});

test("Desktop Pet visibility is independent of Client presentation and focus", () => {
  const lifecycle = read("src-tauri/src/app/main_window.rs");
  const focus = lifecycle.slice(
    lifecycle.indexOf("fn observe_main_focus("),
    lifecycle.indexOf("#[cfg(target_os = \"macos\")]\nextern \"C\"", lifecycle.indexOf("fn observe_main_focus(")),
  );
  assert.doesNotMatch(focus, /dismiss_pet_view|ensure_pet_window/);
  assert.match(focus, /sync_pet_visibility\(app, &core\)/);

  const presentation = lifecycle.slice(
    lifecycle.indexOf("fn sync_window_presentation("),
    lifecycle.indexOf("pub(super) fn current_entry_url", lifecycle.indexOf("fn sync_window_presentation(")),
  );
  assert.doesNotMatch(presentation, /dismiss_pet_view/);
  assert.match(presentation, /pet_home_overlay::finish/);
  assert.match(presentation, /sync_pet_visibility\(&handle, &core\)/);

  const host = read("src-tauri/src/app/pet_host.rs");
  const sync = host.slice(host.indexOf("fn sync_pet_visibility("), host.indexOf("pub(super) enum PetPresentation", host.indexOf("fn sync_pet_visibility(")));
  assert.match(sync, /core\.settings\(\)\.pet_visible/);
  assert.match(sync, /PetPresentation::NonActivating/);
  const ensure = host.slice(host.indexOf("pub fn ensure_pet_window("), host.indexOf("pub(super) fn sync_pet_visibility("));
  assert.doesNotMatch(ensure, /wants_foreground|is_minimized|get_webview_window\("main"\)/);

  const menu = read("src-tauri/src/app/host_menu.rs");
  const toggle = menu.slice(menu.indexOf('"toggle-pet" =>'), menu.indexOf('"toggle-login" =>'));
  assert.match(toggle, /else \{\s*ensure_pet_window\(app, core, true\);\s*\}/);
  assert.doesNotMatch(toggle, /main_visible/);
});

test("A remote Back hide outlives leaving the chat and is undone by returning to it", () => {
  const lifecycle = read("src-tauri/src/app/main_window.rs");
  const focus = lifecycle.slice(
    lifecycle.indexOf("fn observe_main_focus("),
    lifecycle.indexOf("#[cfg(target_os = \"macos\")]\nextern \"C\"", lifecycle.indexOf("fn observe_main_focus(")),
  );
  // Leaving main must not bring the pet back; only a Focused(true) may.
  assert.match(focus, /if !focused \{\s*\/\/ A temporary hide must outlive a switch to another window\.\s*return;\s*\}/);
  assert.doesNotMatch(focus, /else if wants_foreground/);
  // Returning to the chat explicitly ends a temporary hide. Ordinary
  // presentation synchronization must leave a temporarily hidden pet alone.
  assert.match(
    focus,
    /wants_foreground\(\) \{\s*\/\/ A native restore can bypass show_main_window\.\s*show_main_window\(app, &core\);\s*\} else \{\s*\/\/[^\n]*\n\s*core\.pet_visibility\.present\(\);\s*super::pet_host::sync_pet_visibility\(app, &core\);\s*\}/,
  );

  // Hiding a focused pet makes the OS activate main. That one focus event
  // belongs to the hide and must not immediately bring the pet back.
  assert.match(focus, /focused && core\.pet_hide_handoff\.swap\(false, Ordering::Relaxed\)/);
  const host = read("src-tauri/src/app/pet_host.rs");
  const dismiss = host.slice(host.indexOf("pub(super) fn dismiss_pet_view("), host.indexOf("pub(super) fn hide_pet_window("));
  assert.match(dismiss, /let held_focus = window\.is_focused\(\)\.unwrap_or\(false\);/);
  assert.match(
    dismiss,
    /\.pet_hide_handoff\.store\(\s*held_focus && main_window_voice_visible\(&app\),\s*Ordering::Relaxed,?\s*\);/,
  );
  assert.doesNotMatch(dismiss, /update_settings|pet_visible/);

  const state = read("src-tauri/src/app/state.rs");
  assert.match(state, /pub pet_hide_handoff: AtomicBool/);
});

test("Double Back toggles a collapsed pet and other remote keys restore it without changing its saved preference", () => {
  const host = read("src-tauri/src/app/pet_host.rs");
  const sync = host.slice(host.indexOf("fn sync_pet_visibility("), host.indexOf("pub(super) enum PetPresentation", host.indexOf("fn sync_pet_visibility(")));
  assert.match(sync, /pet_visibility\.temporarily_hidden\(\)\s*\{\s*return;/);
  assert.match(sync, /!core\.settings\(\)\.pet_visible\s*\{\s*core\.pet_visibility\.present\(\);/);

  const temporary = host.slice(host.indexOf("fn temporarily_hide_pet("), host.indexOf("fn stop_legacy_media_on_main_hidden("));
  assert.match(temporary, /core\.pet_visibility\.hide_temporarily\(\);/);
  assert.doesNotMatch(temporary, /update_settings|pet_visible\s*=/);

  const route = host.slice(host.indexOf("fn route_remote_back("), host.indexOf("fn route_pet_button("));
  assert.match(route, /let enabled = core\.settings\(\)\.pet_visible;/);
  assert.match(route, /route_back\(pressed, enabled, collapsed\)/);
  assert.match(route, /let collapsed = enabled\s*&& !core\.pet_visibility\.temporarily_hidden\(\)\s*&& !snapshot\["expanded"\]\.as_bool\(\)\.unwrap_or\(false\)\s*&& app\s*\.get_webview_window\("pet"\)\s*\.map\(\|pet\| pet_is_active\(&pet\)\)/);
  assert.match(route, /PetBackRoute::Unhandled => route_pet_button\(app, "aichat:remote-back", false\)/);
  assert.match(route, /PetBackRoute::WaitForDouble => Ok\(PetBackDisposition::PendingDouble\)/);
  assert.match(route, /PetBackRoute::Hide => \{\s*let context = snapshot\["context"\]\.clone\(\);\s*temporarily_hide_pet\(app, &core, &context, false\)\?;/);
  assert.match(route, /PetBackRoute::Reveal => \{\s*restore_pet_on_remote_key\(app\);/);
  assert.match(route, /pub\(super\) fn restore_pet_on_remote_key\(app: &AppHandle\)[\s\S]*!core\.pet_visibility\.temporarily_hidden\(\)[\s\S]*!core\.settings\(\)\.pet_visible[\s\S]*PetPresentation::NonActivating/);

  const state = read("src-tauri/src/app/state.rs");
  assert.match(state, /DOUBLE_BACK: Duration = Duration::from_millis\(400\)/);
  assert.match(state, /pub enum PetBackRoute \{\s*Unhandled,\s*WaitForDouble,\s*Hide,\s*Reveal,/);
  assert.match(state, /if !pet_enabled\s*\{\s*self\.back\.lock\(\)\.unwrap\(\)\.take\(\);\s*return PetBackRoute::Unhandled;/);
  assert.doesNotMatch(state, /reveal_after_hide|hide_pending/);

  const remoteVoice = read("src-tauri/src/remote_voice.rs");
  assert.match(remoteVoice, /fn is_pet_back_key\(key: &str\) -> bool[\s\S]*cfg!\(windows\)[\s\S]*matches!\(key, "back" \| "tv"\)/);
  assert.match(remoteVoice, /has_non_back_key_press\(\s*&inner\.key_activity\.pressed_keys,\s*&pressed_keys,?\s*\)/);

  const startup = read("src-tauri/src/app/startup.rs");
  assert.match(startup, /set_key_activity_callback\(move \|activity, non_back_press\|[\s\S]*restore_pet_on_remote_key\(&handle\)/);

  const voice = read("src-tauri/src/app/remote_voice_host.rs");
  const routing = voice.slice(voice.indexOf("pub(super) fn route_back("), voice.indexOf("pub(super) fn clear_main_composer("));
  assert.match(routing, /route_remote_back\(&handle, pressed\)/);
  assert.match(routing, /PetBackDisposition::Handled[\s\S]*clear_main_composer\(app, pressed, is_current\)\?[\s\S]*PetBackDisposition::PendingDouble\s*\{\s*BackRoute::Pet\s*\} else \{\s*BackRoute::Native/);
});
