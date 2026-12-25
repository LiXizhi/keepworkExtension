# KeepWork Extension for iPhone

The iOS application builds and links `apps/aichat-rust/src-tauri` and stores its workspace in the app's Documents/KeepWork directory. The classic workspace tab (我的 → 本机文件 in V5) lists files, opens them for editing and saves content using the mobile Rust MCP tools. KeepWork Chat uses the same root through its main-frame WebKit JSON-RPC bridge. AI Pet provides the companion and the on-demand cloud gallery with a 64 MiB verified cache.

Version 0.1.0-dev.59 supports iOS 17 and later. Building requires Node.js, Cargo and the Rust targets for the chosen SDK and architectures. Physical installations require signing the application, Widget and PhoneScreenBroadcast extension. The simulator distribution is for an Apple Silicon Mac running Xcode.

AI Pet also includes a personal remote-agent console (`keepwork-mobile-relay/v1` over strict `https://`, Bearer token stored in Keychain only) with foreground continuous voice input (`SFSpeechRecognizer` + `AVAudioEngine`, released immediately on backgrounding/interruption) and ActivityKit Dynamic Island / Lock Screen live status synchronization (`/v1/live-summary/events`, strictly bounded ≤ 1 KiB with no raw transcripts, paths, or credentials).

## V5 in dev.57 (build 59)

The bottom tabs are 陪伴, 记录 and 我的. Tap 工作区 below the character to browse a directory, then choose a session or 新建会话. The list starts in the selected directory. Tap its scope to browse all loaded sessions. Only a successful selection opens that conversation, its pending approvals and the task editor. Canceling or failing to attach keeps the previous target and drafts. Before pairing, both controls offer 电脑配对与管理. The in-app floating view keeps the local file browser available underneath.

The floating 快捷操作 menu offers 全屏陪伴, 角色动作, 电脑任务与审批, 偏好与授权 and 停止悬浮. Keyboard input during calls and stopping active screen access share the second position. Find temporary edge docking, voice controls and screen access in 偏好与授权. Use 我的 → 悬浮外观 to restore 快捷切换 if previously disabled.

Tap the microphone to start ordinary chat. During an active call the client continues listening after each reply, without a silence or duration limit. Choose 仅普通聊天 to exclude workspace context. Authorized workspace voice retains its limits. Muting or pausing stops capture immediately and releases an ordinary call after three minutes. Hang up to end the call immediately. System interruptions and service availability still apply. The app does not enter night mode automatically.

## Previous builds

In dev.56 (build 58), live screen sharing samples once per second when ReplayKit provides video. The phone keeps one frame in memory, replaces it on the next sample and clears it after 2.5 seconds or when sharing stops. The app saves no live screenshots to Photos or disk. Manually selected images retain their two-minute window, and removing one leaves the original in Photos.

In dev.55 (build 57), landscape search temporarily hides the picker footer so a session's workspace stays visible above the keyboard. Close search to restore New Session or Manage Computers.

In dev.54 (build 56), the tool menu and its settings share a fixed close button. At accessibility text sizes the menu opens at full height and the focus and night controls use text labels.

In dev.53 (build 55), matching workspace names also use stable tags. A timeout leaves the previous conversation in place. Live questions skip black or almost empty frames. Check the screen and ask again when its contents return. This check cannot recognize private content in other apps.

In dev.52 (build 54), select **更多工具 → 更多设置** for appearance and connection settings. The session picker distinguishes the current target from the list being searched. Clearing the current conversation requires confirmation while idle. A selected photo has a separate removal action. Live sharing shows when muted, and rechecks the captured frame and device lock before sending.

In dev.51 (build 53), switching sessions while idle keeps the voice status unchanged. Explicit call errors still take precedence.

In dev.50 (build 52), the V5 session picker shows a stable short code for matching titles. Unmuting live voice requires a new screen sample captured after the microphone was unmuted. Manually chosen photos and separate text requests keep their own sharing rules.

## Phone screen sharing

Sign in, open **看手机屏幕** in the classic voice panel or **快捷操作 → 看手机屏幕** in full-screen V5 or **快捷操作 → 偏好与授权 → 看手机屏幕** when floating, and tap **持续共享手机屏幕**. Use the system broadcast picker to start **白饭军团看屏幕**. Start voice before switching to another app. Ask about a particular screen, for example “这个页面怎么返回？” The voice model can request a single fresh observation for that turn. To talk about a specific screenshot after returning to the companion, choose **只选一张截图** before starting a call or typing a native text question. The selected image expires after two minutes. The simulator supports this option.

Screen sharing starts off. The red stop button, system stop, call pause or hang-up, sign-out, switching conversations and entering pairing or web chat revoke access. Screen capture does not activate the microphone or grant input control. Avoid displaying passwords, verification codes, messages or private notifications. ReplayKit can omit protected content. Muting blocks voice observation requests. In-call keyboard messages in the classic view are text-only. Web chat, the Mac screenshot preview and computer tasks do not attach phone images.

The [ReplayKit picker](https://developer.apple.com/documentation/replaykit/rpsystembroadcastpickerview) and [sample handler](https://developer.apple.com/documentation/replaykit/rpbroadcastsamplehandler) use the iOS 17–26 APIs. Sign all three targets with the same team. The extension ID follows the configured app ID with the suffix `.screen`. The app keeps its private Keychain group first and has [access to the extension group](https://developer.apple.com/documentation/xcode/configuring-keychain-sharing) for a one-use port and key, valid for 45 seconds. The extension has no access to the app's login or pairing credentials. No Widget App Group is needed. Without the required signing profile, select an existing screenshot.

The extension ignores audio, limits the long edge to 1440 pixels and sends at most one encrypted frame per second over IPv4 loopback. The extension skips missed samples when a local write is busy. A session ends within ten minutes. Frame lifetime starts at capture and includes encoding and transport time. The app rejects live frames aged 2.5 seconds or older when received and before sending a question to the model. No image file, upload URL or screenshot payload is written to the transcript. On a visual question in a supported voice call, the app sends the question and image to the existing Keepwork HTTPS chat service and returns a short observation to the trusted voice gateway. With sharing enabled, an out-of-call native text message includes the image directly. The service can process sensitive visible information and the answer itself may describe it. Stopping cancels pending work and prevents further capture but cannot retract content already sent.

Offline checks for one-second sampling, automatic cleanup, timer cancellation, frame authentication, replay, size and freshness can run on macOS with `swiftc -swift-version 6 Shared/ScreenLink.swift scripts/ScreenLinkCheck.swift -o .cache/check-screen-link && .cache/check-screen-link`. Check the built app with `python3 scripts/check-screen-package.py /path/to/AIPetDevelopment.app`. Run the portable checks below for request construction and gateway restrictions. Signed-device acceptance should verify picker cancellation, explicit start, app switching during a call, rotation, stale or protected frames, interruption, mid-request stop, a second question after barge-in and the ten-minute deadline. Use a synthetic page and confirm the next normal call has no screen access.

## V5 preview in dev.48 (build 50)

Classic and V5 keep the current screen available through inactivity. The app ignores the former idle timeout, including values saved before the upgrade. In V5, tap 夜间待命 to open the night screen and 退出夜间待命 to return. Tapping the pet opens Chat. With Live Activities enabled, the night screen can also offer a Chat shortcut on the Lock Screen or Dynamic Island. iOS still controls screen locking and background execution.

## V5 preview in dev.47 (build 49)

Expanded messages keep the full return button label visible at large text sizes. The button has a minimum touch height of 44 points.

## V5 preview in dev.46 (build 48)

Focus timers now reconcile after the sheet closes. Returning from Settings clears revoked Live Activities. Dictation ignores obsolete permission callbacks, and screenshot revocation clears previews and pending thumbnails.

## V5 preview in dev.45 (build 47)

Web microphone requests require a finished, trusted page. After a failed navigation, retry loading the page before requesting the microphone. Voice privacy and standby settings explain when Live Activities may appear.

## V5 preview in dev.44 (build 46)

Closing a web page before its first document loads cancels that attempt. Open documents keep their drafts. The next identified voice turn can play even if the previous answer lacks its audio end event. Conflicting receipt identifiers keep submissions pending. Memory previews trim whitespace, filter sensitive tokens and preserve whole characters at the storage limit.

## V5 preview in dev.43 (build 45)

Standby stays out of the way while an approval or receipt needs attention. Changing the icon configuration source clears the previous schedule and prevents delayed responses from restoring it. Invalid addresses leave the current source intact.

## V5 preview in dev.42 (build 44)

Starting playback keeps subtitles that arrived early. If a new turn replaces an unfinished reply, the transcript marks that reply as interrupted before the new turn. Confirming a role change ends the call once. Compact and expanded messages identify truncated source text.

## V5 preview in dev.41 (build 43)

Work now shows the companion button as text. If an authorization or context change cancels a voice request before its task starts, both companion views require a new tap.

Work can show the floating companion directly. Reselecting Work keeps it on screen. Temporary edge docking is the first tool when the floating companion is idle. Turning off quick switching keeps workspace and session selection available under More after pairing.

A late local file read cannot open an editor after navigation. During a save the editor temporarily locks its inputs. A trusted main page returning HTTP 5xx offers a retry without completing login.

The profile shows the installed build number. After an interruption, the player checks the nested response identifier when the top-level identifier is missing, null, or empty.

Ending a focus timer in the classic view also ends it in V5. Starting a new classic timer replaces any paused V5 timer. Returning from the background during a pause keeps the remaining time.

A manual retry preserves mute after a failed voice resume or reconnect. Hanging up in the app or stopping the current call from the lock screen clears the saved choice. Delayed media commands from earlier calls are ignored. Muting while a workspace switch is pending also applies to a manual retry if the connection drops.

The 24 kHz reply player accepts PCM16LE and normalized Float32LE. When the gateway omits the sample width, the player checks the first non-silent samples once per reply and defaults to PCM16 for ambiguous short replies. A split sample carries over only within that reply. Cancellation discards pending bytes. Muting, unmuting and response boundaries clear the speech counter so that earlier audio cannot interrupt the next reply.

Dictation, speech authorization and lock screen callbacks can arrive on background queues. The app now accepts those callbacks off the main thread and keeps UI updates on the main actor.

The microphone callback converts audio on the audio thread at the active input rate and passes a copy of the 16 kHz PCM to the call coordinator. If an audio route change stops the engine, capture pauses until you choose to continue. The previous mute setting stays in effect.

Voice shows listening after the current microphone stream delivers a valid PCM buffer. If no buffer arrives within three seconds of starting or resuming capture, the app ends the call and prompts you to retry. Pausing or ending a call invalidates queued audio for the old stream.

Voice Mac controls report pending approval, completion and unconfirmed outcomes separately. The phone checks any explicit tool and action against the request before accepting an approval card or reporting completion. Older relays may omit those fields. Conflicting screenshot data leaves the previous preview unchanged. Only a fixed status summary is returned to voice. Approval cards, application names, images and relay error details stay on the phone. Check uncertain outcomes on the original computer before retrying.

Pairing checks the candidate before replacing an existing connection. Mac approvals and previews are scoped to the paired device. System returns wait for an open editor to close. New files require a parent listing and an exclusive create. Edits check the original UTF-8 bytes and pass their SHA-256 digest to the local file writer for a second check at save time. Sign-out also invalidates pending login callbacks.

The classic layout remains the default. Open 设置 → 体验 V5 陪伴 to opt in. 我的 → 返回经典界面 switches back. The four tabs share one relay coordinator. The companion floats only inside the app. Open 陪伴 for the full-screen view. The character starts at 160 pt, scales from 120 to 200 pt, and uses bundled portraits when animation assets are unavailable. Paired sessions expose workspace and conversation controls below the character. On compact layouts a sheet holds the picker.

A successful login or microphone grant still needs an explicit tap to start. Use the keyboard without enabling the microphone. When the active provider lacks native text support, opening web chat requires confirmation and keeps the draft local. Voice tasks require a review of the destination and text. Removing a saved screenshot permission on the paired computer leaves macOS privacy settings unchanged. System voice cards omit the transcript and return to the app without turning on the microphone.

Run `scripts/smoke-simulator.sh --v5` with an isolated simulator build to capture classic, first-use and companion launches. This run uses launch defaults and cannot establish UI interaction, pairing, microphone, Live Activity or signed-device behavior.

## Voice and fast switching in dev.24

AI Pet opens first. A tap starts realtime voice after microphone permission and login checks. A live call can continue with background audio. iOS keeps the character, speech bubbles and workspace/session selectors inside the app. The Lock Screen and Dynamic Island show a limited task view and can open the app. They never activate capture.

- Opening a selector pauses capture. Choose a workspace to resume its last binding, or select a managed session or available native thread. Confirm changes of workspace, role, backend or account. For a native thread with just a directory name, the picker requests confirmation of the current workspace and default account. The relay must verify the actual directory before the switch. Tap to resume after confirming or cancelling. If attachment fails, the original target stays selected.
- The first call in a workspace offers plain conversation or sharing recent, complete question/answer pairs with the voice provider. The grant belongs to the current login, computer and workspace. Token rotation may prompt again. Revoke it in the voice menu. Relay character memory requires the paired computer's scoped mapping. Saving a conversation excerpt requires a separate confirmation.
- Draft text stays in Keychain, scoped by login, computer, role, backend, agent account, workspace and conversation. Voice bubbles stay in memory. Changing login or computer clears that cache. Switching between conversations keeps up to 100 previous lines per cached conversation.
- Review the destination and exact prompt before dispatching a realtime agent task. A missing receipt keeps the task unconfirmed. Synchronize the session to check its status. The client never recreates a missing session and resubmits a turn automatically. The remote console still supports local dictation, Mac controls and approvals for earlier sessions.

For device QA, test a muted switch, a cancelled picker, two different roots with identical display names, unavailable and busy targets, a lost turn response, login change, and lock/unlock with a live call. Verify capture resumes only after a tap, matching receipts unblock submission, and previous-session approvals address their original session. The portable checks exercise filtering, scope and receipt checks. They do not validate a live microphone, provider, relay or Apple system surface.

## Dev.4 offline foundation and validation

The **0.1.0-dev.4** companion foundation used policy contract `ios-offline-policy-v1`. Its local demo handled its own scripted conversation, microphone simulator and Widget state.
The Swift package has no external dependencies or cross-app imports.

Current presentation verification and walkthrough: [SLICE4-VALIDATION.md](SLICE4-VALIDATION.md).
[HUMAN-REVIEW.md](HUMAN-REVIEW.md) remains the dated dev.3 review record.

## Portable checks

From this directory:

```sh
SWIFTPM_MODULECACHE_OVERRIDE="$PWD/.cache/modules" \
CLANG_MODULE_CACHE_PATH="$PWD/.cache/clang" \
swift run --disable-sandbox --scratch-path .build \
  --cache-path .cache/swiftpm --config-path .cache/config --security-path .cache/security \
  AIPetCoreChecks
```

The executable suite uses throwing assertions/nonzero failure exit because this host's
CommandLineTools installation lacks `Testing`. `swift test` is not its entry point.
`--disable-sandbox` disables SwiftPM's nested build-script sandbox (unsupported inside
this host sandbox), not host permissions. No plugins/downloads run. Outputs are ignored.
Swift 6 language mode; iOS 17/macOS 14 minimum candidates.

The five shared voice scenarios are read directly from
`../../contracts/ai-pet/fixtures/voice-lifecycle-scenarios.json`; unknown scenarios/events
fail. `wrong-account-migration` is explicitly outside this native component. Shared
integer turn generations map to fresh local UUID fences, and lease generations map
directly. Every supplied checkpoint is asserted. Mock admission checks are not service
authority; local domain models are not production wire schemas.

## Native build (separate, installs nothing)

```sh
./scripts/build-simulator.sh
# For a nonstandard installation, without changing global xcode-select:
DEVELOPER_DIR=/path/to/Xcode.app/Contents/Developer ./scripts/build-simulator.sh
```

The script uses an explicit SDK-only target build, so compilation does not require
a bootable simulator runtime. It requires full Xcode plus the iOS Simulator SDK, fails if missing, builds
the app and embedded widget, and reports the verified `.app` artifact path under
`DerivedData/Build/Products/Debug-iphonesimulator/`. It does not download components,
accept licenses, sign in, change developer selection or boot a simulator.
Use `AIPET_DERIVED_DATA="$PWD/.cache/qa-derived-data"` for an independent QA build;
its module cache and products stay separate from the owner build. Xcode's system
services/user package caches still require normal host access in sandboxed environments.
Signing is disabled for this development build. The smoke script reads the app identifier and URL scheme from the built Info.plist.
Setup/download remains separate from this command and from portable tests.

After a successful build and with the iOS 26.5 runtime installed:

```sh
./scripts/smoke-simulator.sh
```

The smoke script creates a disposable iPhone 17 in `.cache/smoke-devices`, installs
and launches only this offline app, records screenshots, submits allowed/rejected
synthetic link requests, then shuts down/deletes only its own device. iOS may require
Open confirmation; link requests alone do not establish app-level delivery. Boot and
operations have explicit timeouts. It uses the same optional
`AIPET_DERIVED_DATA`. `AIPET_SIM_RUNTIME` and `AIPET_SIM_DEVICE_TYPE` may override the
pinned defaults. Downloads remain separate; see Apple's official component installer.
The automated smoke alone does not assert Widget interaction. Separate
[interactive validation](INTERACTIVE-VALIDATION.md) verified generic Home Screen
Widget rendering, tap/open and both in-app link outcomes; App Group sharing is still unconfigured.

See `VALIDATION.md` for the current toolchain and actual native build evidence.

## Implemented policy

- Main-actor voice owner with isolated native I/O/provider interfaces and test doubles.
- Explicit start/resume checks context, microphone, entitlement, audio session,
  native start eligibility, transport and lease validity. OS/network recovery and
  visibility changes cannot start capture; mute survives interruption.
- Session/lease/local-epoch/turn fences, monotonic output sequence checks, stop/flush,
  best-effort cancellation, late-output rejection and fresh fences per turn/recovery.
- Expiry/revocation ends and releases the lease; fresh explicit admission is required.
  Delayed revoke callbacks cannot terminate a newer lease. Permission/allowance loss,
  end, sign-out and account/persona/conversation changes release local resources.
- Six locale identifiers: `zh-CN`, `en-US`, `es-ES`, `ko-KR`, `ja-JP`, `fr-FR`.
  Identifier coverage is not completed translation or ASR/TTS validation.

The production adapter must deliver interruptions/revocations, run a bounded monotonic
lease watchdog, map server expiry to a trustworthy deadline and discard buffered audio.
The injected `Date` policy is deterministic; clock-skew handling, native audio,
background scheduling and watchdog timing remain gates. Cold launch never starts voice.

## Durable widget snapshots

`FileWidgetStorage` stores a fixed filename in a dedicated app-owned directory using
atomic replacement, bounded reads, restricted file permissions and explicit throwing
I/O. It rejects symlinks/nonregular files, malformed JSON, unsupported schema versions,
invalid identifiers and oversized data. The read-only static API lets WidgetKit read
without creating directories or clearing state. Filesystem IDs never form paths.
The app is the sole writer; the widget is a read-only consumer. This is atomic visibility,
not a claim of power-loss-proof filesystem transactions or multi-writer synchronization.

`WidgetSnapshotStore` scopes callbacks to an ephemeral token. Sign-out/account change
invalidates the token before clearing storage; cold app initialization clears previous
snapshots before authorization. Failed I/O is exposed as `lastStorageError`; publication
and local presentation fail closed until a successful clear/reselect. An OS-denied
removal can leave a previous disk file; this is surfaced as failure, never claimed as
successful deletion. Retrying clear is required. Tests cover genuine temporary-file
replacement/removal, concurrent readers, corruption, size/schema limits, symlink
isolation, failure/retry and cold/account transitions.

Snapshot fields contain only opaque persona/appearance/conversation IDs, locale and
timestamp, with no message, account ID, credential, URL or audio. Future real-account
integration still needs an authorized catalog/identity adapter and retention review.

## Widget development path

The Xcode project embeds a real `AIPetDevelopmentWidget` extension using a static
WidgetKit timeline. The app can publish/clear a synthetic snapshot, request timeline
reload and handle only the exact `baifan://preview` link. Links contain no
account/conversation ID and cannot activate voice. Unsupported URLs are rejected.
The widget renders generic text, not opaque IDs or private conversation content.

Sharing is **unconfigured by default** and fails closed. Both targets read the optional
`AIPetDevelopmentAppGroup` Info.plist value from `AIPET_APP_GROUP`. No App Group
entitlement or production group identifier is fabricated. To test actual shared
containers, a developer must supply their own registered development group, add the
matching entitlement to both targets and configure their signing team as needed.
`Config/Local.xcconfig` and `Config/*.local.entitlements` are ignored for local setup.
The shared bridge accepts only the three synthetic dev IDs. A future production
adapter must replace that fixture gate using verified current-account authority.

The app clears snapshots at cold start and on development sign-out and requests
`WidgetCenter.reloadTimelines`. The widget also supplies an unavailable timeline entry
at the synthetic snapshot's 15-minute expiry. OS reload scheduling/cached rendering is
not synchronous and still requires device validation; no immediate on-screen purge
claim is made. The static widget does not provide animation, an overlay, background audio or automatic voice capture.

## Outstanding gates

Native app/widget compilation and iPhone 17 simulator install/launch are verified;
UI screenshots and precise scope are recorded in VALIDATION.md. Device
App Group sharing, shared-preview widget updates/sign-out, 30-minute background/lock audio, Bluetooth,
phone/recorder interruptions, echo/speech detection, power and latency remain unverified.
Backend account/home-region identity, catalog rights, history, leases/providers,
quota/settlement, billing, production translations/speech quality, signing and distribution remain external.

Official references checked 2026-11-13 (Asia/Tokyo):

- [Xcode resources](https://developer.apple.com/xcode/resources/)
- [Xcode App Store](https://apps.apple.com/us/app/xcode/id497799835)
- [Swift Package Manager](https://docs.swift.org/main/documentation/packagemanagerdocs/)
- [Audio interruptions](https://developer.apple.com/documentation/AVFAudio/handling-audio-interruptions)
- [Creating a Widget Extension](https://developer.apple.com/documentation/widgetkit/creating-a-widget-extension)
- [Widget timelines](https://developer.apple.com/documentation/widgetkit/timelineprovider)

## Development presentation (dev.4)

App copy is bundled for zh-CN, en-US, es-ES, ko-KR, ja-JP and fr-FR. The language
picker persists a device-local preference independently of account/home region.
The static widget uses system language unless a validated, unexpired synthetic
shared snapshot supplies a language; selecting an app language does not publish it.
Both app and extension include the Swift Package JSON resource bundle. Direct
swiftc policy harnesses compile without Bundle.module and do not exercise resources.

The original geometric pet has seven manual demo poses and a synthetic speaking
mouth slider. It has no catalog identity, microphone, timer, or continuous animation.
Reduce Motion, inactive/background and invisible states suppress animation and
close the mouth. Text uses system fonts and scrolling layout; the pet has a localized
VoiceOver label, and pose/language pickers and mouth slider expose native controls.
