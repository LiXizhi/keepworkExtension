# Live Activity entry demo — 2026-11-17

Version: **0.1.0-dev.5 / build 5**. Scope: user-requested offline simulation of
Dynamic Island / Lock Screen → pet chat. The system surfaces are real ActivityKit;
chat replies are local canned text, with no AI, microphone, account or service calls.

## Reproduce in Xcode

Open `AIPetDevelopment.xcodeproj`, select `AIPetDevelopment`, choose an iPhone
simulator with Dynamic Island, and Run. The prepared review device is
`391621B8-B9FB-4DBE-A2AD-8E47FD02DF0C` (AI Pet Human Review 2026-11-14, iPhone 17,
iOS 26.5; retained for review).

1. Tap **开启灵动岛陪伴** with 25 or 50 minutes selected.
2. Press Home. The compact island shows the pet and system countdown.
3. Long-press the island to expand it; tap the chat area to open **小伴 · 宠物聊天**.
4. Enter text and send; the response explicitly says **模拟回复**.
5. Use Simulator **Device → Lock**; allow this app's Live Activities if prompted.
   Tap the Lock Screen card to return directly to chat.
6. Dismiss chat, tap **结束陪伴**, then Home: the island content disappears.

## Executed checks

- `./scripts/build-simulator.sh`: native app and embedded widget build passed,
  including arm64 and x86_64 simulator targets.
- `DEVELOPER_DIR=/Applications/Xcode.app/Contents/Developer swift run AIPetCoreChecks`:
  existing 27/27 checks passed (these are core policy tests, not ActivityKit UI tests).
- Simulator UI: explicit start; compact and expanded island; actual island tap → chat;
  local message/reply; Lock Screen card and tap → chat; manual end and island removal.
- Terminated app, opened `aipet-development://chat`: cold launch opened chat directly;
  dismissing chat restored the existing running activity rather than creating another.
- Xcode project / Info.plist lint and diff whitespace checks passed.

Screenshots are local artifacts in `.cache/live-activity-review/`:
`island-compact.png`, `island-expanded.png`, `lock-screen.png`, `chat.png`.

## Limits

The demo uses a single synthetic pet and strict fixed chat link; activity data has no
chat contents. Conversation text is memory-only and disappears on process restart.
The new entry UI is Chinese; the existing six-language developer tools remain available.
No App Group is required for Live Activities; the existing static widget remains gated
by its previous App Group setup.

`staleDate` bounds the session's displayed active status. A suspended/terminated app
cannot guarantee calling `end` at the deadline: the widget renders completion when
stale, and the app cleans up expired activities when running/returning to foreground.
Reliable timed background removal requires further lifecycle/push work. Full-duration
25/50 minute expiry, minimal island with competing activities, permission-denied UI,
non-island devices, physical devices and release signing have not been tested here.
The darkened Lock Screen screenshot is the simulator's always-on display state.

Reference: Apple's [Displaying live data with Live Activities](https://developer.apple.com/documentation/activitykit/displaying-live-data-with-live-activities).
