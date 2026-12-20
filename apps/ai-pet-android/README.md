# 白饭 Android

从 **0.2.294（101）** 起，白饭军团与白饭 V5 验收共用此工作树的 `cloud/src/main`、Rust 核心和一个版本定义。当前版本以 [cloud/build.gradle.kts](cloud/build.gradle.kts) 为准。个人语音的 Mac 端在 [tools/personal-voice](tools/personal-voice/README.md)。

| 安装入口 | 应用 ID | 使用方式 |
|---|---|---|
| 白饭军团 | `com.baifan.mobile` | 内置音色与已开通的专属音色 ID，使用普通语音网关 |
| 白饭 V5 验收 | `com.baifan.mobile.v5qa` | 新界面、相同的公共功能和元气小龙女个人语音，沿用原有配对，仅限本机测试 |

### 构建与接续开发

本目录下运行 `bash scripts/build-baifan.sh`。脚本在一个工作树中依次打包普通版和个人验收版，执行 Lint、独立 JVM 验证和 APK 内容检查。结果写到 `build/baifan/`，可传入独立输出目录。构建期间会校验输入文件是否变动。两次打包时素材清单的生成时间可能不同。实际安装时以对应输出目录的 SHA-256 为准。

1. 需要项目 JDK、Android SDK、NDK、Gradle 离线缓存、Rust 工具链及原始调试签名。个人验收版还需要 [本机配置](tools/personal-voice/README.md)。只构建普通版可运行 `bash scripts/build-cloud.sh -PbaifanTarget=regular`。
2. 所有功能在当前工程维护。修改版本只改 `cloud/build.gradle.kts` 中的一组 `versionCode` 和 `versionName`。个人资源仅加入指定的 debug 构建，普通版不读取个人音色 ID。历史 APK、冻结目录、旧打包脚本仅用于对照。
3. 升级时覆盖安装相同 ID 和签名的包。两种应用的登录、授权及个人配对各自独立。不要卸载已配对的应用、清空其数据或用旧包覆盖新版本。
4. [红米 UI 检查](scripts/redmi/ui.py)支持两种配置。语音与看屏端到端检查见[单应用测试卡](scripts/redmi/screen/README.md)。真机时间段只运行一个测试，实测前后核对包名与安装文件，结束时确认已挂断并停止共享。
5. 红米上体验全部功能请打开「白饭 V5 验收」。首页点右上角头像查看版本，在「伙伴声音」核对个人语音。需保持 Mac 语音中继运行。首页「更多 → 看手机屏幕」选择单个应用再开始语音。动作演示在「更多 → 陪伴工具 → 动作体验」。

## Kotlin 离线开发工程

Version **0.1.0-dev.4**. This standalone Kotlin project implements backend-independent M0 work. It is not a production client, launch catalog, account login, voice service, or billing integration. It imports no sibling app code.

## Components

- `core/`: pure Kotlin voice owner, monotonic lease expiry, session/turn/fencing identities with per-admission local epochs, admission checks, deliberate interruption recovery, mute, idempotent cleanup, simulated lease authority and deterministic audio/transport drivers.
- `core/`: synthetic catalog, account-bound selection, independent home region/language, six locale identifiers (`zh-CN`, `en-US`, `es-ES`, `ko-KR`, `ja-JP`, `fr-FR`) and transient bounded/reduced-motion presentation.
- `app/`: minimal native Activity with explicitly labeled offline controls. It can demonstrate fake start, reply, spoken interruption, network loss, transport restoration, deliberate resume, mute and stop. No audio bytes, credentials, history, raw microphone data or user content are persisted. A non-exported development `specialUse` foreground service owns a real small draggable overlay after explicit Show. It can remain on Home and has in-app, pet-tap and notification Stop controls. Overlay/foreground-service/notification permissions are declared; no network, microphone, billing or boot permission is present. See [service ownership and current evidence](docs/service-overlay-validation.md). The native development UI now has six selectable, independently persisted locales and an original geometric seven-pose pet with synthetic mouth controls. ASR/TTS remain unimplemented. See [presentation validation](docs/presentation-locales-validation.md).
- `scripts/prepare-shared-fixtures.mjs`: reads shared JSON fixtures and translates five explicitly supported voice scenarios to test-only TSV. Unknown scenarios/events/checkpoints fail. The wrong-account migration scenario is explicitly excluded because this app has no migration implementation.

All audio/transport ports are nonblocking, nonthrowing, non-reentrant contracts and called by a serialized owner. Future platform drivers must marshal callbacks onto the owner and convert hardware errors into pause/end events, never throw through cleanup. The current fake ports contain no hardware or consumer endpoint access.

## Run the core

Use JDK 17, Gradle **8.11.1**, Node 22+, and the pinned Kotlin Gradle plugin **2.2.10**:

```sh
./gradlew :core:check --no-daemon
```

Run from this directory. `check` prepares shared fixtures and runs the scenario executable as `:core:coreTest`; it is intentionally dependency-light and does not use JUnit. `:core:test` alone is not the scenario runner. Android plugin resolution is excluded by default so JVM checks do not need an Android SDK.

If Maven resolution is unavailable, the already downloaded Gradle distribution contains a Kotlin **2.0.20** compiler usable for a distinct portable compilation check:

```sh
JAVA_HOME="$PWD/.toolchains/jdk-17.0.21+9/Contents/Home" scripts/check-core-portable.sh
```

The fallback compiles the same production Kotlin sources and test sources, then runs them on the JVM; it does **not** compile Android code or verify the pinned Kotlin 2.2.10 Gradle configuration. Set `AI_PET_GRADLE_LIBS` if the Gradle 8.11.1 `lib` directory is elsewhere. Toolchains and generated outputs are ignored; no system-wide JDK/SDK install or account changes are needed.

## Native Android build

Use Python 3.11+, Node 22+ and JDK 17. The explicit setup installs pinned official SDK archives into the ignored app-local toolchain directory:

```sh
python3 scripts/setup-android-sdk.py
scripts/build-android.sh
```

Android plugin **8.9.2**, Gradle **8.11.1**, Kotlin **2.2.10**, JDK **17**; development minimum API **26**, compile/target API **35**, application ID `com.keepwork.aipet.dev`, versionCode **5**. These are development pins, not a statement of current Play submission eligibility. Production identifiers, signing, target SDK/store qualification remain release gates.

Version 0.1.0-dev.6 includes the offline work-animation gallery. Open **Work animation gallery** at the top of the home screen to browse nine characters with 100 six-second animations each, with 96 frames played at 16 fps. The gallery content is in Chinese. Android Back or the native Back button returns to the previous screen.

Gradle prepares the bundled gallery with the repository's `scripts/prepare-ai-pet-work-gallery.cjs` before packaging. The default output is in `app/build/generated/work-gallery/`. To reuse a dedicated gallery cache, pass `-PworkGalleryDir=/absolute/path/to/gallery-cache` to the build script. The exporter verifies the source artwork and uses cwebp (libwebp) to prepare compact 128-pixel frames for phones.

The build entry point runs core scenarios, debug packaging and Android lint, checks prerequisites, and prints the APK path on success. Tool downloads are separate from the build. Optional emulator setup and runtime evidence are described in [native validation](docs/native-validation.md).

Compatibility was checked against primary documentation on 2026-11-13: [AGP 8.9 requirements](https://developer.android.com/build/releases/agp-8-9-0-release-notes), [Kotlin Gradle/AGP compatibility](https://kotlinlang.org/docs/gradle-configure-project.html). Native microphone integration must separately satisfy [Android foreground-service type and permission rules](https://developer.android.com/develop/background-work/services/fgs/service-types).

## Runtime verification on this Mac

After the app-local emulator/system image and initialized `AiPetOfflineApi35` AVD exist, use the verified hardware-renderer profile from this directory:

```sh
python3 scripts/owned_emulator.py start --gpu host --boot-seconds 180
# Only after startup succeeds; stop the owned device even if smoke fails:
(
  trap 'python3 scripts/owned_emulator.py stop' EXIT
  python3 scripts/smoke-emulator.py --attach
)
```

The launcher requires actual hardware GLES in the emulator log and rejects a software fallback. It uses only the owned AVD, emulator ports 5584/5585 and dedicated adb 5039; it does not wipe initialized data or change global AVD settings. Evidence is written under `build/native-evidence/runs`. The optional `python3 scripts/targeted-runtime-checks.py --budget-seconds 300` checks font/Stop and removal/reopen behavior on the retained instance before full smoke. Other platforms can use their supported emulator renderer, but must verify the actual renderer and rerun acceptance; this Mac's auto/software profiles previously produced System UI ANRs. See [diagnosis and exact evidence](docs/runtime-diagnostics.md).

## Lifecycle policy and shared contract mapping

Capture starts only after an explicit start, a matching asynchronous grant, and fresh permission/entitlement/audio-focus/service-start eligibility checks. Lock/background affects presentation only. Phone calls, competing recording, audio-focus loss and network interruption discard playback and pause capture. Restoring transport cannot resume capture. Deliberate resume rechecks native eligibility and the still-live local lease. Muting persists across interruption/resume. End, sign-out, permission revoke, allowance exhaustion, takeover and expiry release audio and the lease, and cancel the owned turn. Late grants are released without disturbing an already active duplicate grant.

Output must match the exact session, fencing generation, current turn and per-admission local epoch (preventing stale output when a different account reuses synthetic identifiers); sequence must increase. Spoken interruption cancels the superseded turn and clears playback before accepting the next turn. A simulated second device needs explicit takeover. The old lease is immediately rejected by the fake authority and stops locally when notified or when its monotonic deadline is reached. The development fixture duration (30 seconds) and shell polling (500 ms while the process is scheduled) are **not** frozen production watchdog budgets or device timing measurements.

The shared `contracts/ai-pet/fixtures/voice-lifecycle-scenarios.json` is consumed at test time. Its five voice scenarios pass through an explicit adapter. The agreed terminal expiry/revoke semantics require fresh explicit admission; the harness asserts native `ENDED` directly against the updated shared checkpoints, without normalization. A fresh explicit start and new lease are required; reconnect and `resume` cannot revive it.

`Lease.fence` corresponds conceptually to shared `leaseGeneration`, and `TurnKey.turn` to `turnGeneration`; Kotlin uses monotonic local expiry, whereas a future service adapter must validate authoritative expiry and derive a bounded monotonic deadline. These are local domain objects, not JSON DTOs. Home-region/device/usage-admission fields and canonical authentication, catalog eligibility/rights, stream codecs, error envelopes, entitlement and release settlement mapping still need verified service contracts. Do not serialize these local classes as if they were the shared schema.

## Evidence and remaining gates

- Pinned Gradle **8.11.1** / Kotlin **2.2.10** / scoped Temurin JDK **17.0.21**: `:core:check` **BUILD SUCCESSFUL**, 23 local scenario groups (including 100 concurrent revoke/output races) + all 5 shared voice scenarios passed.
- Pure Kotlin source compiled and executed on a scoped JDK 17 using the Gradle-bundled Kotlin 2.0.20 compiler: **23 deterministic local scenario groups + all 5 shared voice scenarios passed**.
- Native Android dev.4 debug APK built successfully; lint has 0 errors / 6 development warnings. Final APK full runtime smoke **passed on 2026-11-15**, using verified Apple M5 hardware GLES on the isolated API 35 emulator: six locale selections/persistence, seven poses/preview controls, normal/2x font final Stop, Home/drag, all three overlay Stop paths, revoke/restore and force-stop/reopen without resurrection. Separate early-session checks also passed real reopen interaction and timed Stop acceptance. See [presentation validation](docs/presentation-locales-validation.md) and [renderer/diagnostic evidence](docs/runtime-diagnostics.md). Original tested device settings were restored and read back; owned emulator/adb process and ports verified closed. No physical device tested.
- Real microphone, production-qualified foreground service and cross-app overlay/input behavior, echo cancellation, audio routes, lock/background OS scheduling, interruption latency/power, process-death recovery and permissions: not implemented/device-gated. The shell uses fake resources and ends them on Activity destruction; it is not evidence of native continuous voice.
- Login/recovery, official licensed catalog/assets, history sync/migration/deletion, remote authority/fencing, usage settlement, store billing, regional and six-language service quality: external-gated.
- No production deployment, signing, distribution, real-account copy, microphone use or consumer service connection occurred.

### KeepWork Extension 移动版

**小龙女陪伴和悬浮桌宠**　白饭从 0.2.283（90）起在 Android 9 及以上接入 189 个本地动作和同名音轨。选择小龙女，在「右上角头像 → 伙伴声音」设置动作声音。默认「低频」，也可选「仅互动」或「关闭」。普通文字按用户当轮原话选动作，少数短句可发声。用键盘发送「表演机械舞」可点播指定动作。拖动时只在松手后尝试发声。语音对话、听写、屏幕共享和专注时，动作声音保持安静。

经典 V2 悬浮中的小龙女与 V5 共用角色大小。默认根据最小屏幕宽度自动选取 160–240 dp，可在「右上角头像 → 悬浮外观」手调 120–400 dp，点「重置」恢复自动选择。

**逐条试听**　在「动作图册 → 小龙女动作体验」或「更多 → 陪伴工具 → 动作体验」试播全部 189 个动作。右上角「音效」独立于日常声音，默认关闭并记住选择。155 个动作说短句，34 个使用哈欠、呼噜、轻笑等非语言人声，全部采用同一 Chibi 音色。单播结束后停在末帧，保留原片动作，取消额外的整身循环缩放。详见[分阶段方案与体验方法](../../docs/baifan-dragon-motion.md)。

从 0.2.282（89）起，在 V5「右上角头像 → 伙伴声音」对比本地动画原声和豆包试听。普通版默认萌丫头，个人验收版支持已配对的元气小龙女。详细步骤见[小龙女声线](docs/cloud-companion.md#小龙女声线)。

`:cloud` 构建 ARM64 Android 8+ 的 KeepWork Extension。应用 ID 由 `brand.config.json` 决定。云端版支持跨应用悬浮、麦克风前台服务、应用内语音、手机屏幕共享和电脑配对。同名会话按稳定短码区分。共享通话就绪后，可从快捷操作直接打开键盘或停止共享。打开键盘暂停语音和自动采样，保留共享授权。角色大小可调至 400 dp，窄屏按可用空间显示。可在「右上角头像 → 语音与隐私」开启「扬声器外放增强」，下次通话生效。支持的设备会在每段增强回复开始时短暂缓冲，降低来包不均引起的停顿，短句收完即播。增强模式实际通过手机扬声器播放时，不再仅凭麦克风音量自动停播。可点角色或打断键立即停止，口头插话需等待服务端识别。断线重连收到同一版会话时清除断线提示，保留失败切换的重试入口和未确认操作的提醒。请核对电脑名称和两端的六位数字，手机唤醒并返回应用时会重新检查有效期，过期或连接中断后请重新申请。登录提示会显示原目标，目标变化后需重新核对。列表首次定位当前项，刷新时保持可见行。同名工作区和同名会话均有稳定短码，旧的切换和中断按钮不会操作新目标。电脑截断的消息标明为片段。图鉴按随包的本地地址读取场景。镜像或图标地址填写错误时保留原来的下载设置。图标配置源切换后保留当前图标，旧计划与迟到的旧配置失效。带编号的下一轮语音会忽略上轮迟到的播放片段。审批显示原电脑的策略，回执编号冲突时保留待确认状态。记忆预览过滤敏感内容并去除首尾空白。语音回复播放兼容 24 kHz 的 PCM16 与 Float32 音频分片。跨区后若语音服务启动请求被系统拒绝，手动重试保留原静音选择。「我的」顶部显示应用名称、版本号和构建号，空间不足时换行。清除本会话或接续电脑新回复后，旧记忆确认和仍在排队的保存失效。旧的接续按钮不能暂停新通话。更改接续授权、调整角色记忆权限、清空会话或采纳电脑新回复后，正在核对登录或等待进入前台的旧语音请求失效，需重新点麦。手动切换目标也会取消排队的旧请求。取消登录后忽略旧页面的结果。从后台回到登录页时重新核对。带有效期的登录过期后，需重新登录才能继续语音和文字对话。权限按操作申请。详见[悬浮对话使用与验收](docs/cloud-companion.md)。原生工作区和内置 KeepWork Chat 共用应用私有目录。创建、读取、编辑与列举文件经过产品 `apps/aichat-rust/src-tauri` 的移动入口与嵌入式 Rust MCP。聊天页面通过发往指定 HTTPS 顶层来源的 WebMessagePort 使用工具，文档导航会关闭旧端口。

在经典「工作区」点「体验 V5 陪伴」进入新版。底部只有「陪伴」「记录」「我的」。点角色脚下的工作区，再选会话或新建，接入成功后打开对应的工作会话。本机文件和电脑配对可从「我的」进入。普通语音开始后持续倾听，安静时不会自动断开。应用不会因无操作自动待命。「夜间待命」仅手动开启。在「我的」可返回经典界面。切换界面前先结束通话，之后按需重新开启悬浮。

在「更多 → 看手机屏幕」或「右上角头像 → 语音与隐私」可按次开启看屏对话。通话中需先手动挂断再授权。清除本机语音和文字记录需在空闲时核对目标并确认。语音收音时每 1 秒在本机内存更新一张截图，只在伙伴需要看屏时上传最近一张。旧截图被替换、满 2.5 秒或停止共享时自动清除，不写入文件或相册。共享期间发送陪伴文字会附带一张新截图。用悬浮窗在目标应用中提问，可随时停止。详见[手机屏幕共享](docs/cloud-companion.md#手机屏幕共享)。

动作目录随包安装，点击工作名称后才下载对应图集。客户端校验 SHA-256 后写入系统缓存，按最近使用时间淘汰，容量上限 96 MiB。系统清理缓存后再次点击会重新下载。

在现有 JDK 17、Gradle 8.11.1、Android SDK 35 构建环境中安装 NDK 27.2.12479018 和 Rust 的 aarch64-linux-android 标准库目标，再执行 `scripts/build-cloud.sh`。输出为 `cloud/build/outputs/apk/debug/cloud-debug.apk`。
