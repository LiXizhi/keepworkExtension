# `apps/aichat-rust` 验证与冒烟测试清单

## 2026-12-12 Windows TV 直接收起只有中点的草稿（0.2.576 开发版）

0.2.575 实机日志显示 19 次 TV 返回时面板展开且草稿非空。日志不记录正文。新增的三个回归用例在该版本失败。0.2.576 在 Windows 收到 TV 返回时直接检查整个草稿，无论中点来自原有内容、键盘、输入法还是粘贴。混合文字仍先清空，Mac 返回行为不变。

TypeScript 检查通过。相关 Node 测试通过 179 项，跳过 1 项 macOS 测试。Windows WebView2 `--tv-editor` 五种情形均通过，包括先输入三个中点、等待 120 毫秒后再模拟 TV 短按。页面和原生状态均收起，草稿清空。新版本尚待实体遥控器复测。

## 2026-12-12 Windows TV 键与中文输入法中点（0.2.575 开发版）

0.2.574 对单个中点和连续输入中点的新增回归均失败。修复后，TypeScript 检查通过，桌宠和遥控器相关 Node 测试通过 178 项，跳过 1 项 macOS 测试。用例覆盖中文输入法、连续按键、无可识别按键的输入、粘贴、原有草稿、会话切换和迟到的按键确认。

Windows `voice-arbitration-smoke.exe --tv-editor` 在聚焦的 WebView2 中投递三次中点 `WM_CHAR`，确认收到三次输入、模拟 TV 按住期间清空、松开一次后页面与原生面板均收起。无字符、反引号、逗号也通过。此项使用模拟 RC003 和临时桌宠测试页面，未覆盖实体遥控器和实际输入法。

## 2026-12-12 Windows TV 键输入逗号（0.2.574 开发版）

修复前，空框收到 `Comma` 后再收到同一次 TV 返回事件，只清掉逗号，面板仍展开。修复后，回归测试覆盖半角和全角逗号、按键与实际字符不同、时间不匹配、已有草稿和普通键盘输入。TypeScript 检查通过，桌宠和遥控器相关 Node 测试通过 176 项，跳过 1 项 macOS 测试。

Windows WebView2 使用当前桌宠源码生成的临时测试页面。`voice-arbitration-smoke.exe --tv-editor` 分别模拟未输入字符、输入反引号和输入逗号。一次 TV 松开后三种情况下页面与原生状态均为空且面板已收起。`--pet-visibility-only` 也通过。未实测实体 RC003。

## 2026-12-12 Windows 教师课堂与小布米（0.2.573 开发版）

- Rust 在 Windows 运行 `cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --features dev-bins --lib --quiet`，647 项通过，15 项忽略。测试进程将回环地址加入 NO_PROXY，避免本地故障桩收到代理返回的 502。
- 桌面端 TypeScript 检查通过。桌宠、启动桥接、原生按键、遥控器、标题栏、Bumi 控制和运动共 10 个 Node 测试文件，662 项通过，9 项跳过。Edge 以源码与模拟状态检查遥控器和 360 × 620 桌宠布局。AIChat 的 4 项课堂流程与 27 项桌宠回归使用隔离接口。
- 本次新增的 Windows 能力为 `classroomTeacherVersion: 1`，只允许受信任的主页面查询状态、打开设备设置或切换至就绪的课堂桌宠。旧版页面不调用这些方法。没有该能力的桌面端或浏览器保留普通课堂入口。未更改 MCP 合同。
- 实机待验证。用 RC003、Windows 键盘、WPS 和 PowerPoint 核对空闲翻页、语音唤起、讲解后静候、方向键图标、菜单选择、TV 逐层返回和双按显隐。另核对小布米在失焦、连接中断和停止失败时的实际状态。测试覆盖停步请求与动作门控，无法确认固件是否中断预设动作或机器人是否已站稳。

## 2026-12-12 Windows TV 与空桌宠输入框（0.2.571 开发版）

0.2.570 的返回测试从桌宠路由开始，漏测了 WebView2 先收到扫描码 `0x29` 对应字符的情况。旧版在此模拟用例里清掉了字符，面板仍然展开。新版按 RC003 按下时间关联同一次输入，在按键前为空时收起。普通键盘单独输入反引号仍可正常编辑，已有文字时首次返回只清空。

新增 `voice-arbitration-smoke.exe --tv-editor`，在 Windows WebView2 里通过语音轻按操作聚焦空输入框，分别模拟正常拦截和向焦点窗口投递字符的按键序列。两次均在一次 TV 松开后确认编辑框为空且原生和页面面板均已收起。`--pet-visibility-only` 也通过。测试用例模拟 RC003 输入，未覆盖实体设备到 Windows 的无线链路。

TypeScript 检查通过。相关 Node 用例通过 186 项，跳过 macOS 原生测试 1 项。Rust `remote_voice::home_windows::tests` 通过 18 项，忽略 1 项需要实机的测试。

## 2026-12-12 小米遥控器返回操作与分平台按键说明（0.2.570 开发版）

修复前，模拟 WebView2 遮挡和草稿清空回执延迟的两个用例均未能在一次 TV 操作后收起空面板。修复后，Windows 的 `voice-arbitration-smoke.exe --pet-visibility-only` 在真实 WebView2 中模拟遮挡并通过原生返回路由，确认一次按键后面板和宿主均已收起。带草稿时依次清空、收起，双按隐藏和恢复也通过。

TypeScript 检查通过。桌宠、遥控器、布局与架构相关测试 189 项通过，跳过 1 项 macOS 原生测试。通过 Edge 加载两种平台的模拟配置，核对左侧按键说明、热点提示、拦截开关及 940 × 740 窗口布局。本轮没有使用实体 RC003、Mac 真机或 WPS 放映。验收步骤见[按键操作手册](docs/remote-control-keys.md)。

## 2026-12-12 Windows 后台朗读暂停与继续（0.2.569 开发版）

通过 `voice-arbitration-smoke.exe --narration-keys` 验证。独立编辑器持有键盘焦点时，0.2.568 的桌宠收到测试回车后仍显示「正在朗读」。0.2.569 勾选按键拦截后，模拟长按回车只暂停一次，再按遥控器 OK 恢复朗读。主窗口单独朗读时也能在后台切换。编辑器始终保持焦点，收到的回车数没有增加，AIChat 草稿未发送。取消勾选后，编辑器正常收到回车和 OK。

测试使用真实 Windows 键盘钩子、WebView2 和独立编辑器，通过系统注入按键并模拟遥控器原始输入。网页测试程序记录朗读状态和切换次数。

## 2026-12-12 Windows 麦克风授权与桌宠通话（0.2.568 开发版）

在真实 WebView2 中使用隔离配置和虚拟麦克风验证。AIChat 主窗口隐藏时，受信任页面首次请求录音即可取得音轨，窗口保持隐藏，浏览器配置中没有新增永久授权。已保存的拒绝返回 `NotAllowedError`，已保存的允许可取得音轨。同源嵌入页面仍等待浏览器授权。桌宠通过有效录音请求取得音频，主页面收到 PCM，停止后再次发起无对应录音的请求会被拒绝。

复测可运行 `voice-arbitration-smoke.exe`，分别传入 `--microphone-permission`、`--pet-microphone-permission`、`--iframe-microphone-permission`。Edge 的网页通话回归使用模拟 SDK 验证授权等待时挂断、立即重拨，以及旧请求迟到时的清理。以上测试未使用实体遥控器录音。

运行 `voice-arbitration-smoke.exe --pet-keyboard-focus`，分别勾选和取消 Windows 方向键、回车拦截。从独立编辑器轻按语音键，桌宠输入框取得键盘焦点，再次轻按返回编辑器；两种设置都保留草稿，轻按过程没有开始录音。测试通过原生按键处理入口模拟遥控器动作，并读取实际 Windows 和 WebView2 焦点。

## 2026-12-12 Windows Hook 模式与 WPS 放映（0.2.567）

在 WPS 演示 12.1.0.30321 中放映临时七页课件。每次从第 4 页开始，向放映窗口输入一个方向键或 Enter，通过 WPS 的 `SlideShowWindow.View.CurrentShowPosition` 读取实际页码。隔离测试进程使用桌面端的真实 Windows 键盘钩子、按键模式设置和停止方法。

| 输入 | 0.2.566 Hook | 0.2.567 Hook | 切回聚焦模式 | 停止遥控后 |
| --- | --- | --- | --- | --- |
| ↑ 或 ← | 3 | 4 | 3 | 3 |
| ↓、→ 或 Enter | 5 | 4 | 5 | 5 |

测试使用 Windows 软件生成的键盘事件，未手按实体 RC003，未连接机器人。

## 2026-12-04 Windows 中 Bumi 经典蓝牙已连接但 BLE 未发现（0.2.449）

- 回归入口：`node --test tests/bumi-control.test.cjs`（5 项通过）。 Rust 定向测试 `cargo test --manifest-path src-tauri/Cargo.toml --lib --offline --locked app::bumi::bluetooth` 通过 13 项，跳过 2 项实机测试。验证 Windows 用当前连接的 NTX BLE 记录补充扫描，仍在连接时校验控制 GATT 的写入和通知特征。经典蓝牙记录只用于空扫描的诊断。
- Windows 实机的经典蓝牙记录显示 NTX 已连接。BLE 扫描 45 秒未收到该设备的广播，直接查询控制 GATT 服务返回 `Unreachable`。同一隔离 Rust 测试使用修改前的扫描代码得到空设备列表，导致回归失败；使用当前扫描代码约 41 秒后返回区分经典蓝牙和 BLE 的提示。可在上述硬件状态下运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib live_bumi_classic_only_reports_missing_control_link -- --ignored` 复查。BLE 控制和电量回包仍需在机器人恢复 BLE 后实测。
- Windows 对照复查：macOS 文档记录该机的 NTX 广播名称、广播服务 6E400001 及实际控制服务 061E8F00。Windows 正常 BLE 扫描及独立 WinRT 主动扫描都能收到其他设备，现场 `live_bumi_first_connection` 返回 0 台机器人。用 Bumi 在 Windows 记录中的公共地址打开 WinRT 设备，缓存包含相同的 061E8F00 服务，但实时服务查询和保持连接后的特征发现均返回 `Unreachable`。未能订阅通知或查询电量，无法确定是机器人未广播还是 Windows 没有收到其广播。
- Bumi 确认开机并断开 Mac 和手机后，WinRT 收到同一公共地址的可连接广播（6E400001）和扫描响应中的完整 NTX 名称。隔离测试使用产品的 Rust 扫描和 GATT 代码，也发现了该设备（约 -76 dBm），随后连接返回 `Not connected`；独立 WinRT 直连同样无法读取实时 GATT。未写入运动命令，未收到电量回包。
- Windows 事件 BTHUSB 6 报告只能使用一个活动的蓝牙适配器。拔掉 USB 适配器后，Windows 只枚举到内置 Realtek；产品扫描仍发现 Bumi，但 GATT 初始化超时。经授权重启同一蓝牙无线电后结果相同。独立 WinRT 测试能短暂进入活动 GATT 会话，但在发现特征或写入通知配置时会话断开。
- 仅启用 USB 适配器时，Windows 确认内置 Realtek 已禁用、Generic Bluetooth Adapter 已启用。产品扫描发现同一台 Bumi（约 -68 dBm），首次 GATT 初始化返回 `Not connected`。独立 WinRT 实测能重新发现控制服务及两个特征，并成功订阅通知。连续三次查询电量的无响应写入均由 Windows 接受，BLE 会话仍显示已连接，但三个各 8 秒的等待窗口内均未收到电量通知。 再试产品 GATT 路径时连接、订阅和写入均成功，等待电量回包超时。

## 2026-12-03 主窗口与桌宠同时可见时的桌宠听写（0.2.420）

- 修复协商式 `petDictationAudioVersion: 1` 的窗口互斥：可见桌宠和有效主接收文档即可开始、继续采集，主窗口显示、隐藏或再次显示不再拒绝或中断采集，也不会为开始听写主动弹出主窗口。旧网页在主页面的采集及实体遥控器继续保留原有窗口和输入目标规则。
- 保留租约、账号/context/target 和主文档绑定，以及主文档确认后 `activate`、激活前 PCM 丢弃、顺序 ACK、超时、停止、导航和隐藏清理。Windows 焦点交接要求主窗口实际可见，避免隐藏后的过期焦点状态影响后续桌宠交互。
- Windows 真实 WebView2 使用冻结隔离副本、实际构建的 `pet.html` 和真实 `#pet` / `#collapse` / `#dictation` DOM 操作，以 `getUserMedia` / `AudioContext` 模拟设备和合成 PCM 验证，不打开物理麦克风。`--pet-only` 最终退出码 0，覆盖主窗口可见时开始听写、识别结果回填草稿、点击停止、重试、主窗口显示/隐藏切换、隐藏后无 PCM、恢复后草稿保留、临时隐藏/双击 Back、偏好关闭期间 Back 不恢复及最后再次展开；两次采集的媒体轨道均停止、AudioContext 均关闭。生产源与隔离副本一致，副本仅另有临时诊断输出。
- `--pet-visibility-only` 单独通过。测试夹具修正了真实双击前等待旧 Back 配对过期、从稳定的聊天显示状态开始下一组操作，以及每次收起后都允许真实展开点击；未放松生产状态守卫。退出时偶见 WebView2 `Chrome_WidgetWin_0` 注销类错误 1412，进程退出码为 0。
- 组合 Node 回归：164 通过、14 个 macOS-only 跳过、0 失败。AIChat 只读 `desktop_pet_audio.test.mjs` 使用 Edge 11/11 通过，覆盖识别回填、取消、重试、文档隔离和激活前音频丢弃。定向 Rust `negotiated_pet_capture_keeps_a_visible_main_composer_available` 1/1 通过。前端构建、`pnpm typecheck`、夹具语法和 scoped `git diff --check` 通过。
- 更广泛的遥控器完整 smoke 未在本轮完成，不记为通过。工作区存在并行 Bumi 和窗口修改，原生验证采用冻结副本；未覆盖这些并行修改。四个桌面版本文件保留并行同步的 **0.2.420**，未安装、发布或替换现有应用。
- 未验证物理麦克风、Windows 真实系统麦克风权限和真实云端 ASR；合成 PCM 与页面模拟识别只验证宿主采集、IPC、草稿投影和清理链路。

## 2026-12-03 视频语音盒子 PCM 音频与 H.264/MJPEG 视频（0.2.417 起）

- 参考更新后的 bumi GUI demo，对比后仅同步盒子媒体链路。保留 Bumi 窗口、membership、配对码、loopback、权限、UDP/局域网扫描、多设备、Wi-Fi、自动查找和课堂功能；课堂 `openBoxCamera()` 仍使用原 JPEG/MJPEG 命令格式，不携带新媒体选项。
- 音频使用 16 kHz、16-bit、单声道 PCM 双向传输。收音结束后生成 WAV，支持 HTML `<audio>` 电脑试听、受限原生命令保存及盒子回放；实时麦克风通过有界队列发送 PCM。音量仅在收到目标设备的目标值回读后确认。移除 CPAL 本地扬声器链路，没有引入 GTCRN、sherpa-onnx 或 demo 的 Opus smoke 协议。
- 新媒体面板优先 WebCodecs H.264，失败回退 MJPEG 并保留失败原因。原生 H.264 读取处理 TCP 合并、chunk extension、trailers 和正常 EOF。媒体与课堂使用独立 stream owner，音频/视频 generation 隔离迟到结果，断线、重连和卸载清理旧会话。
- 前端定向测试 `node --test tests/bumi-box-media.test.cjs tests/bumi-box-link.test.cjs`：27/27 通过。覆盖 PCM/WAV、试听/保存/回放、实时麦克风、音量回读、H.264/MJPEG、配对/扫描/多设备、课堂兼容、断线与迟到回调。
- Rust 定向测试 `cargo test --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --lib bumi::box_link --offline`：33 通过、0 失败、2 忽略。忽略项为需要真实端口或当前局域网的测试。`pnpm --dir apps/aichat-rust typecheck` 和 `pnpm --dir apps/aichat-rust build` 通过。此前完整 Node 回归有 33 项失败，涉及非本任务的行数限制、Python 2、缺失 `pwsh`、remote/pet 既有断言及 cargo 超时，不能据此宣称全量回归通过。
- 使用隔离浏览器页面加载真实生产 HTML/CSS/TypeScript，以模拟 Tauri 命令和模拟盒子实际输入地址/配对码并点击操作。验证了错误配对码拒绝及改正后连接、H.264 WebCodecs 预览、配置失败后的 MJPEG 回退及原因提示、收音完成、HTML 试听、WAV 保存（模拟原生命令收到 32,046 字节）、盒子 PCM 回放、两秒试音发送 32,000 个样本、停止、断线后关闭预览并移除课堂盒子摄像头、重连后恢复。课堂摄像头实际选择、启停成功，调用日志为 `classroom-legacy`，没有 `streamId` 或媒体 options。H.264 fixture 为 1,885 字节。
- 浏览器环境没有实体盒子，未验证真实硬件的音视频时序、扬声器播放、录音质量及真实网络丢包。实时麦克风的权限和 PCM 发送由自动化测试覆盖；浏览器合成音频路径不等同于真实麦克风验收。本轮没有发布或替换安装版。
- 本任务修改时四个版本文件为 **0.2.417**；验证期间另一个并行任务将它们继续更新为 **0.2.418**，本次保留其后续版本及无关工作区修改。

## 2026-12-03 配对提示不再依赖指示灯（0.2.414）

- 用户反馈：RC003 遥控器没有硬件指示灯，「直到指示灯快闪」这类提示无法执行。生产代码中残留 4 处：失效配对清除后的引导、手工配对超时、`NeedsPairingMode` 状态，以及系统配对失败回退文案。
- 修复：4 处文案统一改为「同时长按遥控器「主页 + 菜单」3～5 秒进入配对模式」；配对流程本身未改，仍由 `ensure_paired` / `UnpairAsync` 自动完成，用户无需观察任何硬件提示。README 的 0.2.406 说明同步。按键图解与设置页正文自始未提指示灯，保持不变。
- 回归：`tests/remote-voice.test.cjs` 新增断言，设置页 HTML 不得出现「指示灯」或「闪」；`ble.rs` 的失效配对测试新增断言，提示文案不含「指示灯」且包含「3～5 秒」。
- 已执行：`node --test tests/remote-voice.test.cjs` 8/8 通过；`remote-voice-selection` / `autostart` / `native-input` 共 34 项、27 通过 7 跳过；`cargo test --lib remote_voice` 166 通过 / 2 忽略；真实浏览器布局用例（`KEEPWORK_CEF_BROWSER_TESTS=1`）2/2 通过。四处桌面版本同步 **0.2.414**。
- 未验证：真实 RC003 的重新配对与就绪过程仍需实机确认；本轮为文案与提示修正，未改动蓝牙传输逻辑。

## 2026-12-02 Windows 遥控器连接速度与稳定性（0.2.406）

- 实机复现（E8:55:40:EE:4D:D9，旧实现）：`KEEPWORK_LIVE_REMOTE=... cargo test -j 2 --lib live_remote_session -- --ignored --nocapture`。会话启动后遥控器在 +3.1 秒唤醒，随后 6 次重连尝试（退避 2/4/8/16/30/30 秒）全部失败，120 秒内未就绪。最后一次尝试的诊断：缓存列出 9 个服务（含 ATVV），但**特征为 0**——btleplug 用 `BluetoothCacheMode::Uncached` 逐服务发现特征，而这只遥控器每次按键后链路只维持不到 1 秒（WinRT 轮询 40 秒：Connected 0.1–2 秒，随后 Disconnected），Uncached 返回 Unreachable 被当作「无特征」，于是无限循环「系统尚未恢复遥控器的语音服务」。同一时刻 WinRT 直接读缓存只需 30 毫秒即可得到 ATVV 的 3 个特征。
- 修复：Windows 改为 WinRT 会话直接按缓存打开 ATVV 通道，休眠状态下也能瞬间完成发现；只有缓存缺少 ATVV 时才做一次 Uncached 刷新（保留原先「删除设备才恢复」的兜底，但不再依赖它）。会话跨越链路断开而保留，系统报告遥控器重新连上时重写描述符后直接恢复，不再重建会话；握手在链路窗口内进行，失败则等下一次按键。重连退避上限 30 秒 → 4 秒，并由系统链路状态变化提前打断；扫描在第一只遥控器出现约 2 秒后结束；Windows 上去掉永远无法命中的键盘服务二次检索。诊断信息末尾追加各阶段耗时。
- 修复后实测：会话打开 131 毫秒、缓存发现 31 毫秒、29 个特征、ATVV 通道完整（+125 毫秒进入握手）。但该遥控器当前每次连接后约 0.1 秒即断开：握手在 40–400 毫秒内被「链路不可达」拒绝（20 余次按键一致），任何 GATT 交换都无法完成——旧实现撞的是同一堵墙。这指向遥控器与电脑的配对信息失效（或电量过低），即用户「删除设备后恢复」的真正原因；应用无法绕过。现已识别此状态：连续 4 次握手在 0.6 秒内被「链路不可达」拒绝后提示将自动清除配对；连续 6 次后通过 WinRT `DeviceInformationPairing.UnpairAsync()` 清除失效配对（每个会话只做一次，避免反复配对/清除），再由既有 `ensure_paired`（`PairAsync(ConfirmOnly)`）在用户长按「主页 + 菜单」进入配对模式后自动重新配对；清除失败则提示手动删除设备。`UnpairAsync` 本身未在实机触发验证。
- 未完成：重新配对后的就绪耗时、休眠→唤醒重连（不删除设备）与强制缓存刷新路径（测试钩子 `SIMULATE_MISSING_ATVV`，第 2 周期）的实机数据尚未采集，待用户自行验证。macOS 路径逻辑未变（仅经 Transport 间接层），未在 macOS 编译验证。新增 Rust 回归：退避上限与扫描提前结束、耗时行格式、Windows 地址映射、失效配对的提示/清除阈值与仅清除一次。四处桌面版本同步为 **0.2.406**。

## 2026-11-17 更换遥控器后的语音服务诊断（0.2.199）

- 用户更换小米蓝牙语音遥控器后，截图显示「设备不提供完整的 ATVV 语音服务」。代码确认该提示发生于 GATT 服务发现后、ATVV 能力协商前：首次连接时，非空特征列表缺少固定 ATVV 服务下的 TX、AUDIO 或 CONTROL 任一通道就永久停止。截图不能证明音频编码变化，也不能排除系统暂未完整发现服务。
- 首次非空但缺通道的发现改为只对同一设备再连接一次；第二次仍缺失则暂停并显示「未发现本客户端支持的完整语音服务」。空服务列表和此前已成功协商设备的恢复规则保持有效，不改连其他设备，不向未知特征试写命令。诊断仅通过既有本地设置快照提供有界字符串，显示客户端版本、系统与架构、设备 ID、服务和特征 UUID、属性及缺失通道，供用户手动复制；不新增网页或 MCP 蓝牙能力，不采集录音或识别文字。
- `pnpm --prefix apps/aichat-rust check` 最终退出码 0：类型检查、前端构建通过，Rust **339 通过 / 3 忽略**，Node **678 通过 / 24 跳过 / 0 失败**。日志：`/private/tmp/keepwork-remote-gatt-final-check.log`。新增回归覆盖完整和缺失 ATVV 通道、错误服务下相同 UUID、诊断限长、同设备一次恢复、重复缺失后暂停，以及停止、取消、切换设备和迟到结果隔离。首次完整检查还发现 HEAD 已有的旧菜单方法名称断言；仅将两条测试断言更新为现有生产代码的带 `vk` 通用调用，未改动按键生产行为。
- Windows companion 的 x64 / ARM64 离线 `cargo check --tests` 均通过，CEF 本地设置以只读多行文本提供同一报告，并转换 Windows 换行；未在 Windows 编译 C++ 宿主或实测界面。四处桌面版本同步 **0.2.199**；`cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，已生成本地开发程序，未启动、替换安装版或发布。
- 本轮只读系统查询未发现当前小米遥控器，未取得新设备的服务或音频通知，未实测新型号 BLE 连接、按住与松开语音键或人声识别。此改动提供恢复尝试和诊断，不宣称新型号已适配；后续协议适配仍需电池仓型号和真实 GATT / 通知证据。

## 2026-11-17 遥控器听写双栈连接（0.2.193）

- 截图中的黑底三点属于松开遥控器语音键后等待 ASR 最终结果的原生提示。本机旧 ASR 路径使用合成音频复测，15 秒后报告连接超时；DNS 返回 IPv6 地址在前。同机 `curl` 的 IPv6 连接在 5 秒期限内未成功，IPv4 约 56 毫秒返回 HTTP 200。这些证据确认本次网络的 IPv6 连接阻塞，HTTP 探测本身不代表语音识别或实体遥控器已通过。
- 修复在固定 Keepwork ASR 地址的音频上传前，对 IPv4 / IPv6 TCP 候选以 250 毫秒间隔错峰连接；仅获胜连接继续 WebSocket / TLS 握手，原始 URL 的 Host、SNI、证书校验及 15 秒连接总期限保持有效。IPv6 未禁用；连接竞速不重放音频，识别中断后仍须重新录制。本轮不修改网页 / MCP 协议或要求同步升级。
- 新增 7 项确定性离线回归全部通过：IPv6 / IPv4 首地址阻塞时 250 毫秒后回退、立即失败、全部失败、地址族交错、空 DNS 结果，以及成功、超时和取消后的连接释放。在临时副本中仅将实际生产连接函数改回逐地址等待，同一组测试有 3 项失败，验证回归能检出原问题；未改动工作区生产代码进行变异。
- `pnpm --prefix apps/aichat-rust check` 退出码 0：类型检查、前端构建通过，Rust **334 通过 / 3 忽略**，Node **674 通过 / 24 跳过 / 0 失败**。完整日志：`/private/tmp/keepwork-asr-connect-check.log`。Windows companion 的 x64 / ARM64 离线 `cargo check` 均通过；这是交叉编译检查，不是 Windows 实机验收。
- 修复后运行 `cargo test --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --features dev-bins live_keepwork_speech_accepts_synthetic_silence_without_credentials -- --ignored --nocapture`，真实 Keepwork 服务 **1/1 通过，耗时 1.11 秒**，覆盖 TLS、`ready`、半秒程序生成的静音上传、`asr_end` 与 `done`。日志：`/private/tmp/keepwork-asr-connect-live.log`。没有读取用户录音或麦克风；实体遥控器人声识别、最终输入框交付以及 Windows 实机网络仍待验证。
- 四处桌面版本同步 **0.2.193**；`cargo build --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，已生成本地 macOS 开发程序。未发布或替换安装版；旧进程需要重启新构建才能使用该修复。

## 2026-11-17 多遥控器选择（0.2.192）

- BLE 发现多只设备时返回真实候选列表并进入等待选择，不再只报手填 ID 错误。Tauri 设置和 Windows CEF 原生设置提供设备选择与刷新；名称相同按真实 ID 区分，未选不连接，明确启动后沿原配置保存目标。macOS 配对记录中的 MAC 和硬件标识不冒充 CoreBluetooth UUID。单只已连接设备的自动连接、休眠遥控器的按键唤醒，以及按键来源有歧义时的限制继续保留。
- 新增 renderer 行为回归 8/8 通过，覆盖未选、同名设备、刷新保留选择、候选消失、旧快照手填、输入授权期间保留目标、自动开启偏好和本地 IPC 权限。Rust 回归覆盖候选去重、明确目标不替换、等待期间不保存默认目标、不创建输入会话、停止与过期发现结果，以及保存设备的重启和唤醒行为。
- `pnpm --prefix apps/aichat-rust check` 退出码 0：类型检查、前端构建通过，Rust 327 通过 / 3 忽略，Node 674 通过 / 24 跳过 / 0 失败。初次受限沙箱不允许隔离 HTTP/WebSocket 测试监听回环端口，允许本机测试能力后完整重跑通过。最终日志：`/private/tmp/keepwork-remote-selection-final-check.log`。
- 隔离 Chrome 使用实际设置 HTML/CSS/TypeScript 和模拟设备快照，验证 521px 浅色与 480px 深色布局、无默认选择、轮询保留选择，以及明确连接提交准确 ID。Windows companion 在 macOS 上的命令解析测试 2/2、CEF 契约测试 3/3 通过；共享语音模块分别通过 x64、ARM64 Windows 目标的离线 `cargo check`。
- 四处桌面版本同步为 **0.2.192**。未发布或安装应用；真实多遥控器 BLE 连接、硬件录音，以及 Windows CEF 原生选择界面仍需实机验证。浏览器使用模拟快照，Windows Rust 交叉检查不代表 Windows C++ 界面已编译或运行。

## 2026-11-17 兼容版文件夹选择回填（0.2.191）

- 隔离 Chrome 复现：原生弹窗等待期间，MCP 连接提示、说明文案或普通样式刷新会令旧适配器把有效选择和原生错误当成过期结果丢弃；验证按钮忙碌时，浏览点击也被静默吞掉。新增回归在原适配器快照上失败。
- 适配器只在面板关闭、目标/路径改变、控件替换或页面离开时拒收旧结果。后台提示刷新不再丢路径；验证忙碌提供可见说明，返回时变忙则保留所选路径供用户稍后验证，不重复提交。仍由网页原有 MCP 验证流程完成工作空间绑定。
- `KEEPWORK_CEF_BROWSER_TESTS=1 node --test apps/aichat-rust/tests/cef-folder-picker.test.cjs`：35 项全部通过、无跳过，覆盖后台刷新、原生错误、忙碌重试、中文路径，以及关闭重开、目标往返、隐藏面板和控件替换后的迟到结果。
- `pnpm --prefix apps/aichat-rust check` 通过：类型检查、前端构建、Rust 主测试集 322 通过 / 3 忽略，Node 666 通过 / 24 跳过 / 0 失败。首次受限沙盒无法监听回环端口，允许本机测试能力后重跑通过。`npm run check:shared`、`npm run compile:only --prefix apps/vscode-extension` 通过。
- 浏览器测试使用真实点击和 DOM、模拟原生选择结果及 MCP 验证处理器；不代表 Windows 7 / 8 / 8.1 原生系统弹窗已经实测。本轮未生成或发布 Windows 安装包。

## 2026-11-16 多只已配对遥控器时的启动自动连接（0.2.183）

- 实机复现：系统同时配对两只「小米蓝牙语音遥控器」（E8:55:40:EE:4D:D9 已连接，E8:55:40:E1:39:03 未连接）。在 VS Code 启动的 `tauri dev` 开发版中加临时诊断日志，旧实现启动后自动检测返回「发现多只已配对遥控器…」并暂停本进程自动连接，只能手动启动（手动启动只取已连接外设，因此能成功）。
- 修复：未指定设备 ID 且有多只候选时，只有一只已连接即选中它；全部未连接时返回可重试的等待提示并继续轮询，不再暂停自动连接；多只同时已连接仍要求指定设备 ID。指定设备 ID 的行为不变。
- 同一实机修复后冷启动：自动检测 `Available` → `scanning` → `connecting` → `ready` 约 0.4 秒，未点击启动。临时诊断代码已移除。
- 新增 Rust 回归：已连接优先、多只已连接仍报错、全部休眠为可重试等待、macOS 准入选中唯一已连接遥控器。
- 四处桌面版本同步为 **0.2.183**。未发布安装包；已签名 Keepwork.app 与 Windows 实机待验证。

## 2026-11-16 遥控器启动连接与首次蓝牙授权（0.2.182）

- 确认并修复三条启动阻断路径：首次蓝牙授权未决定时只等待手工启动，无法进入系统授权；保存的 CoreBluetooth UUID 无法通过只含 MAC 的配对记录验证，进而永久暂停本进程的自动连接；经典蓝牙控制器关闭或不存在时提前返回，漏掉独立的已连接 BLE HID 遥控器。首次蓝牙授权改为自动开启、唯一受支持候选且主窗口在前台时，每进程请求一次系统授权；允许后继续自动检测，拒绝或受限时不重弹。辅助功能与输入监控仍通过设置中的手工启动申请。
- 指定 UUID 在已授权后只读找回完全相同、名称或 ATVV 服务受支持的系统已知遥控器，允许对暂未连接的目标定向重试，不从 MAC 猜测 UUID，也不改连其他设备。该找回结果不宣称证明设备当前仍已配对。空设备 ID 保留唯一配对/连接证据门槛。Stop、关闭偏好、休眠及退出继续撤销过期结果；关闭偏好跨重启保留。
- 本机两个既有 profile 的 `autoStart` 为 true、设备 ID 为空。只读系统 HID 查询发现一只受支持的小米遥控器；隔离工具调用生产配对查询时能发现该已连接候选，但蓝牙授权尚未允许。此授权结果只属于工具的启动上下文，不能据此推断已签名 Keepwork.app 的授权状态或认定用户实机故障已完整复现。
- 新增原生隔离库存夹具，覆盖首次、拒绝、受限、允许四种授权状态、未授权时不读取蓝牙配对库、经典控制器关闭/缺失仍保留 BLE HID、重复来源、非目标 HID 及临时/永久错误。对旧实现运行同夹具，首次授权字段与控制器关闭场景均失败。Rust 回归另覆盖一次前台授权、过期意图、授权后继续准入，以及指定 UUID 的授权门槛、目标证据与无替代设备行为；测试没有触发真实蓝牙授权、连接或输入监听。
- `PYTHON=/opt/homebrew/bin/python3.12 CARGO_NET_OFFLINE=true pnpm --prefix apps/aichat-rust check` 退出码 0：类型检查与前端构建通过，Rust **320 通过 / 3 忽略**，Node **654 通过 / 22 跳过 / 0 失败**。首轮受沙箱禁止回环监听影响，允许隔离本机 HTTP/WebSocket 测试服务后完整重跑通过。日志：`/private/tmp/keepwork-remote-startup-check.log`。独立自动启动 Node **7/7**、CEF 语音组件契约 **3/3** 通过；Windows helper 的真实共享模块分别通过 x64、ARM64 离线 `cargo check`。
- 四处桌面版本同步为 **0.2.182**。未发布安装包；已签名 macOS 应用与实体遥控器的冷启动、系统允许/拒绝窗口、真实听写，以及 Windows 实机 BLE 连接仍待验证。此功能在原生客户端内部，不修改网页/MCP 协议或要求其更新。以上首次蓝牙授权约定替代历史条目中的仅手工触发蓝牙授权约定。

## 2026-11-16 主聊天听写直接编辑与交付确认（0.2.181，本地测试）

- 用户明确目标为 Keepwork 第二大脑主聊天框，反馈前几轮本地测试仍没有文字。真实设置状态曾报告「文字已输入 · 可按 OK 发送」，而页面未见文字；已有 native 路径在系统按键投递成功后即报告 `Pasted`，无法确认目标页面实际收到了文字。本轮确认的是交付确认缺口，尚未完整复现或定位用户实际硬件链路中丢失文字的原因，不把前轮事件路由猜测视为已确认根因。
- 本轮基于 `68d44ad` / 0.2.180，在 `/private/tmp/keepwork-voice-main-investigation` 隔离 worktree 中修改并准备 0.2.181 本地应用，开发期间避免反复触发原开发进程热重启；验证通过后一次性同步回原工作区。当前只修 macOS 主聊天普通文字交付；其他系统保留 native 输入路径，不引入网页或 MCP 版本依赖。
- 识别结果最终交付时，先验证会话有效、真实修饰键已松开、前台主窗口与原生文档归属、实际已加载的顶层可信页面、当前可见且可编辑的已知消息输入框。其他明确输入框、iframe、原生控件和外部应用只有在主聊天路径尚未修改任何目标且明确不适用时才能继续 native 输入。阻断、回调丢失、超时或结果未知均不得重新投递粘贴或改写另一个目标。
- 普通文字通过 JSON 作为字面内容传给编辑命令。富文本与 textarea 均先转义全部 HTML 元字符，保留规范化后的原始 LF 换行，再执行 `insertHTML`；真实 AIChat 的多行纯文本粘贴同样采用 `insertHTML(escapeHtml(text))`，并不将换行替换为 `<br>`。不接受外部 HTML，该方式也避免 WebKit 的 `insertText` 智能引号改变原文。仅已知 `_fileMentionAdapter` 的语义空单个 BR 使用原生、纳入 Undo 历史的 ZWSP 编辑，确认仍仅为本次临时标记后选中并用已转义正文替换。成功后无临时标记、无 DIV 包装，后来添加的附件仍位于编辑器顶层；未知 adapter 保持原状。只读、失焦、目标替换或内容改变时不碰新目标；恢复后的已知唯一空光标标记可由后续原生编辑替换，不把未知状态当作可重放。
- 首次编辑必须观察至少一个本次可信 input，且所有观察到的事件均属于普通插入白名单；一次编辑命令在 textarea 中可能产生多个可信 `insertText` / `insertParagraph` 等事件，不以事件数恰好为一作为验收要求。精确验证正文、引号、空格、换行、选区替换、已有附件引用，以及听写后再添加附件时的 `.value` / `[#ref]` 发送序列化。独立单次插入和独立单次清空均验证 Undo；连续操作允许 WebKit 原生历史合组，多步 Undo / Redo 须保持占位、正文与附件语义，不强制每次操作对应固定的历史步数。16 毫秒后仅做只读复核，要求仍为同一请求、页面、输入框、焦点及预期 DOM / 草稿读回，才报告 `Pasted`。完整识别结果中的精确清除与发送口令继续走既有 native 确认和安全保护，不把部分识别或普通文句误当作命令。
- QA 的真实 WKWebView 交付与分阶段历史回归 2/2 稳定通过，覆盖空框、多行字面内容、后续附件序列化及中断保护。隐藏 WebKit 的 JavaScript 定时器曾把 18 毫秒复核拖延至约 983 毫秒，导致夹具请求过期；夹具改用原生 18 毫秒调度桥，生产的一秒请求期限不变。独立真实 Tauri 主窗口对 rich composer 与 textarea 各执行三轮交付回归，全部通过；核对确认 smoke 源码与执行二进制一致。这些检查未使用实体遥控器，不替代用户当前会话的完整录音与输入验收。
- RemoteVoice 定向 Rust 单元测试 17 项通过。首次完整检查因隔离环境缺少 mcp-runtime、node_modules 与 extract-zip 资源受阻，补齐所需链接后继续；首次完整 Node 结果为 652 通过 / 1 失败 / 22 跳过，失败来自系统 Python 3.9。补齐隔离依赖并选择现有 Python 3.12 后，`PYTHON=/opt/homebrew/bin/python3.12 CARGO_NET_OFFLINE=true pnpm --prefix apps/aichat-rust check` 最终退出码 0：类型检查及前端构建通过，Rust 315 通过 / 3 忽略，Node 653 通过 / 0 失败 / 22 跳过。日志 `/private/tmp/keepwork-main-composer-final-check.log`。
- 已完成 0.2.181 本地 debug 应用打包与签名验证：`/private/tmp/keepwork-main-input-0.2.181.wOc0UO/Keepwork.app`，可执行文件 SHA-256 为 `cdd32e3c884c874918efc406dc203ad2de5d67ba6b17de5a736a17423a6043f4`。本轮只交付本地测试应用，未发布；实体蓝牙遥控器在用户当前会话中的录音、识别、文字交付与实体返回键清空仍待用户验证。

## 2026-11-16 遥控器暂停讲解与免提通话字幕（0.2.175）

- macOS 独立 WKWebView 用模拟麦克风验证桌宠隐藏主窗口时仍能采到非零的 16 kHz 音频。通过应用锁定版本的 KeepworkSDK、合成输入和模拟语音网关验证了 PCM 上行、双方字幕，以及返回的 Opus 音频在 WebKit 播放器中走到结尾。
- 隔离的 Tauri 原生窗口验证通话进入聆听后仍由可见桌宠承载同一通话页面，挂断即归还。Chrome 验证两方字幕、主聊天记录、通话归属及旧桌面只接收状态。
- 播放器、遥控输入路由与课堂续讲回归覆盖朗读期间按确定键后暂停、保留通话及阻止迟到完成信号自动翻页。未使用用户的麦克风、实体遥控器或线上语音账户。

## 2026-11-16 主聊天与独立桌宠互斥（0.2.174）

- macOS 0.2.173 可在最大化聊天中按 Home 复现两个窗口同时可见。新版原生窗口回归检查普通、最大化及全屏聊天、快速连按 Home、程序坞恢复和延迟到达的桌宠显示请求，并核对恢复时仍是同一个聊天文档。
- 两个独立 AppKit 进程验证外部应用最大化和原生全屏时，桌宠仍可显示和收起，外部应用保持前台。测试通过生产 Home 处理函数触发，未使用实体遥控器。
- Windows CEF 的原生显示和恢复路径增加 HWND 用例，覆盖已展开的桌宠面板。x64 交叉编译通过，Windows 图形环境待实测。

## 2026-11-16 原生主屏截图（0.2.173）

- `cargo test --offline --manifest-path src-tauri/Cargo.toml --features dev-bins --lib app::screenshot` 通过。自建 32×24 像素 CGImage 经生产图像处理路径缩放、JPEG 编码并组装为 MCP 响应，解码后校验 16×12 尺寸及中心像素。授权测试覆盖按来源记忆、撤销和拒收迟到结果。
- 独立 macOS WKWebView 验证受信任页面调用截图设置、主窗隐藏时点击独立 NSAlert 的“取消”、授权仍关闭，以及非授权文档凭据遭拒绝。测试未授权系统屏幕录制或捕获用户屏幕。
- `tests/launch-intents.test.cjs` 和 `tests/native-clipboard-acl.test.cjs` 验证注入与 TypeScript 桥接、页面离开后拒收截图和 IPC 白名单。Windows GDI 截图模块分别以 x86_64-pc-windows-msvc、aarch64-pc-windows-msvc 目标交叉类型检查；Windows 系统授权窗口和显示器仍待实机验证。
## 2026-11-15 兼容版桌宠外观（0.2.165）

- 外观、聊天与语音针对性测试：指定本地独立网页的 `desktop_pet_controller.js`、`desktop_pet_audio.js` 后，`cef-pet-art.test.cjs`、`cef-pet-chat.test.cjs`、`cef-pet-audio.test.cjs` 共 34 项通过，无跳过。覆盖图集裁切、旧网页无素材、坏图与超限回退、文档 / 会话切换、迟到结果、超时取消，以及素材与普通状态分开传输。
- `cef-menu.test.cjs` 构建并运行真实可移植 C++，包括外观值和 PNG 签名、头部、尺寸、字节上限检查。实际 `main.cpp` 连同生成脚本通过 CEF109 与现代 CEF 的 Windows x64 `clang-cl /Zs` 语法和类型检查。
- 隔离无头 Chrome 使用真实 WebP 解码、Canvas 裁切与 PNG 编码：4×4 图集的右下绿色单元格输出为 256×256 PNG，中心像素 `[0,255,1,255]`，数据 URL 长度 5194，小于传输上限。浏览器和原生检查均未使用真实账号或云端会话。
- `pnpm --prefix apps/aichat-rust check` 完整通过：类型检查、前端构建、Rust 主测试集 297 通过 / 3 忽略，Node 623 通过 / 18 跳过 / 0 失败。首轮受沙盒回环端口限制，允许本机监听后重跑通过。
- `npm run check:shared`、`npm run compile:only --prefix apps/vscode-extension` 通过。Windows 原生外观菜单点击、GDI+ 显示和重启持久化仍待实机验证；本轮未生成或发布安装包。

## 2026-11-15 兼容版系统文件夹选择器（0.2.164）

- `KEEPWORK_CEF_BROWSER_TESTS=1 node --test apps/aichat-rust/tests/cef-folder-picker.test.cjs apps/aichat-rust/tests/cef-pet-chat.test.cjs apps/aichat-rust/tests/cef-pet-audio.test.cjs`：36 项中 34 通过、2 跳过、0 失败。Chrome 的 11 个 DOM 子用例全部通过，覆盖真实用户点击、确认、取消、失败重试、模拟 MCP 验证失败、面板关闭重开、编辑目标改变、输入变化、控件替换、文档离开及未知布局回退；未声明完整 `files` 能力。两个跳过项为需另行指定网页源码的宠物协议夹具。
- 浏览器夹具使用与现有网页相同的控件结构和模拟路径验证处理器，验证成功后才修改工作空间，失败提示保持可见；不代表真实 MCP 服务或 Windows 系统对话框实测。
- `pnpm --prefix apps/aichat-rust check`：类型检查、前端构建、Rust 测试（297 通过、3 忽略）及 Node 测试（623 通过、18 跳过、0 失败）通过。当前工作区四个应用版本文件均为 `0.2.165`。
- 使用 Windows SDK 和 CEF109 SDK / 现代 CEF 头文件，对实际 `main.cpp` 及生成的嵌入脚本执行 Windows x64 `clang-cl /Zs` 语法与类型检查，均通过。未生成或发布本轮安装包；Windows 7 / 8 / 8.1 及现代 Windows 的真实系统文件夹选择器显示、父窗口归属和选择交互仍待实机验证。

## 2026-11-15 macOS 听写后直接按返回键（0.2.166）

- 0.2.165 的旧测试先点选输入框，再对预置草稿按返回。新增用例先以键盘或程序聚焦编辑器，投递原生粘贴事件，接着触发返回，全程不点击输入框。
- 在独立 WKWebView 中验证 AIChat 聊天输入框的清除、input 事件和撤销。测试使用临时窗口和固定的听写文字。独立 Rust/Tauri 进程另行通过了 `startup-smoke --home-overlay` 的主窗口输入框路由检查。
- Electron 富文本草稿覆盖正常键盘焦点、应用辅助功能仍返回窗口容器，以及投递粘贴后立即按返回三种情况。

## 2026-11-15 macOS 桌宠优先与外部编辑框清除（0.2.165）

- 在独立 Chrome 进程中复现 0.2.164 的问题：返回键报告成功，可编辑区域的文字消失，但应用准备发送的草稿仍保留原文。
- 运行 `AICHAT_TEST_MACOS_REMOTE_BACK=1 node --test tests/remote-voice-native-input.test.cjs`。独立的 Chrome 和 Electron 窗口从两段文字中的部分选区开始，清除操作同步更新了可编辑区域和应用草稿，一次撤销可恢复原文。同组测试也覆盖原生 NSTextField、WKWebView textarea，以及首次启用辅助功能的 Electron 进程。在空编辑框中再次按返回不会产生编辑事件。
- 桌宠渲染器测试覆盖替换选中文字、清除、发送，以及隐藏桌宠或切换会话后的迟到识别。原生 `startup-native-smoke.cjs` 验证可见桌宠接收返回键，临时隐藏后下一次返回键交给前台应用。独立窗口测试在最大化和原生全屏时验证了可见桌宠接收定向 OK 事件并保留原应用的前台焦点。
- 实体 RC003 已枚举到对应的返回键 HID 描述符。上述测试通过程序触发，使用独立编辑框，未在用户正在使用的 Codex 对话中清除文字。

## 2026-11-15 macOS 遥控器返回键清空外部输入框（0.2.164）

- 运行 `AICHAT_TEST_MACOS_REMOTE_BACK=1 node --test tests/remote-voice-native-input.test.cjs`。独立进程分别聚焦真实 NSTextField 和 WKWebView 的 textarea，首次调用原生返回键处理即清空整个字段；网页收到 input 事件，原应用保留焦点，可见桌宠保留草稿。
- 隔离测试覆盖密码框、只读控件、失去焦点、修饰键、辅助功能权限、辅助功能树加载期间切换窗口和用户按键，以及一次写入失败后不重试。测试调用生产代码，未使用实体小米遥控器。

## 2026-11-15 macOS 全屏窗口上的桌宠（0.2.163）

- 在 macOS 26.6.2 上运行 `AICHAT_TEST_MACOS_HOME_OVERLAY=1 node --test tests/pet-home-overlay-macos.test.cjs`。独立编辑器进程分别执行 Zoom 和原生全屏，WindowServer 确认同一个宠物窗口排在编辑器上方，编辑器保留前台，聊天窗口保持隐藏。每种模式均验证两次显示和收起。
- 使用隔离的 `startup-smoke --home-overlay` 检查 Rust 主页键回调。桌宠设置依次关闭、打开、关闭，每种状态按两次。在最大化的主窗口中，启用时第一次仅显示桌宠，第二次仅收起桌宠，主窗口大小、网页实例和会话保持不变。本轮通过程序调用主页键回调，未使用实体遥控器。

## 2026-11-15 桌宠草稿与历史回复（0.2.162）

- 在修改前复现了打开输入框、键盘输入、遥控器听写时弹出历史回答。回归覆盖恢复历史、带请求 ID 的回答重新以历史消息出现、未发送草稿及发送后显示对应回答。
- 在浏览器中用模拟桌宠状态和遥控器事件验证：历史回答在转写、落入草稿和同步期间保持隐藏，点击发送前发送次数为零，点击后显示本轮回答。

## 2026-11-15 遥控器听写状态图标（0.2.161）

- 桌宠使用模拟按键检查连接、就绪、准备、录音、识别、重试以及状态恢复。浏览器检查覆盖普通动画、减少动态效果和实时转写文本。
- macOS AppKit 浮层使用隔离的输入框元数据检查图标、实时字幕、过期回调、非激活窗口与收尾清理。Windows x64、ARM64 检查浮层模块和测试的交叉编译。Windows 图形显示与实体遥控器仍需实机验证。

## 2026-11-15 遥控器首次按住语音键（0.2.160）

- 蓝牙回归使用模拟的 RC001 / RC003 协议数据，覆盖按键、音频、松手早于能力响应，以及 GATT 写确认早于或晚于能力响应。检查解码后样本的顺序、单次结束、原始按键时间、缓存上限、清除和重连隔离。
- 桌宠页面使用模拟事件检查连接、就绪、准备麦克风、开始录音及松手后重试提示，并确认草稿保持完整。真实遥控器从休眠唤醒、第一次长按到实际文字输入仍需 macOS / Windows 实机验收。

## 2026-11-15 桌宠复用主窗口电话（0.2.141）

- 独立 AppKit/Tauri 冒烟从桌宠模式模拟双击语音键。通过真实主页面 IPC 切换同一个 WKWebView 的显示位置，主窗口保持隐藏。结束后原页面回到原窗口，Dock 与 Home 仍可正常切换。
- 原生 WebKit 夹具覆盖允许和拒绝麦克风权限，使用 WebKit 的模拟音频设备。桌宠仍可点击，主窗口维持原始页面、会话和视口。授权后，即使页面已回到隐藏的主窗口，MediaRecorder 仍能录到音频。锁屏时夹具模拟桌宠窗口未被遮挡。
- Chrome 夹具覆盖主聊天和桌宠双击、打断、挂断、拒绝权限后重试、通话中的窗口切换。使用原版 KeepworkSDK 和模拟网关验证 Pro 预设发出模型标识 `1.2.6.1`。本轮使用模拟按键和音频。

## 2026-11-15 双击进入豆包实时通话（0.2.140）

- 在 Chrome 中使用真实 SDK 会话和模拟语音网关，检查双击选择的预设、发出的模型标识和主窗口的电话状态。普通对话保留原有模型选择。
- 加载已打包的桌宠 HTML，在收起输入框的状态下依次投递连接、聆听、思考、说话和暂停状态。五个阶段的 ☎ 均在宠物按钮的可见范围内，结束后图标消失。

## 2026-11-15 小米遥控器连续对话（0.2.139）

- ATVV 包夹具验证了双击、长按听写和朗读中按下语音键。双击会丢弃两次短按的识别结果。macOS 按键夹具覆盖已识别遥控器的 OK、返回以及普通键盘回车。
- Chrome 中的主聊天与桌宠分身分别完成两轮自动发送和朗读打断。桌宠复用同一次麦克风授权；退出后采集停止，两种界面的原草稿均保留。测试使用模拟音频和模型服务。
- Mac 已识别固件 2671 的小米遥控器。实体按键和真实云端对话仍待实测；Windows 的退出操作使用语音键。

## 2026-11-15 电脑睡眠后恢复遥控器连接（0.2.136）

- 在独立 AppKit 进程内，向 `NSWorkspace` 的通知中心模拟两轮系统睡眠和唤醒。原生监听器重复注册后仍只收到四次回调，顺序正确。仅关闭或唤醒显示器时未触发重连。测试输出不包含蓝牙设备标识。
- Rust 遥控器测试共 82 项通过，1 项实连测试默认忽略。覆盖唤醒先于或晚于旧连接清理、只恢复原有遥控器、丢弃旧配对检查结果，以及停止、关闭自动开启、权限阻止和退出。19 项遥控器相关 Node 用例通过，包含 macOS 原生通知和重复唤醒的 Rust 策略测试。
- Windows 电源通知模块在 x64 和 ARM64 目标上通过独立编译检查。本轮未让电脑实际睡眠，也未验证合盖后通过实体遥控器录音。

## 2026-11-14 同一连接连续两次实时听写（0.2.132）

- 隔离测试将系统合成的中文语音编码成 ATVV 帧，以 15 毫秒间隔输入生产解码器。同一 `SpeechConnection` 连续处理 30 秒和 60 秒两次按键，每次向真实 Keepwork 服务发送一个识别请求。跨越两次按键的 41 次系统 TCP 观测均显示同一条连接；另一次直接协议测试也在一次 WebSocket 握手后，观察到两次各自独立的开始和结束。
- 30 秒样本含 6 句、480,000 个采样。按下后 0.76 秒出现首个文字预览，本次共收到 40 次非空文字更新，松手后约 0.14 秒收到完整结果。60 秒样本含 12 句、960,000 个采样，首个预览耗时 0.77 秒，共收到 85 次非空文字更新，松手后约 0.15 秒得到完整结果。两次结果的句子顺序与末句正确，第二次没有混入第一次的末句。时间仅代表本次网络环境。
- 17 项遥控器相关 Node 用例通过。此次实连验证使用合成按键和合成语音；未使用真人录音、系统剪贴板或真实应用输入框。

## 2026-11-14 小米遥控器多句听写与录音中预览（0.2.131）

- 用 macOS 系统音色合成两段中文，分别包含 6 句（30 秒）和 12 句（60 秒），并以每 15 毫秒一帧的速度输入 120 字节 ATVV 音频。隔离夹具使用生产解码器、分段识别任务与真实 Keepwork ASR。旧版需要松手后才开始识别，本次旧版 60 秒样本收到云端错误。
- 修复后两次测试分别在按下后 5.60 秒和 5.66 秒出现首个预览，在松手后 1.56 秒和 1.73 秒得到一次完整结果。解码出的 480,000 和 960,000 个采样均有去向，两次末尾的“晚风吹过蓝色的大海”均保留，未发现整句重复或遗漏。识别仍有同音字误差，例如“图书馆里”被写作“图书管理”。这些时间为本次网络环境下的实测值。
- 桌宠渲染和 AppKit 浮层回归覆盖中文预览更新、现有草稿及选区保留、取消后的迟到结果与快速重按。AppKit 浮层未取得键盘焦点，并允许鼠标穿透。Windows 浮层与测试已通过 x64 和 ARM64 编译检查。实体遥控器长按口述和 Windows 桌面显示仍待实测。

## 2026-11-14 主窗口语音输入时聚焦消息输入框（0.2.130）

- 在真实 AIChat 页面中分别点工具栏和聊天历史，再模拟转写文字粘贴。macOS WKWebView 和 Chromium 中的富文本消息框均保留已有草稿并接收了新增文字。测试使用隔离的 SDK 和模拟文本，未发送消息。
- WKWebView 回归覆盖富文本引用和选区、旧版 textarea、可见的分身和多媒体输入框、弹窗、工具 iframe 和后台文档。Rust 回归覆盖前台目标确认、失焦、超时以及外部应用的普通系统粘贴路径。实体遥控器端到端口述仍待实测。

## 2026-11-14 外部 Codex 消息输入框的识别提示（0.2.129）

- 在前台 Codex 桌面客户端（`com.openai.codex`）的真实消息输入框上模拟松键进入识别。该输入框为 712 × 40 点；WindowServer 连续四帧报告 44 × 22 点的三点提示位于输入框左上方，提示窗口没有键盘焦点。测试只捕获提示窗口，未向会话输入或发送文字。
- 即使外部编辑器没有提供输入框位置，识别阶段也能先在鼠标旁显示提示。macOS 回归覆盖定位查询延迟、大编辑区、活动屏幕的工作区边缘，以及松手后动画与辅助功能查询独立运行。
- 桌面完整检查通过（Rust 主测试集 275 通过、3 忽略；Node 491 通过、8 跳过）。调整 Codex 位置后又运行了 3 项 macOS 原生输入回归，全部通过。Windows x64、ARM64 已进行独立编译检查；本轮未使用实体遥控器完成口述，也未在 Windows 桌面上检查渲染。

## 2026-11-14 松手后的识别提示（0.2.128）

- 录音红框已调为约半透明的细线。确认有音频可识别后，普通输入框和桌宠会显示三个点，直到粘贴操作完成或本次识别终止。启用减少动画时，保留静态三点。
- 使用模拟遥控器事件在 macOS 的原生输入框和 WKWebView 验证淡红框、三个点、焦点保留及结束清理。AppKit 像素测试检查了边框透明度和三点绘制。Rust 回归验证等待期间取消会清除提示并丢弃迟到结果。
- Windows 版通过 x64 和 ARM64 交叉编译检查；Windows 实机显示和本轮遥控器实体按键全流程仍待实测。

## 2026-11-14 普通听写高亮当前输入框（0.2.127）

- macOS 跨进程测试使用一个临时前台应用。按下事件触发后，红框覆盖原生 NSTextField，切换到 NSSecureTextField 后隐藏，再切换到 WKWebView 的网页输入框时跟随新位置。红框窗口没有取得键盘焦点。此项测试使用合成按键事件。
- 独立测试配置下，默认启动的 Chrome 网页文本框和 VS Code 的查找输入框均显示了对应位置的红框。测试通过运行中应用的辅助功能接口获取位置。
- AppKit 回归测试覆盖点击穿透、多屏坐标、不可编辑控件和旧按键的延迟释放。Rust 回归验证松手时清除普通高亮，随后识别继续使用原有的当前焦点粘贴流程。桌面完整检查通过，Rust 主测试集 275 项通过、3 项忽略，Node 490 项通过、8 项跳过。
- Windows 实现和相关测试在隔离工程通过 x64、ARM64 编译检查，坐标裁剪和快速连续按键的回归测试在本机通过。Windows 实机显示效果仍待验证。

## 2026-11-14 桌宠语音按键反馈（macOS，0.2.126）

- 在隔离的 macOS WKWebView 中触发按键事件后，同一轮 JavaScript 执行内即可读到红色输入框边框、“语音键已按下”和已展开的面板。模拟采音开始后显示“录音中”，释放后恢复原有边框，保留中文草稿、光标选区和焦点。
- 桌宠渲染测试 48 项通过。原生语音测试覆盖按键先于音频流、直接开始传输、重复开始、超时和结束清理。物理按键到屏幕首次显示红框的耗时仍待实机测量。

## 2026-11-14 桌宠模式下按小米遥控器语音键（macOS，0.2.125）

- 新增桌宠渲染回归。旧实现未能在录音开始时展开并聚焦输入框，修复后 46 项桌宠渲染测试通过。在 macOS WKWebView 中模拟录音开始事件，确认头顶输入框展开并保留中文草稿和光标选区。
- 完整桌面检查通过。Rust 主测试集 272 项通过、3 项忽略，Node 487 项通过、8 项跳过。
- 真机验收时，先进入桌宠模式，再点另一个应用。按住实体语音键时应看到宠物头顶输入框展开并获得焦点，松开后应在框内看到识别文字。跨应用切换焦点并写入真实遥控器语音的完整操作仍待实测。

## 2026-11-14 小米遥控器实体语音键（macOS，0.2.124）

本机系统列出了已连接的小米蓝牙语音遥控器。旧开发版通过 Cursor 启动，系统日志显示蓝牙及输入监控授权未决定，客户端启动时仅查询了权限。IORegistry 中该设备的传输名称为 `Bluetooth Low Energy`。修复后，配对检测能识别这条 HID 记录，并与同地址的已配对记录合并。缺少权限时，唯一设备可触发设置提示，用户点击启动后进入系统授权流程。

- 实机通过 btleplug 订阅两个 ATVV 特征，获得 v1.0、16 kHz、120 字节的能力响应。独立的 Rust ASR 请求使用合成中文语音，真实服务返回对应文字。
- macOS 设置窗渲染和状态机覆盖了无音频、录音过短和低音量。实机监听窗口内没有收到物理按键事件；真人按住说话、松手、文字出现在光标处的完整流程仍待验证。
- 在仓库根目录用 Python 3.12 运行 `npm --prefix apps/aichat-rust run check`。Rust 主测试集 269 项通过、3 项忽略；Node 484 项通过、8 项跳过。macOS 开发可执行程序构建通过。

## 2026-11-15：兼容版本地完整测试包（0.2.154）

本地实际打包发现 `remote_voice_controller.h` 的 `RtlGetVersion` 函数指针转换在 CEF 默认 `/W4 /WX` 构建中触发错误；改用仓库既有的地址尺寸断言与 `memcpy` 动态装载方式，保留版本查询失败禁用、Win10 1703（15063）门槛及旧系统不导入现代 BLE API 的边界。四处桌面版本同步为 **0.2.154**，未抑制该警告的完整 CEF / 遥控器组件及原生 Launcher 构建通过。

完整本地预览安装包位于 `.tmp/win7-win8-0.2.154/Keepwork_Win7_Win8_0.2.154_x64-setup.exe`，大小 **123,457,863 字节**，SHA-256 为 `c632dc315552be7a309dadc85cc81d283a421d9cd7ee0e8b9244a36c699a08f0`。包内置 CEF109 与源码指纹、提交均匹配当前树的 Win7/Win8 Rust MCP **0.2.69**（含固定 WinPTY）；使用隔离预览 RSA 清单签名，没有 Authenticode 代码签名，未上传或发布。

独立验证恢复全部 **14 个 NSIS 安装载荷文件**，CRC 及原样字节通过；内置 **76 个 CEF 成员**逐项匹配签名清单，当前语音 Bridge 和按钮文案确实进入新宿主。CEF 必需 **8 个 PE**、Launcher/MCP/WinPTY **4 个 PE**通过 Win7 导入检查，遥控器单独记录为 Win10 可选组件；**123 项源码指纹**匹配。语音及打包定向测试 **57 通过 / 1 Windows 平台跳过 / 0 失败**，TypeScript 与可移植原生菜单 / 权限 / 输入策略测试通过；Windows HWND 面板和窗口夹具完成实际 CMake 交叉编译与链接，尚未运行。完整记录在产物 `build-scope.json` 与 `verification/qa-independent-package.json`。

构建机为 macOS，未执行 Windows 安装器、麦克风、通话、蓝牙或旧系统 UI 实测；报告保留 `installerExecuted: false`、`nativeLegacyVerified: false` 和 `cefUiVerified: false`，编译及验包通过不代表真机功能已验收。

## 2026-11-15：CEF 宠物语音与回车发送（0.2.153）

兼容宿主补齐语音输入、通话 / 结束通话、静音与状态投影；沿用主网页账号、草稿、ASR 与通话服务。新版页面通过当前文档 / 会话绑定的 `petAudio` 采集意图使用主页麦克风；旧页面保留主窗口语音路径。未同步草稿先确认输入，切换上下文或收起宠物后停止本次采集，迟到结果不进入新会话。仅可信主 `/chat` Frame 的单独麦克风请求可经原生显式同意，摄像头、屏幕、子 Frame 和弹窗继续拒绝。Enter 发送一次，生成中 Enter 停止，Shift+Enter 换行；IME 确认和重复键不额外发送。

CEF 的遥控器组件直接复用原版 ATVV、云端 ASR、配对、自动开启、当前焦点输入及发送 / 清除口令模块，独立于网页和 MCP。原生设置仅通过父进程继承管道通信。该 BLE 实现只在 Windows 10 1703（15063）及以上 / Windows 11 启动，Windows 7/8/8.1 明确显示不支持，不将普通麦克风输入等同于遥控器能力。

实际验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript 与前端构建通过；Rust **268 通过 / 3 忽略 / 0 失败**，Node **556 通过 / 17 环境跳过 / 0 失败**。日志 `/private/tmp/keepwork-153-final-check-verified.log`。首次沙箱内执行受 loopback `EPERM` 等环境限制，解除测试所需限制后重跑通过。
- 设置 `AICHAT_WEB_PET_CONTROLLER`、`AICHAT_WEB_PET_AUDIO` 指向本地独立 AIChat 生产模块后运行 `cef-pet-chat.test.cjs`、`cef-pet-audio.test.cjs`、`cef-menu.test.cjs`：**20/20 通过**。覆盖旧字段缺失、当前控制器与真实音频协议、草稿屏障、权限、PCM 重采样 / 序号 / 背压、音频暂停、取消 / 迟到回调、导航与 Enter 策略；麦克风与云服务为隔离夹具。
- Windows x64 CEF109 的生产 `main.cpp` 与真实 HWND `pet_chat_panel_test.cpp` 使用 Windows SDK 交叉编译通过；遥控器 companion 完成 Windows x64 release PE 构建 / 链接。companion 私有管道命令与 EOF / 长度边界的本机 Rust 测试 **2/2 通过**。
- 遥控器打包、签名清单、Win7 PE 边界及 redist 定向测试 **20 通过 / 1 Windows 平台跳过 / 0 失败**。只有固定声明的遥控器组件单独记录 Windows 10 1703 最低系统；兼容主程序及其他必需二进制继续执行完整 Win7 静态和延迟导入校验。

四处桌面版本同步为 **0.2.153**。真实 Windows CEF 麦克风、隐藏页面通话播放、IME 候选交互及 RC001 / RC003 蓝牙与跨应用输入仍待真机验证；不将交叉编译或假麦克风结果记为硬件验收，未发布安装包。

## 2026-11-13：Windows 原生浏览器 v1（0.2.117，Windows 实机待验收）

本轮桌面版本 `0.2.117` 已同步 `package.json`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock` 与 `src-tauri/tauri.conf.json`，补齐正常 Windows Tauri / WebView2 路径的基础 `browserSurfaceVersion: 1`。跨平台完整检查、网页宿主契约及隔离 Windows API 类型检查的实际结果如下；尚无 Windows 实机验证，不宣称其原生绘制、输入或安装包已验收，也未发布网页或桌面安装包。

本次只读排查确认两个独立问题：桌面此前仅在 macOS 声明并实现原生浏览器，其他平台直接返回不支持；当时线上 `/chat` 指向 AIChat release `b05d609fb478`，实际菜单脚本仅有文件、工具、终端。本地 AIChat 源码已包含不按操作系统隐藏的「打开浏览器」入口。桌面能力修复与网页入口发布需分别验收：本轮桌面修改不会替换线上网页菜单，网页也不要求与 MCP 同步发布。

实现与兼容边界：

- Windows 只声明基础 surface-v1，沿用 `open` / `navigate` / `back` / `forward` / `reload` / `bounds` / `hide` / `close` 及 `loading` / `loaded` / `title` / `error` 事件合同。自适应视图不声明可选 viewport-v1 或 scale-v1；直接请求 `viewport` 或缩放语义必须明确失败，网页现有能力检测继续禁用固定尺寸预设。macOS 的完整视口与缩放合同保持原样，Linux 与 CEF 兼容宿主不宣称支持。
- Windows 平台实现在 `src-tauri/src/browser_surface_windows.rs`，通过现有 WebView2 environment 创建独立的原生 controller，每个视图采用随机 profile 名并强制 InPrivate 模式。外站不注册为 Tauri WebView，不注入 AIChat 桌面初始化脚本、Bridge 或 IPC，不共享主页面 cookies / localStorage；关闭 host objects / web message，拒绝原生权限请求和下载。旧 WebView2 缺少私密 profile 支持时返回浏览器功能错误，不回退到共享主页面 profile。主窗口外链与登录弹窗继续沿用原策略。
- 命令继续验证可信主窗口发送者、受控实例 ID、URL、数量及边界；外站导航仅允许既有 HTTP(S) / 空白页策略，拒绝带用户名或密码的 URL。事件只回给所属主文档与实例，URL 敏感参数脱敏、移除片段，回传字段保持长度上限。
- 工具切页、遮挡和隐藏时收起原生视图，恢复显示不重放导航；关闭工具或主文档重新加载时销毁旧视图。异步创建和迟到事件不能复活已关闭或失效的主文档实例。
- 新网页与新宿主使用原生视图；旧网页与新宿主继续按既有功能运行；新网页与缺少能力的旧宿主继续使用 iframe，并保留外站嵌入结果未知的提示。缺少或未知可选字段不影响普通聊天、登录、文件和终端。

实际验证：

- `pnpm --prefix apps/aichat-rust check` 在允许测试监听 loopback 的授权环境完整通过：TypeScript、前端构建通过；Rust **263 通过 / 0 失败 / 3 忽略**，Node **482 通过 / 0 失败 / 8 平台或环境跳过**，其中 Windows 原生夹具在当前 macOS 环境跳过。macOS 原生浏览器实际夹具执行通过，不能据此推断 Windows 绘制或输入通过。
- `node --test /Users/chenliao/CODE/apps/official/apps/tools/AIChat/tests/unit/browser_surface_host.test.mjs`：网页宿主契约 **11/11 通过**。
- Windows x64 / ARM64 隔离 crate 直接引用生产 `security`、浏览器策略和 Windows 实现模块及新增原生 smoke 源码，`cargo check --offline --target <target>` 通过；这是生产模块和 smoke 的 API 类型检查，不是完整 Windows 应用构建、链接或运行。完整应用 Windows 交叉检查在 `ring` 的 C 编译阶段被本机缺少 Windows SDK `assert.h` 阻断，未报告为通过。
- 首次受限沙箱内的 `pnpm ... check` 记录 **197 通过 / 66 失败**，出现 loopback `EPERM` 等环境限制；允许临时本地测试服务后完整重跑得到上述通过结果。保留首次失败事实，不将其计入最终通过结果。

仍待在 Windows 实机验证 XFO DENY / CSP frame-ancestors none 页面绘制、前进后退刷新、原生点击与键盘输入、缩放 / DPI 与边界、遮挡隐藏恢复、下载和外部协议阻止、权限与网站数据隔离，以及最终 Windows 安装包。跨平台契约、macOS 原生夹具和隔离类型检查不能代替这些原生交互验收。线上浏览器入口仍需独立网页发布验收；本轮未发布网页或桌面安装包。

## 2026-11-13：目录授权事务与原生会话终态保存恢复（本轮验收范围）

本轮目标为桌面 `0.2.103` / Rust MCP `0.2.52`。产品、程序员与测试 Agent 分别确认合同、执行最小修复并使用隔离故障注入验证；本段记录本轮范围，不预填最终完整检查或冒烟通过数。保留下方已有记录及未提交的历史验证文字，不改写旧失败。

桌面 `NativeFiles::grant/revoke` 旧实现先修改内存授权列表再落盘。保存失败后，grant可能在下一次请求直接返回未持久化的已有授权；revoke可能使内存和磁盘分歧，后续变成false且重启恢复旧授权。现在先构造候选列表、保存成功后再替换内存。失败返回明确错误，原roots、已成功授权的opaque IDs和磁盘基线保持一致，存储恢复后可显式重试；成功撤销继续沿原 `removed=true` 路径关闭桌面终端，不扩大或改变PTY、路径、软链、Bridge v1合同。未知ID撤销保持无副作用的false，已持久化的重复授权保留原ID。

Rust MCP的另一个缺陷由本轮新故障注入定位：在明确观察到自有CLI结束后阻断registry/sidecar提交，旧事件处理忽略保存错误、将内存终态回滚为running，而native run已经移除。它与上轮Claude输出上限的历史5秒未知失败是不同证据，不能互相作为根因。

修复保留已观察的真实native状态、items及原request/turn身份。存储未确认时，旧客户端快照在已知终态上显示既有 `error` 状态和 `NATIVE_STATE_PERSIST_FAILED`，明确“结果未持久确认、不可自动重放”；native仍活跃时保留active状态并阻止重复运行。私有恢复标记不成为新的必需API字段。已退出harness即使保存失败也应detach，并清除失效pending；旧turn的迟到finish不修改新turn，也不为无变化事件落盘。

恢复仅重试本地文件提交：owned session GET可以补存已知结果，成功后清理私有错误标记、发布新cursor，恢复原先真实completed等终态。局部history损坏只修复当前changed session，其他session仍可正常提交；持久化行以旧客户端可读的错误状态及私有observed metadata保存待恢复结果，重启后仅能从确已落盘且身份匹配的metadata恢复，不能从已丢失的纯RAM或旧running猜测成功。普通用户intent/edit仍保持原事务回滚与“先持久化再派发”；重复nonce只返回原receipt，存储未恢复不派发新turn，恢复后用户可明确提交新nonce，不自动重放旧请求。

验收包括：临时授权store确定性保存失败后的多root/ID/磁盘一致性、拒绝未提交新授权、重试/重启与原撤权终端顺序；真实fake CLI终止屏障之后的registry与局部history写入故障、watch可观察错误/新cursor、重复nonce派发一次、其它session继续、恢复后精确已知completed及重新读取/重启一致，以及stale finish不覆盖新turn。故障只注入临时store，不使用磁盘耗尽、真实账号或用户目录；原生执行和普通intent保存失败分别验证，不放宽安全边界。

本轮证据根为 `.tmp/rust-terminal-recovery-20261113/`，修前红灯、修后定向与最终检查/冒烟分别留存新日志及源码身份。最终计数由冻结源码上的实际执行另行填写。Windows原生交互、真实账号、系统权限提示及最终安装升级继续独立待验；未据此宣称共享8089已变更或已发布。

## 2026-11-13：首屏完成后显示与本地资源条件缓存（0.2.102）

修复 `#app` 刚出现子元素就提前显示的问题：实际 AIChat 在 `renderShell()` 后仍初始化配置、会话和工作台。现在正常 Idle / Connecting 保持同一主窗口隐藏，优先等待网页已有的 `data-workbench-ready` 与启动进度条移除，再等待当前适用的 CSS、首屏字体及布局计算；先移除原生层，再一次显示工作台，不依赖隐藏 WebView 可能暂停的动画帧。失败或真实 20 秒页面期限到达后，在同一窗口显示恢复操作；重试再次隐藏。旧网页保留有效内容回退，登录和回放等可操作提示允许显示，不要求在隐藏窗口完成交互，不等待 MCP、图片、工具 iframe 或全部后台请求。账号、前后台意图、旧尝试身份与不重放规则保持原样。

缓存审计确认：主窗口唤回复用已有文档，不重新导航；正常 WebView 不开启隐私模式或清空持久网站数据。完全退出后仍需重新执行网页初始化。实际只读 HEAD 确认公开 SDK 与 Tailwind 静态资源响应包含 `public, max-age=31536000` 及 ETag；`/chat` 拒绝该 HEAD 请求（403），未验证其入口响应缓存，也未测量用户 WebView 的实际缓存命中率。网页包配置使用 `no-cache` 可验证后复用，部分皮肤请求显式 `no-store` 仍会读取，本轮没有修改外部 AIChat 仓库或账号数据缓存。

本地源码 / 离线包服务器原来对全部文件 `no-store`；现在成功静态响应使用 `private, no-cache` 与内容 SHA-256 ETag。路径、实际文件及字节验证先于条件命中，未改返回无正文 304，同大小修改立即 200，删除与链接逃逸仍拒绝并 no-store。条件头只在 HTTP 头区域解析，GET 正文不能伪装校验头；保留 HEAD、弱 ETag / 列表 / 通配符语义，不长期无条件缓存入口或清单，不修改 MCP/API 响应。

最终实际验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建通过；Rust **234 通过 / 2 忽略 / 0 失败**，Node **440 通过 / 5 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-ready-cache-check-final.log`。
- `pnpm --prefix apps/aichat-rust smoke`：5 套核心冒烟通过；真实 Tauri / AppKit / WKWebView 启动 **27 阶段通过**。首屏预先存在 loading 子元素，实际脚本持续运行时保持隐藏；完成标记与正文已就绪但关键 CSS 延迟 500ms 时仍隐藏，样式完成后显示。还覆盖后台、原生失败界面关闭 / Esc、后台迟到 ready、真实 20 秒超时、原生重试重新隐藏及成功显示。日志 `/private/tmp/keepwork-ready-cache-smoke-final.log`。
- `node --test apps/aichat-rust/tests/page-connection.test.cjs apps/aichat-rust/tests/native-startup.test.cjs`：定向 **42/42 通过**，覆盖新旧标志、忙碌外壳、CSS / 字体、可见与隐藏交互提示、pagehide / URL 变化 / 迟到 ticket、监听清理及既有恢复调度。
- 缓存真实 HTTP 回归包含 200 → 304、弱 / 多标签 / 通配符、HEAD、同大小编辑、删除、词法越界、已缓存链接转向根外，以及 GET 正文中的伪条件头；这些用例在最终完整检查中通过。Windows / Linux 原生显示和持久缓存命中未实机验证，旧网页兼容使用隔离夹具，不声称所有线上配对已验证。

四处桌面版本同步 **0.2.102**，`git diff --check` 通过。原生场景使用测试专属临时配置 / 非持久 WebView / 私有随机 Loopback，不连接共享 8089。没有重启用户现有桌面进程、修改其缓存或发布安装包；运行新构建后生效。

## 2026-11-13：初始化与工作台共用主窗口（0.2.101）

启动改为在既有 `main` 窗口内显示原生加载层，就绪后原位移除；不创建独立 `startup` 窗口，也不替换主窗口或 WebView。初始化、失败提示和重试保持窗口位置与尺寸；关闭、稍后、后台启动及迟到就绪继续遵循原有隐藏意图。保留可信主文档回执、20 秒超时、自动重试上限与旧网页兼容规则，无需同时更新 AIChat 网页或 MCP。

macOS 加载层绘制不透明且随主题变化的背景，移除后将键盘焦点交回实际 WKWebView；Win32 加载层随父窗口缩放和 DPI 变化更新，保留窗口操作并修复原生类名字节的生命周期；GTK 使用同窗覆盖层，快捷键随加载控件销毁，不在就绪后继续拦截。README 已统一为单窗口描述。

实际验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建通过；Rust **232 通过 / 2 忽略 / 0 失败**；Node **431 通过 / 5 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-single-window-check-final.log`。
- `pnpm --prefix apps/aichat-rust smoke`：5 套核心冒烟通过；真实 Tauri / AppKit / WKWebView 启动冒烟 **15 阶段通过**，包括同一主窗口及 WebView 身份、不透明覆盖、就绪文档焦点、后台隐藏、关闭 / Esc 后迟到就绪、真实 20 秒失败及原生重试。使用隔离配置档、非持久 WebView 与随机私有 Loopback，不连接共享 8089。日志 `/private/tmp/keepwork-single-window-smoke.log`。
- `node --test apps/aichat-rust/tests/native-startup.test.cjs`：**4/4 通过**，包括真实离屏 AppKit / WKWebView、亮暗布局、不透明像素、窗口缩放、焦点恢复及加载层回调释放。
- Windows `x86_64-pc-windows-msvc` 隔离 API 类型检查通过、零警告：使用真实 `windows-sys` 与最小 Tauri host stub，日志 `/private/tmp/keepwork-startup-wincheck.jV38Wu/check.log`。此检查不代表完整 Windows 构建或实机交互通过。Linux 仅静态复核。

最初沙箱内完整检查因本地监听被禁止而失败；保留日志 `/private/tmp/keepwork-single-window-check.log`。允许测试创建临时本地服务后重新执行通过，没有修改监听策略或跳过失败测试。四处桌面产品版本同步为 **0.2.101**，`git diff --check` 通过。本轮未发布安装包或重启用户现有桌面进程；已安装包冷启动、真实用户焦点切换以及 Windows / Linux 窗口交互仍需单独验收。

## 2026-11-13：原生剪贴板 ACL 与验证源码范围（本轮验收范围）

本轮目标为桌面 `0.2.100` / Rust MCP `0.2.51`，按三角色流程处理原生剪贴板JS授权、共用证据脚本的生成目录误收及音频取消夹具的时序竞态。本段记录最小合同及回归范围，不预填最终完整检查或冒烟通过数，也不重写下方历史失败。

Rust旧默认capability向main、pet、updates及配置的remote来源授予原生插件 `read-text`、`write-text`、`write-image`。这些插件命令直接操作原生剪贴板，不经过 `MediaGrants`；`withGlobalTauri:false` 也不等于阻止内部invoke。Electron参考没有向网页开放原生读取API。本轮撤销这三项未使用的JS allow，保留现有window/URL范围、Bridge v1方法及宿主插件注册，不扩大IPC或权限范围。

验收要求：

- 使用真实Tauri ACL resolver核对main/pet/updates以及既有本地/远程来源的插件读写请求被拒绝，并通过fake clipboard backend spy断言拒绝发生在实际后端访问之前；测试不读取、覆盖或清空用户真实系统剪贴板。
- 旧/新网页均不能经插件命令绕过权限；普通网页 `navigator.clipboard`、操作系统允许的手动复制/粘贴，以及遥控器原生系统输入继续遵循各自已有规则。撤销未使用插件授权不代表已实现完整WebView媒体/剪贴板持久授权，也不能用单测代替真人复制验收。
- 共用证据脚本只精确排除 `apps/aichat-rust/releases/` 生成目录；其中历史.app/DMG的增删改不改变相同源码的sourceHash。真实源码、配置、测试及其它属于源码的同名目录仍受指纹保护，最终安装包继续单独核对artifact大小与SHA-256。

后续完整桌面检查实际暴露 `pet-audio-capture` 取消用例失败：旧夹具设置20ms的resume超时，却在Stop之前经过5次真实 `setImmediate`，不能保证Stop先于deadline。受控旧顺序驱动在先处理timeout时复现同一错误，属于合法超时先发生后被误断言为应无错误。测试改为每个夹具独立VM、手动timer和resume-entered屏障，分别验证Stop先发生时无错误、timeout先发生时一次错误，以及late resolve/reject、重复Stop、旧deadline不影响replacement。生产音频源码、resume超时与硬件输入策略未修改，不通过增加等待、放宽期限或忽略测试掩盖竞态。修前源码、旧顺序驱动及修后定向日志存入新证据根的 `regressions/`；最终完整检查仍待单独记录。

MCP首次完整wire曾报告Claude累计输出上限用例在原5秒窗口仍running。恢复环境后，保持原25×100k输入、原期限和生产代码：新的idle observer观测约514ms进入failed、子进程退出、重复request未重放；原单用例约658ms结束，并覆盖其它session继续可用。这些是新身份与新回执下的独立诊断，未证明原完整失败属于生产缺陷或确定由负载导致，也不取代原失败。没有修改MCP源码、累计上限、原fixture或单用例期限；最终完整wire计划在大编译结束后使用 `--test-concurrency=1` 新执行，保留用例内部的并发断言。

本轮新证据根为 `.tmp/rust-clipboard-recovery-20261113/`。原 `.test-runtime/rust-agents-clipboard-20261113/` 等目录在并行工作期间被未知来源清理，部分raw日志与原报告已无法取得；不再声称旧报告仍完整保存，也不对首次失败的未采信息补造归因。已从仍可取得的 `/private/tmp` 日志恢复桌面失败等证据，并在新根的 `regressions/`、`mcp-diagnostic/` 及incident记录中区分恢复件、缺失件和新诊断receipt；指纹红绿证据也按实际可恢复内容记录。新完整检查与冒烟需生成新源码指纹和独立回执，不将丢失、失败或pending结果重新标为通过。真实账号、Windows原生交互、系统权限提示与最终安装升级仍独立待验，本段不作共享8089已变更或已发布声明。

## 2026-11-13：Bridge 桌面安装语义与构建身份回归（本轮验收范围）

本轮按产品、程序员与测试 Agent 流程处理两个已定位问题，目标版本为桌面 `0.2.98` / Rust MCP `0.2.49`；本段记录合同与待执行验收，不预填最终全量通过数。旧失败、既有版本与真实原生检查记录继续保留，不将早前通过结果移作本轮结果。

`window.aichatDesktop.installUpdate()` 保持 Bridge v1、原有参数和 Rust 返回形状，只处理桌面安装，遵循 Electron 的共享语义。Rust 旧实现优先处理 `mcp.can_apply`，会把网页“安装客户端更新”变成未经过 MCP 专属确认的服务重启；本轮移除这条错误分派。MCP 更新继续通过独立更新窗口中的明确确认入口，保留所有权、候选身份与不重放边界。

验收要求：

- **四象限**：桌面/MCP均未就绪，或仅MCP就绪时，Bridge调用返回当前 `UpdatesSnapshot`，不弹安装确认、不启动安装器、不退出、不应用MCP；桌面单独就绪或两者均就绪时，只处理桌面确认和安装，MCP pending保持不变。
- **取消与失败**：取消桌面确认返回当前快照，保留草稿、缓存与pending；准备、完整性校验或安装器启动失败继续返回原错误，不设置退出状态、不退出、不改走MCP。后续明确操作可重试，不自动重试不确定的安装动作。
- **并发**：Bridge与更新窗口的桌面安装入口共用单次执行保护；已有动作进行中时，第二次调用返回当前快照，不重复弹框或启动安装器。取消/失败释放保护，成功仍沿用 `{ok:true,restarting:true}` 和原桌面退出流程。确认前的busy状态不得冒充应用已退出。
- **兼容与隔离**：旧网页不需更改方法名、参数或Bridge版本；MCP专属更新按钮保留明确确认及外部owner保护，桌面安装缺失不影响普通聊天、文件或终端。夹具使用假确认、假安装器和隔离状态，不运行真实安装或共享服务。

另一修复涉及 Rust MCP 构建脚本在搬迁/复用 Cargo cache 后从旧路径读取构建身份；验收需复用已编译build-script，在新目录修改源码/commit后确认 `--build-info` 来自新目录，且旧目录后续变化不会影响新构建。同字节源码搬迁保持相同sourceHash；没有Git元数据时保持未知，不借旧工作树commit填充。详细规则见 MCP README 的构建身份段。

`0.2.97` 的完整检查真实失败于 `dev_server::tests::restarting_same_source_preserves_origin`：停止后重绑保存的 `127.0.0.1:21129` 返回 `EADDRINUSE`。当时没有采集端口持有者，不能追溯宣称初次失败一定由fork、某个外部进程或生产stop缺陷导致。原始完整检查日志与失败回执保留在本轮证据目录的 `desktop/`，不改成通过，也不由后续专项结果覆盖。

后续受控实验让测试自有fork子进程保留真实DevServer监听socket：父进程stop已join接受线程时，同saved origin仍稳定拒绝重绑；释放并回收该子进程后，同origin立即重绑成功。这验证了继承socket可以延长端口占用的机制，与首次21129失败的实际持有者未知分别记录。最小修复仅作用于 `#[cfg(test)]` 夹具：由生产start直接分配并持有首个listener，消除探测后释放的空窗；生命周期用例通过独立exact单测子进程隔离同测试进程内的并行fork。仍实际执行stop、二次绑定原origin及HTTP可服务检查，并覆盖子进程持有期间明确失败且registry不变。没有修改生产监听/停止策略，没有重试、切换saved origin、终止未知监听器或删除实际用户profile。定向结果与受控证据见 `regressions/dev-server-after.log`；后续 `0.2.98` 完整检查与冒烟使用新的 `desktop-final/` 证据目录，不复用 `.97` 全量结论。

本轮原始命令、日志、修前失败及最终回执计划统一保存在 `.test-runtime/rust-agents-build-install-20261113/`，由最终检查写入实际版本、源码指纹与计数。真实账号、Windows原生运行、平台注册以及最终安装包的真实安装/升级仍独立待验；本段不作已发布、已接管共享8089或完整业务通过声明。

## 2026-11-13：原生启动内容组居中（0.2.96）

按图标、间距和两行文字的实际宽度计算整个内容组的水平位置；正常态同时校正垂直重心，文字内部仍左对齐。失败态按钮位置、窗口尺寸和生命周期不变。已有 AppKit 夹具增加组中心与内容区中心偏差不超过 1pt 的断言，浅色 / 深色真实离屏预览已复核。

- `node --test apps/aichat-rust/tests/native-startup.test.cjs`：**4/4 通过**，包括原生布局、键盘与回调生命周期。
- `node apps/aichat-rust/scripts/startup-native-smoke.cjs`：编译 `0.2.96`，真实 Tauri / AppKit / WKWebView **14 阶段全部通过**，含 20 秒超时、原生重试、关闭 / Esc 后迟到就绪与后台隐藏。日志 `.test-runtime/native-startup-centered/smoke.log`。
- 四处产品版本同步 `0.2.96`，`git diff --check` 通过。本轮只调整 macOS 布局，未重跑与本变更无关的运行时选版矩阵；沿用上述隔离原生冒烟的验证边界。

## 2026-11-13：紧凑原生启动与 AGENTS 冒烟闭环（0.2.95）

本轮由产品 Agent 确认前后台、失败恢复、旧网页及运行时兼容契约，程序员修复后由测试 Agent 验证。原生启动采用 360×176 紧凑布局；主 WebView 在可信文档就绪前隐藏。启动可见性在单实例监听前初始化，避免后台启动期间收到的用户唤起被后续 setup 覆盖；关闭、Esc 和稍后保留隐藏意图，迟到就绪不反弹。

运行时检查覆盖正常启动防降级、同版本重打包仅显式应用、按选定引擎比较缓存、缺失对端元数据保持未知等规则。补齐外部 VS Code / Local Helper 所有权保护；二次探测的 PID、owner 或身份变化时停止接管并报告最新状态，不继续启动第二个实例。无本地基线时允许合法 feed 下载暂存，下载不等于激活。标准冒烟曾遇到并行提取启动函数后遗留的 `arch` 作用域编译错误，已修复；失败原始日志保留。

最终在 **macOS 15.7.9 / arm64** 执行：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建通过；Rust **220 通过 / 2 条件忽略 / 0 失败**，Node **424 通过 / 5 Windows 平台跳过 / 0 失败**。Rust 忽略项分别需要物理鼠标状态和实际联网 ASR，不计为已实测。
- `pnpm --prefix apps/aichat-rust smoke`：一次 Cargo 构建全部相关二进制，从 `compiler-artifact.executable` 获取实际路径，再执行 **desktop / runtime / PTY / pet / updates 五套核心冒烟，全部通过**；随后运行同次构建的 macOS 原生启动冒烟，**14 个阶段全部通过**。最终构建日志报告 `aichat-rust v0.2.95`，四处版本同步。
- 原生冒烟使用真实 Tauri 事件循环、AppKit Window、WKWebView、现有私密 IPC 和生产窗口生命周期函数。实际观测原生窗及主窗 `is_visible`，覆盖前台 pending → ready、后台始终隐藏、准备期间原生 Close / Esc 后迟到 ready、真实 **20 秒**超时失败及点击原生 Retry 后恢复；Idle 状态唤起后开始导航不丢失前台意图。

原始证据存放于仓库 `.test-runtime/native-startup-agents/`：`check-final.log`、`smoke-final.log` 及单独原生干跑 `native-startup-smoke-final.log`。此前 Prohibited 策略禁止测试窗显示、测试动态子类与 Tao 派发冲突，以及作用域编译失败，分别保存在 `native-startup-smoke-prohibited-failed.log`、`native-startup-smoke-passive-subclass-failed.log`、`smoke-compile-scope-failed.log`，没有将这些失败计为通过。`git diff --check` 通过。

原生夹具仅在 `dev-bins` 编译，使用随机私有 Loopback 服务和临时配置 / 非持久 WebView 存储，未启动共享 daemon 或账号流程。为避免影响用户键盘焦点，夹具采用不可聚焦测试窗口，并只在本测试进程临时抑制应用激活、退出后恢复；因此本轮不证明生产焦点恢复、已安装包冷启动、真实账号、遥控器、麦克风或 Windows / Linux 实机行为。冒烟的一次构建避免逐域重新编译，但共享 Cargo target 不构成不可变发布快照，本轮不作发布验收结论。

## 2026-11-13：自动更新的运行时所有权与冒烟修复（0.2.95）

按 AGENTS 三角色流程继续处理下方 `0.2.86` 完整检查失败，不把原有失败记录改成通过。兼容的 VS Code / Local Helper 服务即使早于本机捆绑版本，也保持原 PID 和所有权；桌面仅附加并显示实际观测到的运行版本、引擎、commit 和构建时间，缺失字段保持未知。桌面与 MCP 的更新检查继续独立，外部服务不被自动更新、重启或退出流程误杀。

替换桌面自有旧服务前复验 PID、owner、引擎、版本及 commit；身份变化、服务已升级或元数据变为未知时保留实际服务，不沿用第一次探测作停止决定。停止后仍有监听者时明确提示未启动替换服务。HTTP 健康失败不能证明端口空闲：首次启动和失败回滚的通用启动入口都要求 TCP 明确拒绝连接，端口仍占用或状态无法确认时保留监听者并报告冲突，不启动第二个候选。

端口守卫拒绝与候选实际启动失败分别处理；候选从未尝试，或竞争监听者使验证结果不确定时，保留 pending/current，不把包误标失败或伪报激活成功。只有候选经实际存活子进程、PID 与健康身份核验后才提升 current；确认失败且端口空闲时继续回退已验证版本。不会自动重放结果未知的工具调用或用户任务。

本轮回归使用临时配置档、随机回环端口、可控健康响应及测试自建子进程，覆盖外部 owner、复验期间身份变化、停止后监听仍在、HTTP 非成功或无效响应、候选与回滚受竞争监听阻断、pending 保留及正常启动/激活。五项桌面冒烟覆盖 desktop、runtime、PTY、pet 和 updates；更新冒烟仅下载并准备合成安装包，不启动安装器。额外真实 AppKit / WKWebView 冒烟验证原生启动窗口、前后台就绪、关闭 / Esc 后迟到就绪不弹窗，以及实际 20 秒失败后重试。

继续修复过程中保留两类失败：原生冒烟的测试专用 NSApp 子类导致 Tao `sendEvent` 递归并栈溢出，改为仅替换测试进程的 activation selector；隔离网页入口的就绪回执同时绑定实际 source / entry，旧二进制结果不代替重新构建后的整套验证。`0.2.90` 完整检查还暴露 source server 文件服务 / 路径遍历夹具的端口探测后释放竞态。`0.2.91` 由该夹具直接绑定 `127.0.0.1:0`，将原 listener 交给私有 `serve_listener`，不释放后重绑；生产路径仍经过 `source_identity`、`bind_source_origin` 和注册表，来源稳定、范围耗尽、端口冲突及路径隔离规则保持原样。

最终 `0.2.95` 实际验证：

- `pnpm --prefix apps/aichat-rust check`：退出码 0，TypeScript 与前端构建通过，Rust **220 通过 / 0 失败 / 2 忽略**，Node **424 通过 / 0 失败 / 5 跳过**。两个 Rust 忽略项分别要求真实鼠标已松开和线上 ASR，不计作本轮通过。日志 `/tmp/keepwork-update-0.2.95-check.log`。
- `pnpm --prefix apps/aichat-rust smoke`：退出码 0，重新构建后 desktop、runtime、PTY、pet、updates **五项全部通过**；真实 AppKit / WKWebView **14 个状态检查全部通过**，含实际 20 秒超时及原生按钮重试。日志 `/tmp/keepwork-update-0.2.95-smoke.log`。
- 检查及冒烟前后的 **155 项源码 / 构建输入摘要完全一致**：`/tmp/keepwork-update-current-source.json` 与 `/tmp/keepwork-update-final-source.json` 比较 `changed=[]`。旧 `verified-source.json` 属于更早版本，不作为最终验证依据；本轮没有以旧二进制或早前通过结果代替重新构建验证。

四处桌面版本同步 **0.2.95**。本轮未操作共享 8089、真实账号或硬件，未发布 CDN 或替换用户安装，不据此宣称 Windows / macOS 真实安装升级已验收；旧 Rust 客户端仍需先安装包含修复的新版，才能接回后续自动更新。

## 2026-11-13：AGENTS 三角色复核与冒烟修复

完整检查曾实际触发 `primary_button_is_up_without_a_held_click`：该旧用例直接读取真人鼠标状态，却未控制“左键已松开”的前提。首轮失败及执行期间源码漂移保留在 `.test-runtime/rust-agents-final/desktop/`。经产品/QA确认，常规CI改为两项可控macOS/Windows掩码解析回归，并复用现有拖动/释放状态机；真实系统采样断言保留为显式ignored，须在解锁桌面且主键松开时单独执行。OS调用、fallback与生产拖动策略不变，不以重跑碰巧通过代替稳定修复；后续完整检查使用新的 `desktop-r2` 证据目录。

并行任务持续写入版本和构建输入后，最终验证移到字节核对一致的隔离源码副本及独立编译缓存。隔离检查又复现浏览器超时夹具的空PID文件竞态：旧shell可能在重定向建文件后、写入PID前被正确超时终止。现将原等待循环拆为接收自有Child的helper，生产spawn/期限/kill/wait行为不变；测试直接以Child.id验证同一进程的超时、退出和已回收状态，无额外等待、重试或忽略。失败记录与修前源码保留。`desktop-snapshot-r2` 中 CEF 测试选中 Xcode Python 3.9 的环境失败也保留，后续完整检查显式使用已安装的 Python 3.12，不放宽归档安全过滤。

产品 Agent 与 QA 重新确认兼容契约后，程序员 Agent 修复启动选择与身份显示：同一引擎启动按已验证 current/bundled 的最高版本选择，不自动采用较旧或同版不同 commit 的 pending；显式 Node 不被历史 Rust cache 选回。附加服务的缺失版本、commit、构建时间和引擎保持未知，重连不继承上一实例身份。已验证 Node 候选的旧健康响应可省略 engine，但仅限本次存活 Child、匹配 PID 和正确服务身份；Rust v2 不放宽其明确引擎合同。

本轮先保留定向复现失败，再修复并执行完整 `pnpm --prefix apps/aichat-rust check`、五组桌面 smoke，以及 MCP 的单元/契约/构建、双引擎 wire、已提取 v2 包的真实二进制 smoke。MCP 冒烟脚本本身增加逐次 POST 的身份/所有权验证和有界清理回归。最终命令、计数、跳过及源码指纹以 `.test-runtime/rust-agents-final/` 与本轮 MCP 回执为准，旧版本通过记录不代替本轮。

共享 TypeScript/布局/固定 vendor 与已提交 canonical 快照分别核验。初次默认 auto/canonical 检查因相邻 AIChat 四个模块的进行中修改失败，保留该结果；同期任务提交并同步 vendor 后，最终 `npm run check:shared` 已通过。此复核未提交或同步外部进行中的工作。

最终文档与四处桌面版本同步为 **0.2.96**，在独立源码/编译缓存副本重新执行完整检查后再执行冒烟。桌面可核验回执位于 `.test-runtime/rust-agents-final/desktop-0.2.96/report.json`，MCP **0.2.48** 位于 `mcp-snapshot/report.json`；日志保留源码指纹、命令、摘要和平台跳过，不将失败回执覆盖成通过。Windows 干净机、真实平台协议注册、账号和硬件不从本机夹具结果推定通过；未触碰共享 8089 或发布清单。

## 2026-11-13：恢复桌面自动更新发布契约

根因是 Rust 发布器仅上传版本化安装包并写入 GitHub 下载链接，没有刷新客户端仍订阅的 `aichat-desktop/<target>/latest-client.json`；旧清单的顶层 ZIP 也不能由 Rust 的 EXE / DMG 安装路径直接使用。保留启动后 15 秒及每 6 小时检查，桌面与 MCP 改为并行检查，桌面包下载并通过完整性校验后通知，安装仍须用户确认。

发布契约：先上传并校验全部版本化安装包，再更新 Windows x64 / ARM64 与 macOS arm64 / x64 四个清单并验证 CDN 结果。已有清单顶层 legacy ZIP 字段全部保留，追加独立版本与发布日期的 `installer`；没有旧清单时顶层描述原生安装包。拒绝清单倒退或同版本不同安装包，不修改 Launcher 的签名 `stable.json`。新版 Rust 优先读取 `installer`，旧格式原生安装包保持可用；坏清单或下载失败保留缓存与实际错误，不能把不支持的 ZIP 宣称为可安装。旧 Rust 不识别 `installer`，须先手动安装本修复版才能接回后续自动更新，不宣称旧客户端可自动自救。

验收覆盖：四平台清单、legacy 字段保留、版本与包身份防回退、发布顺序及各阶段失败阻断；客户端新旧清单、无更新、包大小 / 摘要失败、离线缓存，以及 MCP 检查阻塞时桌面仍完成检查。自动化使用本地清单与随机回环服务；结果以本轮实际测试回执为准。本段不表示已发布 CDN、已替换用户应用，或已完成 Windows / macOS 真实安装升级。

本轮 `0.2.86` 实际验证：

- `pnpm --prefix apps/aichat-rust typecheck` 与 `pnpm --prefix apps/aichat-rust build` 通过。
- `cargo test --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --features dev-bins updates::tests --lib`：6 项通过，覆盖原生 / 历史 / 独立版本清单、ZIP 不支持、坏清单、下载失败缓存身份及 MCP 响应延迟时桌面仍下载完成。
- `cargo run --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --features dev-bins --bin updates-smoke`：通过；仅准备隔离测试包，不启动真实安装。
- `node --test apps/aichat-rust/tests/*.test.cjs`：424 项通过、5 项跳过；发布与更新定向 68 项全部通过。`node --test scripts/rust-validation-workflows.test.cjs`：4 项通过。
- 完整 `pnpm --prefix apps/aichat-rust check` 未全通过：最新运行的 Rust 测试 202 项通过、1 项忽略，`runtime::update_tests::older_vscode_and_local_helper_peers_keep_ownership_even_when_a_newer_bundle_exists` 失败（预期 attached，实际 error）。该失败位于工作区原有运行时改动，本次未修改其实现；不可据此宣称完整应用检查通过。

## 2026-11-13：Rust 产品优化、兼容检查与证据留存

本轮增加可选 Bridge v1 `launchIntents`：严格系统协议、单实例转发、可信主文档私密能力票、pending/ack 和首次引导标记。Rust MCP 使用独立 `mcp-stable-rs` v2 feed；Node v1 保留。下载只暂存，应用更新及后续宿主启动沿用激活流程，候选健康通过后才提交 current；普通重启保留 previous，失败优先回退上一个已验证运行时。缺失/过期候选、较新实时服务、外部 owner 及 Local Model 无 PID 的旧健康接口分别有隔离回归；ZIP 提供条目和展开大小上限。

PR 校验加入 Windows/macOS 原生回归、强制 Node/Rust 对照、真实二进制 target 的本地 v2 产物与失败日志。`rust-validation-evidence.cjs run/collect/verify` 保存源码指纹、命令、日志摘要与未执行 gate；源码变化和日志被改写会拒绝复用回执。最终执行结果保存在仓库 `.test-runtime/rust-optimization-final/`，按产品独立收集。完整执行入口与证据层级见 [Rust 发布验收清单](../../docs/acceptance/rust-desktop-release.md)。

本机验证命令：

```sh
pnpm --prefix apps/aichat-rust check
pnpm --prefix apps/aichat-rust smoke
node --test scripts/rust-validation-workflows.test.cjs scripts/rust-validation-evidence.test.cjs
node scripts/sync-aichat-runtime.cjs --check --mode packaged
node scripts/build-node-reference.cjs
KEEPWORK_MCP_REQUIRE_NODE_REFERENCE=1 node --test scripts/contract/*.test.cjs
```

所有本轮自动化使用隔离 profile、测试子进程或随机回环端口，不操作共享 8089、真实渠道或用户账号。不把 macOS 夹具扩展成 Windows 干净机、系统协议实际注册、官网唤起、真实模型首问、遥控器或麦克风验收。相邻 AIChat 的 canonical `text_tool_calls.mjs` 与已打包副本不同；显式 packaged 检查及对照构建不会修改 vendor，canonical 检查继续报告真实差异。未上传或提升任何 CDN 清单。

## 2026-11-13：macOS 发布页连接本机 MCP 与分身（0.2.82）

用户提供的同页对比中，Chrome 能显示三个分身，已安装桌面 `0.2.78` 没有显示；本机内置 Rust MCP `0.2.44` 健康并声明 `personasApi`，但没有 AIChat presence。隔离实测确认：macOS 15.7.9 的 WKWebView 在 HTTPS 页面访问 HTTP loopback 时，在请求抵达服务器前失败。同一自有 HTML 改为 HTTP 来源即可访问；精确 ATS 例外及 WebContent ATS 例外均不能解决。没有采用关闭 WebKit 安全检查或迁移分身 owner 的方案。

主窗口现在安装受限 `WKScriptMessageHandlerWithReply`；HTTPS 可信顶层页的既有 `fetch` 在访问精确 `localhost:8089` / `127.0.0.1:8089` 时使用该通道。原生独立核对实际 WebView、主框架 URL 与 securityOrigin，强制真实 Origin、固定回环目标、保留 Bearer 与 owner，拒绝 Cookie、代理、重定向及非法头；其他请求仍由原浏览器执行。响应按消费拉取，每块最多 64 KiB、缓冲最多 1 MiB、最多 32 个请求，请求体最多 32 MiB。取消不重发，导航开始和提交均清理旧请求。Basic / Digest / NTLM 认证挑战明确返回 `MCP_HTTP_AUTH_CHALLENGE_UNSUPPORTED`，避免 Foundation 自动重新发送请求；Bearer 401 保留原始 HTTP 状态和正文。

已执行验证：

- `pnpm --prefix apps/aichat-rust check` 最终通过：TypeScript、前端构建，Rust **168 通过 / 1 默认忽略**，Node **384 通过 / 4 平台跳过 / 0 失败**。日志 `/tmp/keepwork-macos-mcp-check.log`。初次沙盒运行禁止回环夹具；放行隔离测试后的一次运行遇到既有鼠标按键采样测试，最终重跑通过。
- 新增 JS 合同测试 **10/10**；真实 WKWebView 夹具 **1/1**，实际加载生产 JS shim 与原生实现，仅在测试副本替换随机端口。覆盖旧 health 的可选字段缺失、旧 MCP initialize/session、分身列表、二进制、SSE/NDJSON、Abort、标准 Response 读取及 iframe/来源/端口/头部/重定向隔离。Bearer 401 与 Basic / Digest / NTLM 场景均断言每个 POST 只收到一次。
- `cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过；日志 `/tmp/keepwork-macos-mcp-build.log`。`git diff --check` 通过。

所有自动回归使用自有 HTML、临时配置和随机回环 mock，未替换已安装应用或改变真实分身数据；尚未对登录账号执行修复版整窗验收。四处桌面版本同步 **0.2.82**；网页和 MCP 服务不要求同步升级。安装包发布使用 `aichat-rust-v0.2.82` 标签及 `AIChat Rust release packages` 工作流，三个平台的安装包完成 CDN 大小与 SHA-256 校验后才公开 GitHub Release；完整下载地址写入 Release 正文及 Actions 发布摘要，沿用按版本禁止覆盖的 CDN 路径。

## 2026-11-13：聊天页面等待 SDK 时的真实首屏（0.2.81）

用户截图的黑色画布来自已进入 `localhost:3001` 的 AIChat 文档：`startup-progress` 已出现，但 `initTheme` 仍在等待包初始化、Tailwind、SDK 和工作台模块，因此基础 CSS 的默认深色先绘制。前两轮仅覆盖本地连接页及已应用主题的页面，遗漏了此阶段。

AIChat 源码现在在样式表之前只读解析 URL、手动偏好或本地 07:00–19:00 调度，以临时根标记提供首帧颜色；body 初始化后立即接管并移除标记，运行时首次选色采用相同规则。桌面同时对已配置、受信任 AIChat 顶层入口注入一次性预主题，兼容旧网页；菜单切换入口时复用现有有效页面票据，在文档仍有效、URL 未变化且工作台未接管时补齐，不新增 IPC 或放宽 URL 校验。根标记、临时样式和观察器及时撤销，后续用户/宿主切换与皮肤正常接管。bootstrap 入口只含 origin/path，不暴露 query、fragment 或凭据。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript 与前端构建通过；Rust **168 通过 / 1 实连默认忽略**，Node **373 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-real-startup-check.log`。桌面专项 **127/127** 是完整检查的子集，涵盖预主题、作用范围、单次执行、有效/拒绝/迟到票据及入口隐私。
- AIChat 真实 HTML/CSS 浏览器启动回归 **28/28**：挂起真实包模块或 SDK 请求，在只有原始进度条、空工作台时采样实际背景和标题栏颜色。覆盖新网页独立运行、新桌面注入新网页、新桌面注入旧缓存页面，手动亮暗、自动时段边界、URL/query/hash 优先及不可读存储。日志 `/private/tmp/keepwork-real-startup-final.log`，截图 `AIChat/.test-runtime/screenshots/startup-theme-rust-manual-{light,dark}.png`；亮暗截图已视觉复核。
- 保存的真实修复前 HTML/CSS 在 `web startup manual-light` 场景确定失败，日志 `/private/tmp/keepwork-real-startup-before/result.log`；这是工作树源码对照，不是历史版本实连。现有工作台主题调度浏览器回归最终 **2/2**，日志 `/private/tmp/keepwork-real-startup-schedule-tap.log`；首次报告异常失败已保留说明，不计为通过。
- Web 主题源码行为测试 **17/17**，包组成/契约/资源检查 **32/32**；库存检查通过（91 个源包、3 个配置）。JavaScript 语法、JSON 与两仓差异检查通过。未运行 AIChat 的 Vite、构建、部署或发布命令。
- `cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，日志 `/private/tmp/keepwork-real-startup-native-build.log`，本地开发程序已重新编译。

本轮使用隔离 SDK/网络夹具，没有真实账号或模型请求；不把 Chrome 注入脚本验证等同原生 macOS/Windows 整窗实测。修改源于 `apps/official/apps/tools/AIChat` 与本仓桌面，各自独立生效，无需更新 MCP。四处桌面版本同步 **0.2.81**。

## 2026-11-13：亮色启动主题记忆（0.2.80）

修正上一轮启动页按系统外观取色的规则：现在启动和连接恢复使用本配置档最近一次受信任聊天页的亮暗模式，无有效记录时默认亮色；系统深色不再覆盖应用亮色。主题独立保存至 `desktop-theme.json`，不修改旧 `settings.json` 或网页 origin 的偏好。原生窗口显示前设置主题与不透明背景；本地页面在当前状态快照返回前保持透明且不绘制正文/标题栏，随后统一应用 `status.theme`，避免恢复时使用过期启动缓存。

宿主按已验证主窗口 URL 区分 shell，启动/恢复页的主题报告不改写记忆；无 CSS 主题信号的 `confirmed:false` 报告同样不覆盖，旧调用省略该字段保持有效。状态字段 `theme` 为可选新增字段，旧宿主缺失或返回未知值时本地页默认亮色。主题写盘失败仍保留本进程最新外观，不阻断聊天或恢复。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript 与前端构建通过；Rust **167 通过 / 1 实连默认忽略**，Node **337 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-light-startup-check.log`。
- 标题栏、连接页和菜单专项 **91/91**；`cargo test --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --features dev-bins theme::tests` **6/6**。覆盖快照等待时不报告系统猜测、保存主题压过系统、无记录默认亮色、聊天主题接管、同进程恢复/下次启动、配置档隔离、旧设置不变及写入失败后保留内存主题。
- Chrome 隔离页面 **8 个启动组合**通过：TypeScript / Rust 注入两条路径分别验证保存亮色+系统深色、保存暗色+系统亮色、无记录+系统深色、未知字段+系统深色；检查快照前透明且正文/标题栏隐藏、首个可见背景/标题栏颜色、系统变化不覆盖，以及失败恢复读取最新快照。脚本 `/private/tmp/keepwork-startup-preference-smoke.cjs`，日志 `/private/tmp/keepwork-startup-preference-smoke.log`；亮色对照截图 `/private/tmp/keepwork-preference-rust-init-script-light-os-dark.png`。两套真实脚本的页面深浅切换、body CSS 变量、混合色与延迟皮肤另已回归通过，日志 `/private/tmp/keepwork-startup-page-colors-smoke.log`。
- `cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，本地开发程序已重新编译，日志 `/private/tmp/keepwork-light-startup-build.log`；`git diff --check` 通过。

上述浏览器测试使用隔离状态夹具，Rust 持久化测试使用临时配置档；未访问真实账号、迁移网页设置或发布安装包。原生 macOS / Windows 整窗首帧尚未实机验收。四处版本同步 **0.2.80**，本轮规则取代下方 0.2.79 的“跟随系统”约定。

## 2026-11-13：启动画面与深色顶部栏（0.2.79）

正常启动显示居中品牌、加载提示和轻量进度动画，跟随系统深浅色并支持减少动态效果；连接失败后才显示恢复按钮，诊断默认折叠。保留同一 WebView、20 秒超时、5/15/30 秒退避重试和旧宿主手动重载。标题栏的 TypeScript 与 Rust 注入路径共用 `src/chromeTheme.js`，监听 document 非冒泡主题事件、原有 window 事件、样式表加载与主题属性变化，并在页面 CSS 上下文解析变量和混合颜色。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript 与前端构建通过；Rust **161 通过 / 1 实连默认忽略**，Node **329 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-startup-theme-check.log`。初次沙盒运行因禁止回环监听失败，允许隔离 HTTP/WebSocket 夹具监听后完整重跑通过。
- `node --test --test-reporter=dot apps/aichat-rust/tests/titlebar.test.cjs apps/aichat-rust/tests/page-connection.test.cjs apps/aichat-rust/tests/menuChrome.test.cjs`：**83/83**。覆盖两套标题栏、默认深色无 `.dark`、`body.light` 切换、非冒泡事件、延迟样式、系统偏好、重复同步去重，以及正常启动隐藏恢复入口、失败/重试状态、旧宿主、超时退避和防并发。
- Chrome 无头隔离页面验证两套实际脚本的可见颜色：深浅切换、body 局部 CSS 变量、`color-mix()` 和延迟皮肤加载均通过。加载构建后的入口验证明暗启动居中、640×480 无横向溢出、减少动态效果、失败后显示恢复操作、折叠详情及点击重试均通过。临时验证脚本 `/private/tmp/keepwork-chrome-browser-smoke.cjs`，日志 `/private/tmp/keepwork-chrome-browser-smoke.log`，截图 `/private/tmp/keepwork-startup-{light,dark}.png` 和 `/private/tmp/keepwork-recovery-{light,dark}.png`。未加载真实账号或连接线上聊天/MCP。
- `cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，日志 `/private/tmp/keepwork-startup-theme-build.log`。四处产品版本同步 **0.2.79**，`git diff --check` 通过。

浏览器夹具不等同 macOS WKWebView / Windows WebView2 原生窗口实测；本轮未发布安装包，已编译本地开发程序，需重启客户端生效。

## 2026-11-12：已配对遥控器默认自动开启（0.2.76）

按照用户最新要求，`autoStart` 默认为 true；有效旧配置省略字段时同样开启，未知旧字段继续忽略，损坏配置则关闭自动开启、保留原文件并显示错误。启动及后台定时检测只使用系统已配对/已连接证据，唯一匹配才启动现有 BLE 会话；无设备时不主动扫描、不拦截 F5、不弹窗或抢焦点。多设备歧义、指定 ID 不匹配、配对证据不足及权限问题均给出明确状态，不任意选设备或反复弹出授权。

本轮验证重点：取消「配对后自动开启」须持久保存 false 并停止当前会话；重新勾选解除当前进程的停止/错误抑制并重新被动检测。手动停止仅抑制当前进程的自动恢复，重启按偏好执行；false 时仍可手动临时启动。覆盖之后配对/唤醒、候选变化、并发/迟到检测、开关写入失败和停止/退出竞态，确保关闭或 shutdown 后旧检测不能重新拉起。完全退出需终止 watcher 及会话，关闭设置窗口继续沿用后台运行行为。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建通过；Rust **160 通过 / 1 实连默认忽略**，Node **293 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-remote-autostart-check.log`。
- 自动开启 Node 契约 **5/5**、隔离纯 Rust 策略 **9/9**；配置/生命周期集成验证默认值、旧格式、显式 false、损坏/不可读配置不覆盖、关闭持久化、手动停止仅本进程抑制，Stop/Off/手动启动/退出后的迟到配对结果均不能建立会话。无设备和探测失败路径不创建原生输入；关闭选项取消已有夹具会话并阻止迟到文字及发送口令。
- 配对候选选择 **6/6**，覆盖普通耳机/键盘、无配对、唯一设备、多设备、不同来源的同一设备合并、指定 ID 与证据不符、身份冲突及 MAC 不能冒充 CoreBluetooth UUID。macOS 原生探测文件编译通过；新增只读探测模块的 Windows x64、ARM64 独立 `cargo check --offline` 通过。独立编译使用隔离宿主，不等同完整 Windows 客户端实测。
- 自动检测最多一个在途任务，退出/偏好/手动操作会撤销旧探测；权限和其他探测错误暂停重试。蓝牙适配器关闭或尚未可用属于可恢复等待，不因该状态永久停用自动开启。设置轮询不覆盖之后发起的开关操作，也不抢焦点。
- 四处版本同步 **0.2.76**；`git diff --check` 通过。`cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，macOS 开发程序构建日志 `/private/tmp/keepwork-remote-autostart-build.log`，需重启原生客户端生效。

真实 macOS/Windows 配对、权限和休眠唤醒仍需设备实测；本轮没有启动真实输入监听或向用户前台发送按键。macOS 对已保存的指定 CoreBluetooth UUID 若无法从系统配对记录验证对应关系，会明确暂停并提示手动启动或清空设备 ID；不会拿配对记录的 MAC 冒充 UUID。上述默认开启与停止规则替代下面历史版本中的默认关闭约定，语音、清除和发送契约沿用前轮记录。未发布安装包。

## 2026-11-12：遥控器清除、原生发送与操作引导（0.2.75）

本轮增加当前输入框清除和三张操作卡，设备/权限说明折叠显示，实时展示按键来源与可用状态。macOS 仅接收严格确认的小米 HID 设备 page `0x07` / usage `0xF1` 返回键，短按请求清除；这不是普通键盘 F1，不全局重映射 Enter/Escape/Menu，不写入设备 UserKeyMapping。多个候选 HID 来源无法消歧时禁用物理清除，语音输入及整句口令继续可用。Windows 不尝试电源键或返回键映射，以整句「清除提示词」提供清除入口。

OK 在两个平台上保持系统原生 Enter，客户端不拦截或额外注入。操作卡要求识别完成后再短按；不排队、不自动补发，不把原生 OK 的通过视为客户端已经确认目标应用提交。整句「发送提示词」继续使用上一轮一次系统 Enter 契约，目标应用自身的忙时/换行规则不变。

清除仅在当前焦点可编辑、非只读且修饰键已松开时执行 Cmd/Ctrl+A、Backspace，不读写剪贴板，不恢复历史选区，不聚焦其他窗口。角色/只读检查只用于清除，不重新阻止缺少 AX/UIA 选区元信息的普通口述。整句「清除提示词」沿用精确匹配规则：仅修剪首尾空白和末尾 `。．.!！?？`，不匹配引用、长句、内部空格或后缀。物理返回键可取消当前录音及在途 ASR，迟到结果不得输入；按住语音键期间取消后持续丢弃到松手，不发送 `MIC_CLOSE`。语音清除命令必须先完成其 ASR，不承诺即时取消正在识别的其他段落。

本轮验收要求：

- **来源与普通键盘**：单只确认设备的返回键触发清除；未知设备、不同 VID/PID/usage、普通键盘 F1/Escape/Enter/Menu、注入事件和多设备歧义不触发物理清除。重复按下、持续按住及重复报告不能多次清除；OK 原生事件继续通过，客户端额外 Enter 次数为零。停止、断连、设备移除和退出后监听释放，旧来源迟到事件无效。
- **跨 collection 释放屏障**：HID 来源集合发生变化后，仍按住的物理键必须先释放，再接受下一次全新按下—松开。此状态按同一物理设备共享，不能因 collection 重排、新枚举或局部 `downMask` 被重建而失效。覆盖“按住 → 同设备 collection 重排 → autorepeat down → up”，这一序列清除次数必须为零；只有所有仍按住的键释放后，新的完整短按才可触发一次。多 collection 交错、设备切换和旧回调迟到均不得把持续按住识别为新的清除操作。
- **清除行为**：受控可编辑输入框被全选后删除一次，当前既有选区不影响清空整个输入框；只读、非输入焦点、无法确认可编辑性及修饰键按下时不执行清除并准确提示。剪贴板读写、窗口激活和历史光标恢复为零；不能把整个页面、文件列表或其他非编辑区域作为清除目标。
- **录音/识别竞态**：物理返回键取消本轮录音/ASR并尝试清除，后续结果不重填、不发送；覆盖清除与 ASR 完成交错、仍按住语音键、重复清除、失败、停止/重启和 generation 变化。语音清除仅使用有效最终结果，重复/中间结果不执行，长句保持口述。取消不发送 `MIC_CLOSE`，下一次全新 PTT 仍能录制。
- **界面与开始输入**：操作卡区分语音、清除、发送，来源不可用或歧义时说明原因；设备与权限说明可展开，核心操作始终可见。「就绪，开始输入」由用户显式点击后隐藏设置并返回主窗口，不恢复历史外部应用或光标；后台输入期间不因状态更新抢焦点。普通口述、两条整句口令、云端失败和停止路径回归。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建通过；Rust **144 通过 / 1 实连测试默认忽略**，Node **288 通过 / 4 平台跳过 / 0 失败**。最终日志 `/private/tmp/keepwork-remote-buttons-check.log`。本地 WebSocket 夹具需要回环监听，最终检查在允许该监听的环境执行。
- 最终完整检查中的 `remote_voice::` 专项 **43 通过 / 1 实连测试默认忽略**，包含取消录音后丢弃到松手、仅取消 pending ASR 不影响下一段、已 ready/未 ready 的文字及发送口令均随拥有的 future 失效、清除口令精确匹配和零剪贴板/零 Enter。
- 按键及原生输入 Node 隔离夹具 **6/6**：生产 HID 分类器拒绝未知来源/普通键、歧义和过期操作，覆盖重复报告、初始 held/未知状态、跨 collection 释放屏障以及重排后 autorepeat 不误清空。HID 夹具禁止创建真实 manager、检查输入授权或启动监听线程。生产清除函数在可编辑当前焦点只产生一次 Cmd+A、Backspace，只读/安全输入/非编辑区域不产生删除；普通口述和发送仍无需 AX 选区快照。
- Windows x64、ARM64 的独立原生模块 `cargo check --offline` 通过，包含 BLE/ASR/ATVV、系统输入及新增 UIA 可编辑性检查；应用外壳使用隔离 stub，此项不等于真实 Windows 蓝牙或界面已验收。
- 四处产品版本同步 **0.2.75**；`git diff --check` 通过。`cargo build --offline --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，macOS 开发程序构建日志 `/private/tmp/keepwork-remote-buttons-build.log`，需要重启原生客户端生效。

物理返回键接入与清空、OK 原生发送、权限及多设备状态仍需真实遥控器验证。RC003 的设备属性和返回键 HID element 在实际系统是否可见尚未实测；RC001 或 Windows 返回键不宣称支持，提供语音清除降级。受控 HID/输入夹具不等于真实遥控器到目标应用操作已通过，本轮未向用户前台发送或清除内容。用户此前已确认其设备上识别和复制成功，此证据不扩展为本轮物理清除已通过。保留旧版本验证记录，不把其旧目标快照或零 Enter 的普通口述结论套用于新动作。未发布安装包。

## 2026-11-12：遥控器「发送提示词」语音命令（0.2.74）

用户明确要求说「发送提示词」时帮助发送。该命令仅以整段最终 ASR 文字匹配：修剪首尾 Unicode 空白和末尾句末标点 `。．.!！?？` 后，必须精确等于 `发送提示词`。不删除引号、内部空白或内部标点，不使用 contains、后缀、同音或语义匹配。正文后附「发送提示词」仍为普通口述，不扩展为同段输入并发送。匹配后只向执行时当前前台键盘焦点发送一次 Enter，不粘贴命令字、不读取或修改剪贴板、不恢复旧焦点；普通口述保留当前光标粘贴且不按 Enter。此段补充下面 0.2.73 历史记录的普通口述契约，发送动作仅由精确命令触发。

本轮验收要求：

- **精确匹配**：`发送提示词`、带首尾空白或末尾 `。`、`！`、`?`、重复句末标点的结果触发一次 Enter。`请发送提示词`、`解释一下发送提示词是什么意思`、`正文，发送提示词`、`“发送提示词”`、`发送 提示词`、`发送，提示词`、同音词及重复命令组成的长句均正常口述，不触发发送。
- **动作与焦点**：匹配命令时 Enter 为一次，paste、剪贴板读写、窗口激活和光标恢复均为零；输入框已有内容保持原样交由目标应用处理。录音后切换应用或输入框时使用执行时的当前焦点。成功状态显示「已发送回车指令」，不声称提示词已经提交。目标应用按自身 Enter 规则处理；AIChat 当前普通聊天忙时 Enter 会停止生成，非忙时可发送，外部编辑器可能换行。客户端不检测网页忙碌状态、不引入网页发送协议，也不自动排队或补发第二次 Enter；应在受控应用夹具中区分这些结果，不把系统按键成功当成所有应用均已成功提交。
- **取消与失败**：只处理当前有效 generation 已完成的 ASR 结果；中间识别结果、旧轮迟到回调、停止、退出、空结果或 ASR 失败不发送。重复结果/完成通知不得重复执行 Enter。修饰键按下时不发送，提示「请松开修饰键」，不自动松开用户按键；系统权限或输入失败显示实际错误，结果不确定时不自动重试。
- **普通输入回归**：非命令口述仍向当前焦点粘贴一次、不发送 Enter；保留云端识别、默认关闭、忙时整段丢弃、网络失败不自动重传、停止取消和剪贴板错误处理。命令识别不引入网页或 MCP 注入接口。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建、Rust **134 通过 / 1 实连测试默认忽略**、Node **284 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-voice-send-command-check.log`。
- 原生输入专项 Rust **16/16**、Node **6/6**，覆盖精确匹配标点矩阵、普通长句与引号不触发、命令零剪贴板/零粘贴且只发送一次、停止/修饰键保护和不确定失败不重试。两个真实本地 WebSocket 到 ASR 最终结果再到假输入后端的集成夹具，分别验证临时口令变为最终长句时零发送，以及最终口令一次发送；独立的下一段同名口令仍可执行，不按文字全局去重。
- macOS 生产函数经完全隔离的剪贴板与键盘事件夹具验证：普通口述为 Cmd+V，命令为 Return 键码 36 的按下/释放且修饰标志为零，输入框草稿和剪贴板不被命令文字改写。Windows x64、ARM64 原生输入模块独立编译检查通过。未向用户前台发送真实 Enter 或外部消息。
- 四处版本同步 **0.2.74**；`cargo build --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，已生成新 macOS 开发程序，需重启原生客户端生效。日志 `/private/tmp/keepwork-voice-send-command-build.log`。

尚未将真实遥控器说出命令后发送 AIChat 提示词计为通过；上一轮用户已确认识别和复制成功，不代表本轮语音发送已实测。按键夹具不验证目标应用实际提交、AIChat 忙闲状态或服务器接收，不把一次 Return 送出当成所有应用均已发送消息。未发布安装包。

## 2026-11-12：遥控器识别文字直接输入当前焦点（0.2.73）

用户已反馈真机语音识别成功，并提供状态截图，显示文字已经复制但要求手动粘贴。本轮据此修复正常输入框被降为仅复制的问题：旧实现要求录音开始时的窗口、控件和选区快照与输入前完全相同，而 WebView 可能不提供 AX/UIA 文本选区，光标移动也会改变快照。本轮移除这项输入前置条件，识别完成时向当前前台应用的键盘焦点直接发送一次系统粘贴。下面历史 0.2.71 记录中的起始目标绑定、AX 选区校验及目标变化后仅复制，描述的是当时实现，不再适用于本轮输入行为。

使用时先点击目标输入框；录音或识别期间移动光标、更换输入框或切换应用，以完成时的当前位置为准。不恢复旧窗口或光标，不激活应用，不按 Enter，不自动发送聊天消息。缺少可访问性控件/选区元信息不会阻止普通系统粘贴。修饰键仍按下时不执行输入，提示「请松开修饰键」，不能误报光标或前台应用已变化。停止、退出和旧 generation 继续取消迟到结果，不改变 ATVV、Keepwork ASR、默认关闭及忙时丢弃新录音的契约。

本轮验收要求：

- **输入行为**：在 HTML textarea、contenteditable 和外部编辑器中接收一次系统粘贴，覆盖没有 AXSelectedTextRange/UIA TextPattern 的输入框。录音后移动光标、更换输入框或切换应用时文字进入完成时的位置；当前选区由目标应用正常替换，原窗口和光标不被恢复。
- **取消与按键**：停止、退出、旧 generation、空/无效文字及 ASR 失败不写入剪贴板、不发送输入；成功路径至多一次粘贴且不发送 Enter。按住 Ctrl、Alt、Shift、Command 或 Windows 等修饰键时不输入，错误原因准确，不自动释放用户按键或重复发送。
- **范围与错误**：AIChat 与其他应用采用相同的当前焦点语义，不强制切回聊天输入框。剪贴板写入、系统权限或按键发送失败显示实际错误。输入发送成功不能单独证明所有目标应用都已接收文字，需以真实输入框内容验收。

已执行验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建、Rust **126 通过 / 1 实连测试默认忽略**、Node **284 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-remote-voice-direct-input-check.log`。
- 新增 Rust 输入交付回归 **8/8**，覆盖没有目标快照时当前焦点输入、修饰键、空/无效文字、复制期间停止、迟到调用和不确定失败不重试；停止 generation 的主链测试继续通过。
- `node --test apps/aichat-rust/tests/remote-voice-native-input.test.cjs`：**2/2**，真实 macOS 原生复制/粘贴函数在隔离的剪贴板和键盘事件边界下，向当前受控输入框的光标插入一次中文，旧输入框不变，AX 查询为零且不发送 Enter。没有访问真实系统剪贴板或向用户前台发送按键；该夹具不是实际 WebView/真实桌面端到端测试。
- Windows x64、ARM64：新 BLE/ATVV/ASR/原生输入模块及测试的隔离集成 `cargo check --offline --tests --target <target>` 均通过；去除不再使用的直接 UIAutomation 依赖，异步任务继续满足 `Send`。临时宿主夹具 `/private/tmp/keepwork-native-remote-voice-check`，不是 Windows 链接打包或真实键入测试。
- 四处版本同步 **0.2.73**；`cargo build --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，已生成新 macOS 开发可执行程序，需重启原生客户端进程生效。日志 `/private/tmp/keepwork-remote-voice-direct-input-build.log`。

用户反馈可作为其设备上识别和复制已经成功的证据，我们未亲自执行完整真机链路，也尚未将修复后的真实遥控器到输入框直接输入计为通过。还需在 macOS 和 Windows 的实际 AIChat 输入框及外部编辑器验证输入、焦点切换和修饰键行为。既有协议、静音实连及历史 AX 夹具结果不能替代这些验证；未发布安装包。

## 2026-11-12：固定分辨率完整缩放显示（0.2.70）

上一轮只验证网页内部尺寸，遗漏较小面板应完整显示固定视口的要求。新增独立可选 `browserSurfaceScaleVersion: 1`，依赖 surface-v1 和 viewport-v1。工具使用 `min(1, 可用宽/视口宽, 可用高/视口高)` 计算显示比例；原生以外层 NSView 的 frame/bounds 坐标变换缩放完整 WKWebView，保留内部 CSS 视口及应用 pageZoom。宿主按相同比例换算裁剪偏移，缺少能力时明确保留旧原尺寸滚动行为，不静默忽略缩放请求。旧 bounds/viewport 请求继续有效；没有 UA、screen 或第三方网页样式改写。

- 本轮修改前原生夹具失败：逻辑 1280×800、显示区域 640×400，实际整页转换到父视图仍为 1280×800，证明仍在裁切。日志 `/private/tmp/keepwork-browser-fit-before.log`。
- 原生专项 **2/2**：1280×800 整页转换后为 640×400，四边均在 visibleRect 内；原生 NSEvent 点击逻辑右下角按钮、聚焦输入并键入成功。2×应用缩放叠加 0.25×适配仍保持 1280×800、显示 640×400，原生点击命中正确。没有用 DOM click 替代缩放输入验收。旧视口、权限隔离、导航及销毁回归继续通过。日志 `/private/tmp/keepwork-browser-fit-native-input.log`。
- 百度实测 **2/2**：innerWidth/clientWidth=1280、innerHeight/clientHeight=800、documentWidth=1280，整页完整可见，搜索输入和提交按钮都位于视口内。原生页快照按已验证的 640×400 显示尺寸导出，截图 `/private/tmp/keepwork-native-baidu-fit.png` 已查看；日志 `/private/tmp/keepwork-browser-fit-baidu.log`。这是隔离原生视图和输入测试，不是用户当前桌面窗口的截图或真人鼠标验收。
- `pnpm --prefix apps/aichat-rust check` 最终通过 TypeScript、前端构建、Rust **118通过/1忽略/0失败**、Node **283通过/4平台跳过/0失败**，包含并行遥控器语音模块的测试。日志 `/private/tmp/keepwork-browser-fit-full-final.log`。`npm run check:shared` 和 `cargo build --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 也通过，日志 `/private/tmp/keepwork-browser-fit-{shared,build}.log`。

网页完整显示、四角截图像素、旧能力兼容及宿主消息回归见 AIChat `tests/README.md`。需要新桌面进程及更新后的网页源码；未发布安装包。

## 2026-11-12：固定视口与原生裁剪分离（0.2.68）

确认原生页面此前直接采用被宿主裁小的可见区域作为 WKWebView 尺寸，导致平板/桌面预设受到窗口、Console 和滚动画布影响。新增可选 `browserSurfaceViewportVersion: 1`：`bounds` 仍表示可见区域，`viewport` 独立给出完整 CSS 尺寸及裁剪偏移。原生裁剪容器限制绘制范围，内层网页保持完整布局尺寸；应用缩放同步 pageZoom，不伪造页面属性或改变网站内容。旧请求省略 viewport 时继续采用历史 bounds 语义；新网页对未声明能力的旧原生宿主禁用固定尺寸，普通浏览不受影响。

- 真实修改前原生回归失败：请求 768×1024、可见 600×400，网页实际得到 `{width:600,height:400}`。证据 `/private/tmp/keepwork-browser-viewport-before.log`；本轮修改前源码保存在临时文件中，不是历史发布版本验收。
- 原生专项 **2/2**：平板 768×1024、手机 390×844、桌面 1280×800 的页面实际 innerWidth/innerHeight 与媒体查询；裁剪/滚动偏移；2×应用缩放；响应式旧请求恢复；页面状态不因改尺寸丢失。原网页隔离、链接/历史和生命周期检查继续通过，日志 `/private/tmp/keepwork-browser-viewport-native.log`。
- `pnpm --prefix apps/aichat-rust check`：最终 TypeScript、前端构建、Rust **101/101**、Node **279通过/4平台跳过/0失败**，包含工作区并行新增模块。日志 `/private/tmp/keepwork-browser-viewport-full-final.log`。`npm run check:shared` 与 `cargo build --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 也通过，日志 `/private/tmp/keepwork-browser-viewport-{shared,build}.log`。
- 实际百度专项 **2/2**：innerWidth=768、innerHeight=1024，宽度媒体查询匹配；站点文档仍宽 1250（其 `#wrapper` CSS 设置 min-width:1250px），因此横向溢出不能视为视口未生效。其水平滚动条占 15px 时 clientHeight/visualViewport.height=1009，高度媒体查询不会等于包括滚动条的 innerHeight。没有改写百度样式、UA 或 screen 属性。日志 `/private/tmp/keepwork-browser-viewport-baidu.log`；截图 `/private/tmp/keepwork-native-baidu-viewport.png` 已查看。

AIChat 宿主、工具、能力降级与画布滚动回归见相邻源码 `tests/README.md`。本轮未发布安装包，需要加载新桌面进程和更新后的网页源码；Windows/Linux/Electron 不宣称支持此原生能力。

## 2026-11-12：小米遥控器 ATVV 与 Keepwork 云端听写（0.2.71）

本轮将遥控器输入改为 Rust 原生内置的蓝牙连接、ATVV 解码和输入控制；松手后把当前一段内存 PCM 发送到 Keepwork 云端 ASR，识别完成再粘贴到系统光标。设置窗口只保留可选设备 ID 和启动/停止，不再要求安装 Python、准备 venv 或下载本地模型。使用入口、联网要求和权限说明见 [README.md](README.md#小米遥控器语音输入)。默认关闭，不自动启动；不依赖网页或 MCP 版本，不向网页暴露音频、转写文字或任意键盘注入接口。

已执行的验证：

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建、Rust **120 通过 / 1 实连测试默认忽略**、Node **283 通过 / 4 平台跳过 / 0 失败**。日志 `/private/tmp/keepwork-native-remote-voice-check.log`。
- `cargo test --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --features dev-bins live_keepwork_speech_accepts_synthetic_silence_without_credentials -- --ignored --nocapture`：真实 Keepwork 服务 **1/1 通过**，完成 TLS、`ready`、生成的 0.5 秒静音 PCM 上传、`asr_end` 与 `done`。无凭据、真实麦克风、遥控器录音或剪贴板操作；不等同于真实人声准确率验证。日志 `/private/tmp/keepwork-remote-voice-cloud-live.log`。
- `node --test apps/aichat-rust/tests/remote-voice.test.cjs apps/aichat-rust/tests/remote-voice-native-input.test.cjs`：**5/5**，覆盖私有设置 ACL、无运行时/模型依赖、固定服务协议和 macOS fake AX 窗口/控件/选区检查。
- Windows x64、ARM64：真实 BLE、ATVV、ASR、原生输入模块及其测试的隔离集成 `cargo check --offline --tests --target <target>` 均通过，异步任务经 `tokio::spawn` 检查 `Send`；仅应用宿主状态方法使用 stub。临时夹具 `/private/tmp/keepwork-native-remote-voice-check`。未进行 Windows 可执行文件链接、打包或设备实测。
- `cargo build --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --bin Keepwork` 通过，已生成 macOS arm64 开发程序 `src-tauri/target/debug/Keepwork`，需重启新构建进程。四处版本同步 **0.2.71**，未发布安装包。构建日志 `/private/tmp/keepwork-native-remote-voice-build.log`。

以下为其余验收要求和边界；未将代码检查或夹具验证等同于完整真机链路通过。

- **免环境准备与失败边界**：在未安装 Python、没有本地语音模型的系统中直接启动；无“准备环境/模型”按钮、路径要求、安装脚本或后台下载。覆盖设备 ID 留空/指定、无 BLE 适配器、设备不可达、权限拒绝、重复启动和停止。错误有明确来源，不影响普通聊天或其他原生能力。
- **协议与音频夹具**：验证 ATVV 握手、控制消息、120 字节 ADPCM 帧、高 nibble 优先解码与已知 PCM 向量，覆盖通知分片、重复起止、空录音、超长录音、断连中止及重连。核对 `MIC_OPEN` 时机，避免“约 1.9 秒无声音频”旧问题；输出须为 16 kHz 单声道 signed PCM16 little-endian。
- **Keepwork ASR 契约**：使用固定 `wss://speechrtc.keepwork.com/speech`，`asr_format=pcm`、`asr_rate=16000`；等待 `ready` 后发送当前录音的二进制 PCM，结束发送 `{type:"asr_end"}`，仅在本轮 ASR 完成后使用识别文字。真实本地 WebSocket 夹具覆盖累计快照替换、空最终快照、服务错误、握手/完成超时、连接中断、未知附加字段及缺失可选 TTS 元信息；不发送 TTS 请求。线上验证范围仅为上方合成静音实连。
- **网络与重试**：录音松手前不上传。断网、服务拒绝或超时后显示识别失败，不自动重传音频、不回退本地模型、不输入部分结果。网络恢复后仅新录音可建立新请求；停止、退出和新会话令旧请求失效，迟到结果不得粘贴。
- **输入与生命周期**：在 Windows 上验证遥控器按键监听开启期间，遥控器和键盘 F5 的按下、重复和松开均被屏蔽，停止监听后前台应用能收到 F5。macOS 只拦截所选遥控器的 F5。在 Keepwork 自己的 Windows 聊天窗口内验证 F5 仍保留草稿。记录开始录音时的前台目标，识别完成前切换目标时仅复制文字、不自动粘贴；不按 Enter、不唤起主窗口。停止或退出时取消未完成录音/识别，不延迟粘贴、不重复输入。
- **忙时与固件恢复**：PTT 夹具验证识别忙时丢弃整段新录音，直到松键都不接收尾部、不发 `MIC_CLOSE`、不排队，上一段识别继续。损坏/超时需要 `MIC_CLOSE` 时结束本次连接并重建 GATT 订阅，避免固件 2671 关闭后 Notify 失效仍显示假就绪；该固件的实际恢复仍需实机验证。
- **权限与兼容**：macOS 覆盖首次蓝牙、辅助功能与输入监控的允许/拒绝/撤销；Windows 覆盖 BLE 不可用、访问被拒绝和更高权限应用拒绝粘贴。分别验证新旧 AIChat 网页、MCP 未运行或旧 MCP、离线网页下的原生入口；网页离线不影响入口，但云端识别仍需网络。普通聊天、网页麦克风、终端和文件操作保持可用。CEF/Linux 不宣称具备该输入能力。
- **隐私边界**：启动前明确提示录音将发送到 Keepwork 云端。确认录音按住期间仅在内存保存、松手后仅发送当前一段，不写入本地录音文件；音频与转写文字不进入 Rust 日志、网页或 MCP。粘贴/目标变化时仅预期文字进入系统剪贴板。

**待真实设备与服务验证**：Windows 与 macOS 分别连接 RC001/RC003，完成按住录音、松手后由真实 Keepwork 服务识别、中文及中英混输，并在 AIChat 输入框和外部编辑器中验证当前光标插入、焦点变化、停止、睡眠/唤醒、断连恢复及网络中断。还需验证实际权限提示归属、Windows 停止监听后实体 F5 的恢复、macOS 对语音键来源的区分，以及目标应用对粘贴的接受情况。协议与输入夹具通过不等于真实蓝牙到云端 ASR 端到端通过；本记录尚不宣称任一平台的完整真机链路已通过，也不代表已发布安装包。

## 2026-11-12：集成浏览器使用原生网页视图（0.2.67）

确认原集成浏览器对外部网址仍设置 `iframe.src`，且把 iframe 错误文档的 load 事件标为“页面已加载”。新增可选 `browserSurfaceVersion: 1`；macOS 桌面通过独立 WKWebView 在工具画布内浏览外站，不移除网站的 XFO/CSP。网页没有 Tauri 注册、IPC、应用初始化脚本，也不共享 AIChat 的 cookies/localStorage。宿主按工具实例管理不透明 ID、裁剪边界、遮挡、切页、关闭及迟到事件；工作区调试保留原协议。能力缺失的旧端继续可用，外站状态和日志明确显示未知。未改变 MCP 协议或要求客户端/服务端同步升级。

- `pnpm --prefix apps/aichat-rust check`：最终 TypeScript、前端构建、Rust **98/98**、Node **278通过/4平台跳过/0失败**，日志 `/private/tmp/keepwork-browser-surface-full-final.log`。Bridge 行为及原生输出边界定向复验 **2/2**，日志 `/private/tmp/keepwork-browser-surface-native-final.log`。
- `node --test apps/aichat-rust/tests/browser-surface-macos.test.cjs`：真实 WKWebView 覆盖 XFO DENY/CSP frame-ancestors none 页面渲染与原生像素快照、无桌面凭据/脚本、链接/历史、禁止本地协议、隐藏/恢复/关闭及主文档重置。仅监听本轮临时 loopback 服务；测试结束移除视图与临时文件。
- `AICHAT_BROWSER_SURFACE_LIVE=1 node --test apps/aichat-rust/tests/browser-surface-macos.test.cjs`：实际百度标题“百度一下，你就知道”、搜索框和无桌面 Bridge 检查通过。截图 `/private/tmp/keepwork-native-baidu.png` 已查看。当前百度 GET 未返回 XFO，未将它的具体白屏原因声称为已经确认的 XFO 拦截；已确认的是错误的 iframe 浏览路径与假成功状态。
- `npm run check:shared` 通过，日志 `/private/tmp/keepwork-browser-surface-shared.log`。AIChat 工具、宿主、兼容性、安全回归及版本见相邻源码 `tests/README.md`。

此项原生实现仅在 macOS Rust 桌面声明；Windows/Linux/Electron 不宣称已支持或实测。实时百度为隔离原生视图验证，宿主路由使用真实 AIChat 加夹具验证，不等于已在用户运行的桌面窗口中验收。需要新桌面原生进程和更新的 AIChat 源码同时加载；仅刷新旧桌面网页不会更新原生层。未发布安装包或修改现有共享服务。

## 2026-11-12：桌宠分身系统播音与隐藏主窗调度（0.2.64）

主窗口显式使用 `BackgroundThrottlingPolicy::Disabled`。macOS 14+ 的 WebKit 默认后台调度在隐藏窗口停止系统播音后，可能让下一次播音及 JS 回调停住；单变量原生对照复现，并确认禁用节流后恢复。保持主窗隐藏和焦点不变，不改媒体权限、宠物窗口或弹窗；较旧 macOS、Windows/Linux 的支持边界沿用 Tauri，此项不代表这些平台已实测。维持后台通话和终端的页面调度可能增加后台耗能。

相邻 AIChat 分身包 **1.0.26**：系统音色由页面持有浏览器 utterance，明确正常语速和中文音色/语言，兼容忽略 lang/voice 的旧 SDK；无需同步更新 MCP 或 SDK。结束回调前不重启 ASR；启动/播放超时、错误、挂断和旧回调均有边界，不重发分身任务。云端音色沿用原路径。

- `RUST_TEST_THREADS=1 pnpm --prefix apps/aichat-rust check`：TypeScript/前端构建、Rust **88/88**、Node **276通过/4平台跳过/0失败**；日志 `/private/tmp/pet-silent-native-check.log`。
- `npm run check:shared`：通过；日志 `/private/tmp/pet-silent-shared-check.log`。
- 持久原生回归 `scripts/wk-persona-playback.swift`：实际加载 AIChat `persona_voice.js` 与 `desktop_pet_audio.js`，非持久 WKWebView、无麦克风/账号/网络；隐藏主窗完成三轮中文播音、播报中停止和立即新播。最终 **PASS**，旧 promise **1ms** 释放，新播 **2598ms** 完整结束，SDK 调用为零；日志 `/private/tmp/wk-persona-playback-repo-fixed.log`。仅改后台调度为默认策略的对照会在停止后新播超时；增加250ms等待无效，没有在产品里加入等待或自动重播。

复跑原生回归（macOS 14+，源码目录通过环境变量传入）：

```sh
xcrun swiftc -parse-as-library -module-cache-path /tmp/wk-persona-module-cache apps/aichat-rust/scripts/wk-persona-playback.swift -o /tmp/wk-persona-playback -framework Cocoa -framework WebKit
PERSONA_MODULE_SOURCE_ROOT=/path/to/AIChat /tmp/wk-persona-playback
```

设置 `PERSONA_DISABLE_THROTTLING=0` 运行默认调度对照；低于 macOS 14 退出77。该验证证明真实 OS 播音事件和完整持续时间，不代表已做真人耳听或线上版本组合验收。未发布安装包。

## 2026-11-12：宠物分身后台通话与语音播放速率（0.2.63）

新增可选 `petVoiceAudioVersion: 1`，仅网页与宿主双方协商、分身目标且使用云端识别时启用。由可见宠物在一次原生点击签发的文档/context绑定租约内采集，主窗口保持原可见性、最小化状态和焦点。一次通话持续持有采集，每轮 ASR 只在 ready 后订阅 PCM；静音、思考、播报期间 ACK 后丢弃音频，不上传或留到下一轮。挂断（含权限等待中）、隐藏、账号/目标/引擎变化、原生停止或错误释放整个采集；旧端与不支持的目标/引擎保留既有路径。不修改 MCP 或分身消息请求契约。

相邻 SDK 修复在 `keepworksdk` **1.0.9**：使用 `/speech` 的 `ready.tts` 实际格式/采样率播放，保留请求默认值及旧服务缺字段行为，重连清空协商状态。真实历史源码隔离夹具复现 16000 个 16kHz PCM 样本仅播放 0.667 秒，修复后为 1 秒；不调整语速参数。

- AIChat 相关 Node **95/95**；Chrome **11/11**（后台通话、两轮/静音/播报、旧听写与旧端分身语音）。本轮修改前 `persona_voice.js` 注入同一浏览器回归时，因主页面创建采集 AudioContext（1 而非 0）失败。日志 `/private/tmp/pet-call-node-complete-20261112.log`、`/private/tmp/pet-call-browser-{before,fixed}-20261112.log`。
- SDK 新增音频格式/时长回归、原语音协议、缓存测试及类型检查通过；覆盖 16/24/48kHz、48kHz硬件上下文、突发分块顺序、共享 ASR/TTS、重连和有界音频错误。新回归命令 `node test/runSpeechAudioFormatTests.mjs`，根复验日志 `/private/tmp/pet-call-sdk-format-root-20261112.log`。
- `RUST_TEST_THREADS=1 pnpm --prefix apps/aichat-rust check`：TypeScript/前端构建、Rust **88/88**、Node **276通过/4平台跳过/0失败**。日志 `/private/tmp/pet-call-rust-check-serial-20261112.log`。初次默认沙箱阻止20个本机端口夹具；允许loopback后的并发检查有1条既有 dev_server 端口池冲突（87/88），改为串行测试后完整通过，未修改该用例或运行时。
- `npm run check:shared`：通过；日志 `/private/tmp/pet-call-shared-check-20261112.log`。AIChat 源语法、JSON、91包/3配置清单与 diff 检查通过。基础包 **1.0.50**；分身包本切片 **1.0.17**，并行产品修改已继续升至 **1.0.18**。

上述浏览器与音频测试使用隔离宿主/SDK/MCP/合成 PCM，不等同原生隐藏窗口、真人麦克风、线上语音服务或已发布版本配对验证。临时测试服务已关闭。需要新的桌面原生进程及网页/SDK 源码加载后生效；未发布安装包或线上 SDK。

## 2026-11-12：集成浏览器导航保留在预览内（0.2.62）

修复 macOS 的 Wry URL 导航回调无法区分主框架和子框架、把预览网址交给系统浏览器的问题。主 WKWebView 的原生 delegate 代理仅处理真实子框架的普通导航，允许无 URL 凭据的 HTTP(S) 和初始 `about:blank`；主窗口、弹窗、下载及其它事件继续交给原 delegate。CEF 兼容宿主也按真实框架标识允许普通 HTTP(S) 预览。桌面 Bridge、媒体授权、敏感链接外传过滤和浏览器嵌入限制不变，Web/MCP 无协议或同步升级要求。

- `pnpm --prefix apps/aichat-rust check`：TypeScript、前端构建通过，Rust **87/87**，Node **276 通过、4 个平台用例跳过、0 失败**。完整检查需允许测试监听 loopback；默认沙箱禁止监听时的端口夹具失败不能视为代码回归。最终日志 `/private/tmp/keepwork-preview-navigation-check.log`。
- `node --test apps/aichat-rust/tests/navigation-macos.test.cjs`：真实 WKWebView **1/1**。同一隔离夹具先不安装代理，复现跨源 iframe 被原 delegate 拒绝；安装生产代理后，`localhost` 子框架经 302 成功渲染并向父页回传消息，原外链分支调用为零。随后顶层跳转仍被原 delegate 拒绝，加载完成事件转发和拒绝后的重载正常。只使用非持久 WebKit 数据与本地 HTTP 服务，未请求百度、未打开 Chrome。
- `clang++ -std=c++17 apps/aichat-rust/windows/cef-host/navigation_policy_test.cpp -o /private/tmp/keepwork-cef-navigation-test`，再运行该二进制：**通过**。覆盖百度 HTTPS、本地 HTTP、跨域跳转、顶层/登录弹窗限制、URL 凭据和非 HTTP(S) 边界。
- `npm run check:shared`：通过；日志 `/private/tmp/keepwork-preview-navigation-shared.log`。

已同步四处版本至 **0.2.62**。本次修复需要加载新的桌面原生进程，仅刷新网页不能更新已运行的旧桌面壳。未发布安装包；Windows 仅验证 CEF 策略夹具，未进行 Windows 实机测试；Linux WebKitGTK 未加入本轮原生适配。`blob:`/`data:` 预览仍沿用既有拒绝行为。

## 2026-11-12：超长源码按职责拆分（0.2.59）

`lib.rs` 从 3240 行降至 31 行，保留公开模块与 API 重导出；窗口装配、状态、IPC、发送者验证、菜单托盘和平台操作移入 `app/`。`app/pet_audio_host.rs` 独立承担文档绑定的录音 IPC、私有音频投递与采集生命周期，消除主窗口与宠物窗口的循环依赖；11 个实现模块的显式同级依赖检查通过。`runtime.rs` 从 2124 行降至 769 行，保留进程监管，清单验证、归档、更新暂存和测试拆入 `runtime/`。原有公开 API、29 条命令的注册顺序及安全验证保持不变。

仓库维护源码复查后均不超过 2000 行（不计锁文件、文档、构建产物和第三方依赖）。新增架构检查约束本应用 `src/` 与 `src-tauri/src/` 的源码行数；模块职责见 README。

- `pnpm --prefix apps/aichat-rust check`：TypeScript 与前端构建通过，Rust **85/85**，Node **257 通过、4 个平台用例跳过、0 失败**。日志 `/private/tmp/keepwork-refactor-check.log`。
- 录音模块拆分后的首轮完整检查遇到既有代理夹具的 `UnexpectedMessage`；保持夹具和生产代码不变，单项隔离 **1/1** 与完整复跑均通过。保留失败日志 `/private/tmp/keepwork-refactor-check-proxy-failure.log` 和隔离复验日志 `/private/tmp/keepwork-refactor-proxy-test.log`。
- `pnpm --prefix apps/aichat-rust smoke`：五个 Rust 冒烟套件全部通过。日志 `/private/tmp/keepwork-refactor-smoke.log`。
- 本轮 Rust 模块定向 `rustfmt` 检查通过，日志 `/private/tmp/keepwork-refactor-fmt.log`；`npm run check:shared` 通过，日志 `/private/tmp/keepwork-decoupling-shared-check.log`。

已同步四处版本至 0.2.59。本轮为结构重构，未执行原生交互窗口或真实麦克风验收，未发布安装包。

## 2026-11-12：宠物原生右键菜单（0.2.58）

定位到renderer已发出 `menu` 请求，但原生分派缺少该分支，静默返回snapshot。现在为受验证的pet窗口构造真实原生菜单并注册一次选择事件处理：六档大小、跟随AIChat/抱抱龙、固定哈奇换宠链接、打开桌面、隐藏和完全退出确认。选择项只接受固定ID，当前偏好显示勾选，复用持久偏好和现有退出nonce。菜单打开/取消保留草稿及语音状态；隐藏/打开沿用语音清理，退出必须进入确认气泡。

macOS Control点按和右键不会进入左键拖动/展开路径；菜单显示失败捕获为宠物错误和徽标提示，只有再次右键才重试。原生菜单跟踪期间保持交互，结束后按实际光标恢复命中检测，不长期拦截透明桌面区域。本地操作不要求登录、网络、AIChat新页面或MCP更新。

- `node --test apps/aichat-rust/tests/pet-renderer.test.cjs`：**43/43**，包括四个新增右键场景及所有原有点击/拖动/语音回归。实际本轮修改前源码 `/private/tmp/pet-context-menu-before.ts` 对照新增四项有三项失败，复现Control点按拖动、事件传播与未捕获菜单拒绝。日志 `/private/tmp/pet-context-menu-renderer-qa-{before-proof,final}.log`。
- Rust `pet_menu::tests`：**3/3**，覆盖所有本地选项/六档缩放与外观勾选、离线标题、固定ID白名单与退出只请求确认、菜单跟踪状态释放。Tauri本地源码已确认未设置窗口菜单也会分发popup选择事件。
- `pnpm --prefix apps/aichat-rust check`：TypeScript/前端构建、Rust **85/85**、Node **256通过、4个平台用例跳过**；`npm run check:shared`通过。日志 `/private/tmp/pet-context-menu-final-check.log` 和 `/private/tmp/pet-context-menu-shared-check.log`。首轮既有loopback代理健康用例出现一次UnexpectedMessage；单项隔离复验通过后完整复跑。菜单修复未修改该用例或运行时实现。

已同步四处版本至0.2.58。未执行用户桌面的真实鼠标右键、Esc/外点关闭、跨屏子菜单及Windows/Linux实机验收；自动化事件、菜单规格和源码检查不替代这些结论。未发布安装包。

## 2026-11-12：宠物云端听写保持主窗口隐藏（0.2.57）

新增可选 `petDictationAudioVersion: 1`。可见宠物在原生一次性 lease 内采集16kHz单声道PCM，隐藏主页面继续使用原 SDK ASR、设置及草稿。lease 绑定受验证的宠物点击、context 与主文档 UUID；音频仅私有投递给该主文档，不能进入全局事件广播。claim/ready/active 确认、有序分块、累计ACK、16块未确认上限及2秒/10秒watchdog保证失联后停止。停止点击原生撤销lease并直接确认，避免后续toggle重新开始。停止、隐藏、打开主窗口、导航/销毁、账号或目标变化释放采集；迟到权限和旧数据不能重新启动。采集模块还保持跨回调的连续重采样相位。

旧宿主/页面未协商该能力时保留现有行为；仅云端听写启用，不切换用户引擎。通话与课堂录音维持原路径；首次系统麦克风授权仍会正常显示，新路径失败不会弹主窗口。无需更新MCP服务。

- `pnpm --prefix apps/aichat-rust check`：最终源码TypeScript/前端构建通过，Rust **82/82**，Node **252通过、4个现有平台用例跳过**。包含9项lease测试、16项capture测试及39项宠物拖动/renderer回归。日志 `/private/tmp/pet-audio-native-final-check.log`。
- `npm run check:shared`：共享类型、布局及AIChat runtime副本检查通过。日志 `/private/tmp/pet-audio-shared-check.log`。
- AIChat基础包 **1.0.41**、official-personas **1.0.10**：Node定向 **97/97**，Chrome新链路 **8/8**、旧宠物及普通主聊天 **6/6**。真实修改前recognition源码对照因主页面创建AudioContext而失败；修复后主页面麦克风/AudioContext/focus计数均0。浏览器使用隔离host/SDK/PCM夹具，不等同原生隐藏窗口实测。日志和命令见AIChat `tests/README.md`。
- `scripts/wk-pet-capture.swift` 编译通过。真实WKWebView确认 `tauri://localhost/pet.html` 为安全上下文且mediaDevices可用、mainVisible=false。当前系统锁屏且不在console，脚本明确退出 **77/BLOCKED**，没有将可见宠物非零PCM和原生停止清理计为通过。日志 `/private/tmp/pet-audio-wk-packaged.log`。解锁后按README中的独立命令复跑；保留WebKit焦点保护，仅用模拟麦克风，不加载账号或云服务。

只读检查确认当前3001的Keepwork进程映射本轮二进制（inode匹配，并含文档绑定的音频桥接）；前端开发页面使用当前模块。真实用户麦克风、线上ASR、解锁后原生宠物采集和Windows/Linux尚待实机验证。未发布安装包，未改动共享MCP运行方式。

## 2026-11-12：跨屏拖动、原生画布与异步轮次（0.2.56）

定位到三个缺口：macOS 先定位再调整尺寸会保持旧底边，令画布顶边偏移；所谓全局跟踪仍依赖网页 rAF 发起调用，切屏暂停渲染时无法持续移动；旧轮拖动的异步响应和结束请求可能干扰新一轮。画布在调用成功前被记为已同步，还会使一次失败后的重试失效。

新增 `pet_canvas.rs`，macOS 主线程一次 `setFrame:display:` 设置完整逻辑范围，成功后才确认同步；原生 16ms 采样负责超过 4px 阈值后的移动和松手最终采样。新增宿主返回可选 `nativeDragTracking`、`dragId`、`dragMoved`，匹配的新 renderer 使用原生广播，旧宿主保留轮询。原生物理按钮仍按下时拒绝合成 pointerup 的结束请求，前端等待确认后区分拖动和单击。旧轮请求/响应不能结束新轮；静止帧不重复广播，屏幕空隙按最近矩形边界选屏，等距保持当前屏。

- 原生：`node apps/aichat-rust/scripts/pet-canvas-native-smoke.cjs` 在实际内屏 `(0,0,1710,1107)/2×` 与上屏 `(-458,-1080,1920,1080)/1×` 间完成 8 次切换，位置、尺寸、归属屏及缩放均准确匹配，退出 0。隔离空白窗口始终隐藏；不操作用户窗口、鼠标、账号或 MCP。旧顺序 `--baseline` 在第一轮上屏时实际 y 为 `-1053` 而目标为 `-1080`，按预期退出 1。日志 `/private/tmp/pet-canvas-native-{baseline,fixed}.log`。
- Rust 控制器覆盖阈值、松手标记、旧轮所有权、空隙选屏、目标屏保存和失败后重试；renderer 覆盖旧轮迟到结果、合成松手、无 DOM move 的原生拖动、原生结束广播、旧宿主降级及单击/双击行为。真实修改前 renderer 快照通过新增回归注入，旧实现按预期失败。日志 `/private/tmp/pet-cross-monitor-renderer-{baseline,fixed}.log`。
- 完整检查：`pnpm --prefix apps/aichat-rust check` 通过 TypeScript、前端构建、Rust **73/73**、Node **236 通过/4 平台跳过/0 失败**（其中 renderer **39/39**）；`npm run check:shared` 也通过。结果及日志见 `/private/tmp/pet-cross-screen-full-check.log`、`/private/tmp/pet-cross-screen-shared-check.log`。首次完整检查仅一条旧源码正则不接受新增可选参数，更新为允许附加字段后复验通过，未放宽行为回归。另对原生异步释放下的双击补测，修复前实际快照有 1/3 用例漏掉合法双击，修复后通过；迟到确认只提供相邻点击事实，不能修改新轮位置或切换其面板。

本轮未自动执行真人跨屏鼠标拖动；显示器拔除、运行中重排、Windows/Linux 与所有屏幕布局的实机验收尚未覆盖。原生几何与隔离事件测试不能替代这些结论。保持单屏固定画布，不修改聊天、草稿、语音、截图权限、MCP 引擎或所有权规则；未发布安装包。

## 2026-11-12：宠物语音启动与隐藏主页面（0.2.55）

实际 macOS WebKit 日志显示，点击宠物语音后主页面仍为 hidden，AudioContext 已运行，但 AudioCapture 始终为 0。WebKit 的 `getUserMediaRequiresFocus` 分支会在页面可见后才开始麦克风请求，因此只恢复 AudioContext 无法解除这层等待。

原生转发现在先验证原 context/readiness，仅对开始新的听写、通话或课堂录音显示、取消最小化并聚焦主窗口，然后以原请求 ID 转发一次。宠物和草稿保留；停止、静音、重复开始及普通文字操作不抢焦点。显示失败清理 pending 并返回可操作错误，不批准系统权限，也不修改 WebKit 的可见性保护。

- `pnpm --prefix apps/aichat-rust check`：TypeScript 与前端构建通过，Rust **71/71**，Node **218 通过、4 个平台用例跳过**。首次沙箱运行有 20 个本机端口测试被阻止；允许隔离 loopback 测试后完整复跑通过。日志 `/private/tmp/aichat-native-voice-check.log`。
- `npm run check:shared`：共享类型、应用布局及 AIChat runtime 副本检查通过。日志 `/private/tmp/aichat-native-voice-shared-check.log`。
- `scripts/wk-capture-visibility.swift`：真实系统 WKWebView **2/2、退出码 0**。隐藏主窗口时请求 pending 且无 PCM；显示后获取模拟音轨并输出非零 PCM；透明整屏宠物窗口覆盖时主页面仍 visible，采集正常；最终音轨 ended、上下文 closed。使用非持久数据与隔离配置的 WebKit 测试麦克风，保留焦点保护，不访问真实麦克风、账号或云 ASR。日志 `/private/tmp/aichat-wk-capture-visibility.log`。

本机开发监听器已自动重建并重启；只读检查确认当前 `3001` 的 Keepwork 进程映射到包含新窗口处理的二进制，映射 inode 与构建文件相同。它的行为需原生版本生效，单独刷新旧客户端网页不足以加载本修复。真实用户麦克风到线上转写仍待用户录音验证；未发布安装包，未改动运行中的 MCP 引擎。

## 1. 自动化验证套件

1. **TypeScript 类型检查与多页面构建**：
   - `pnpm --dir apps/aichat-rust typecheck`
   - `pnpm --dir apps/aichat-rust build`
2. **Rust 单元测试（覆盖全部 14 个核心模块）**：
   - `cargo test --manifest-path apps/aichat-rust/src-tauri/Cargo.toml --features dev-bins`
3. **Rust 端到端冒烟测试二进制（`pnpm --dir apps/aichat-rust smoke`）**：
   - `desktop-smoke`：校验受信任入口、子框架拦截、本地文件夹授权与读写、默认 `MyBrain` 目录、媒体/剪贴板权限记忆、Git 检测、开机自启、桌面身份记录、本地源码 Loopback 服务器、单实例锁、菜单载荷与顶栏注入脚本。
   - `runtime-smoke`：校验 Keepwork MCP 运行时监管、远端更新清单校验、ZIP 下载与 SHA-256 校验、纯 Rust 解压、`runtime.json` 校验、暂存（Staged）与激活（Promote）。
   - `pty-smoke`：校验真实 PTY 终端创建、命令执行、游标增量读取、尺寸调整、中断与关闭。
   - `pet-smoke`：校验桌面宠物状态净化、缩放与边界钳制、完全退出分身确认流程及主屏截图权限 TCP 桥接握手。
   - `updates-smoke`：校验桌面客户端自动更新检查、后台下载、SHA-256 校验、`update-metadata.json` 持久化、离线缓存回退（`stale: true`）与安装包准备。
4. **Node 架构、契约与打包配置测试**：
   - `pnpm --dir apps/aichat-rust test`
5. **仓库级共享边界检查**：
   - `npm run check:shared`

## 2. 发布产物校验项

- **自带 MCP 运行时**：
  - `npm run stage --prefix apps/mcp-runtime -- --platform darwin --arch arm64/x64`（Windows 用 `win32`/`x64`）产出 `apps/mcp-runtime/staging/<platform>-<arch>`。
  - `pnpm bundle:mcp -- --require --target <tauri target>` 校验 product、平台、架构、版本、40 位源码 Commit、node 与入口文件及陈旧状态后复制到 `src-tauri/resources/mcp-runtime/<arch>/`。
  - 安装包内确认 `Contents/Resources/resources/mcp-runtime/arm64/runtime.json` 与 `.../x64/runtime.json`（Windows 为 `<安装目录>/resources/mcp-runtime/x64/runtime.json`）存在。
  - 重新 stage 后必须重新打包；`make:mac` / `make:win:x64` 的 `--require` 会在缺运行时或运行时陈旧时中止发布。
- **macOS Universal**：
  - `hdiutil verify` 校验 DMG 镜像完整性。
  - `defaults read <Keepwork.app>/Contents/Info.plist CFBundleShortVersionString` 核对版本号。
  - `lipo -archs <Keepwork.app>/Contents/MacOS/Keepwork` 确认同时包含 `x86_64` 与 `arm64`。
- **Windows x64 / ARM64**：
  - 核对 `x86_64-pc-windows-msvc` 与 `aarch64-pc-windows-msvc` 目标配置及 NSIS 安装包生成。

## 3. 宠物失焦后点击与透明区域穿透（0.2.20）

**本轮状态**：原生命中 geometry 与前端 renderer 自动化检查已通过，覆盖可见区域上报、透明空隙排除、布局/缩放更新、epoch 变化后重新上报，以及按下/释放手势。相关套件为 Rust 单元测试和 `node --test apps/aichat-rust/tests/pet-renderer.test.cjs`。以下真人原生窗口交互、首次点击激活和混合 DPI 多屏场景仍待验证；自动化通过不代表这些场景已经实测。

执行时使用当前构建，记录系统版本、显示器排列及各屏缩放、宠物缩放。准备另一个可输入文字、可点击按钮的应用；宠物保持可见，聊天输入测试使用已经就绪的会话。

1. **失焦后的首次点击宠物**：切到另一个应用并确认其已获得焦点，再将光标移到宠物上，单击一次。预期这一次点击即可展开面板，不穿透到底层，也不需要先在宠物上移动鼠标或补点一次。收起后重复，并覆盖快速移入后点击。
2. **失焦后的首次点击输入框**：展开面板，输入一段草稿；切到另一个应用，再直接单击宠物输入框并输入文字。预期首次点击即可定位光标、继续编辑，原草稿保留，文字不会进入底层应用。重复检查面板按钮与可见回复泡、退出泡/权限泡中的按钮；确认类测试使用取消操作结束。
3. **透明画布与控件间空隙**：在宠物、面板和回复泡以外的透明区域，以及 `stack` 中两个可见区块之间的空隙，单击底层应用的按钮或输入框。预期底层应用立即收到点击，宠物不响应。收起面板、关闭泡后，检查原控件所在区域已恢复穿透；拖拽释放后也应立即可点击透明区域，无整屏拦截宽限。
4. **悬停不抢焦点**：在底层应用输入框中输入文字，把光标移入宠物、面板或回复泡但不点击，再继续键入。预期焦点仍在底层应用，主窗口不会被唤出或前置。收起面板并关闭回复泡后，点击宠物上方原录音和语音按钮的位置，确认底层应用收到点击。展开面板后，点击聊天输入框应能正常编辑。
5. **缩放与布局变化**：分别使用 `0.5×`、`1×`、`2×`、`4×`，展开/收起面板，并让回复泡高度变化；将宠物移到屏幕上方和下方，使面板重新布局。预期可见控件的首次点击持续有效，旧位置不残留不可穿透区域，隐藏控件与容器空隙不会挡住底层。隐藏再显示宠物后重复首次点击。
6. **跨屏拖动与混合 DPI（待真人验证）**：在缩放比例不同、包含左侧或上方负坐标布局的两块显示器之间拖动宠物，覆盖缓慢跨界和跨界后立即松手。预期宠物随光标落在正确屏幕，保持单屏画布，无拖影或残留命中区；松手后单击宠物、输入框和透明空隙分别正常。保留现有 4px 点击/拖动阈值，复查单击、双击打开主窗口和右键菜单。

任何失败需记录所在屏幕、缩放、触发前是否失焦，以及首次点击落入宠物还是底层；不可用 geometry 或 renderer 测试结果替代原生窗口复现结论。
