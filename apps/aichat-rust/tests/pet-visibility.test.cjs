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
  assert.doesNotMatch(focus, /dismiss_pet_view/);
  assert.match(focus, /sync_pet_visibility/);

  const presentation = lifecycle.slice(
    lifecycle.indexOf("fn sync_window_presentation("),
    lifecycle.indexOf("pub(super) fn current_entry_url", lifecycle.indexOf("fn sync_window_presentation(")),
  );
  assert.doesNotMatch(presentation, /dismiss_pet_view/);
  assert.match(presentation, /pet_home_overlay::finish/);
  assert.match(presentation, /sync_pet_visibility\(&handle, &core\)/);

  const host = read("src-tauri/src/app/pet_host.rs");
  const sync = host.slice(host.indexOf("fn sync_pet_visibility("), host.indexOf("// Windows visibility", host.indexOf("fn sync_pet_visibility(")));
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
  // The preference survives a temporary hide, so the same settings-driven
  // sync that presents the pet after Home restores it on a return to the chat.
  assert.match(
    focus,
    /wants_foreground\(\) \{\s*\/\/ A native restore can bypass show_main_window\.\s*show_main_window\(app, &core\);\s*\} else \{\s*\/\/ A remote Back hides the pet without clearing the\s*\/\/ preference; returning to the chat shows it again\.\s*super::pet_host::sync_pet_visibility\(app, &core\);\s*\}/,
  );

  // Hiding a focused pet makes the OS activate main. That one focus event
  // belongs to the hide and must not immediately bring the pet back.
  assert.match(focus, /focused && core\.pet_hide_handoff\.swap\(false, Ordering::Relaxed\)/);
  const host = read("src-tauri/src/app/pet_host.rs");
  const dismiss = host.slice(host.indexOf("pub(super) fn dismiss_pet_view("), host.indexOf("pub(super) fn hide_pet_window("));
  assert.match(dismiss, /let held_focus = window\.is_focused\(\)\.unwrap_or\(false\);/);
  assert.match(
    dismiss,
    /held_focus && app\s*\.get_webview_window\("main"\)\s*\.is_some_and\(\|main\| main\.is_focused\(\)\.unwrap_or\(false\)\)\s*\{\s*app\.state::<Arc<AppCore>>\(\)\s*\.pet_hide_handoff\s*\.store\(true, Ordering::Relaxed\);/,
  );
  assert.doesNotMatch(dismiss, /update_settings|pet_visible/);

  const state = read("src-tauri/src/app/state.rs");
  assert.match(state, /pub pet_hide_handoff: AtomicBool/);
});
