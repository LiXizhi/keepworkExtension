# V5 offline UI checks

Run from `apps/ai-pet-ios` with full Xcode, Python 3 and an installed iOS simulator runtime. The shared `AIPetV5UITests` scheme targets `AIPetDevelopment`. The app and widget do not depend on the test bundle.

## Disposable simulator

Run the full suite or supply one or more method names to select tests.

```bash
scripts/test-v5-simulator.sh
scripts/test-v5-simulator.sh testSystemReturnWaitsForUnsavedFileDiscard
```

Each invocation creates a fresh, unpaired, signed-out simulator, runs the unsigned Debug tests serially on its UDID, then shuts it down and deletes it on exit. The default device is an iPhone 17. Use `AIPET_UI_TYPE` for a different installed device type identifier and `AIPET_UI_DERIVED_DATA` to move the build products and test logs from `.cache/V5-UI`.

The script normally uses the configured SDK runtime match. If the expected build is missing, review the reported builds before opting in. The fallback requires one available runtime of the same iOS major and minor version, the default mapping and no existing override. It temporarily changes the host's SDK mapping, which can affect other simulator jobs. Use it while those jobs are idle.

```bash
AIPET_TEMP_SDK_MATCH=1 scripts/test-v5-simulator.sh testSystemReturnWaitsForUnsavedFileDiscard
```

The exit trap restores the SDK default only if the temporary mapping is still selected. After a forced termination, check the simulator and runtime mapping against the saved `sdk.json` before retrying.

## Coverage

Each test launches V5 with the default companion and turns off automatic icon sync. No test taps a microphone or send button, opens web chat, pairs a computer, starts a Live Activity or accepts a system permission dialog.

| Test | V5 scenarios | Offline assertions |
| --- | --- | --- |
| `testInactivityKeepsCompanionAvailable` | Companion | Leave the app untouched for 65 seconds, check that the keyboard button remains usable and verify that preferences omit the idle timeout. |
| `testWelcomeAndThreeTabs` | 06.1, 09.1 | Skip sign-in, check all three tabs and local files under 我的, then open and close the companion picker. |
| `testQuickTargetsAndFloatingActions` | 05.1, 09.2 | Check the unpaired workspace and session buttons below the character in both modes. Cancel pairing prompts, check all five floating actions and stop floating. |
| `testInAppFloatingAndReturn` | 09.2 | The idle floating stage appears over local files with one voice entry and returns to full screen. |
| `testPhoneScreenStartsOffAndRequiresLogin` | Phone screen | Verify the signed-out companion has no sharing indicator or capture controls. Open the disclosure under More, close it, then check that the local files page has no active sharing indicator. |
| `testOfflineKeyboardKeepsUnsentDraft` | 03.2 | Close and reopen the editor. The unsent sample draft remains visible. |
| `testAppearancePersistsMaximumAndResetsSize` | 05.2, 05.3 | Move the slider to 120 and 200 pt. Check character and toolbar geometry at 200 pt in both modes, relaunch, then reset to 160 pt. |
| `testEmptyRoleAndComputerRecordsAreSeparate` | 10.1 | Switch between the two empty sources. Each shows its own message and no memory action. |
| `testRoleChangeRequiresConfirmation` | 14.2 | Cancel a role change and check the original name. Confirm the change, check the new name and switch back. |
| `testNewLocalFileRejectsDuplicateAndKeepsOriginal` | 12.1, 12.2 | Save a UUID-named text file, attempt to create the same name with different text, check that the failed save keeps the editor contents, discard the second draft and reopen the original. |
| `testSystemReturnWaitsForUnsavedFileDiscard` | 12.2, 16.3 | Background the unsaved editor and open `baifan://chat` through `XCUIDevice.shared.system`. Verify the app returns to the foreground with its name and text intact. Cancel and discard, verify automatic return to the idle stage and confirm the file is absent from local files. |

The tests leave one unsent sample draft and one generated text file in the disposable simulator until cleanup. Use the default Keepwork provider configuration for the keyboard check. Scenario numbers indicate partial coverage. The return check exercises the app's local URL handler. Signed-device lock screen, Live Activity and media controls still require separate verification. The suite also excludes active calls, a paired picker at compact widths, nonempty conversation history, external file edits and network providers.

## Compile without launching

On an Apple silicon Mac with the simulator SDK, the following command builds the app, widget, UI test bundle and runner in a temporary directory. It can verify compilation even when the scheme has no eligible test destination.

```bash
output=$(mktemp -d)
xcodebuild -project AIPetDevelopment.xcodeproj -target AIPetV5UITests \
  -configuration Debug -sdk iphonesimulator \
  SYMROOT="$output/Build/Products" OBJROOT="$output/Build/Intermediates.noindex" \
  CLANG_MODULE_CACHE_PATH="$output/ModuleCache.noindex" \
  SWIFT_MODULE_CACHE_PATH="$output/ModuleCache.noindex" \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO build
```
