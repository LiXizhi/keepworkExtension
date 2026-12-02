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
