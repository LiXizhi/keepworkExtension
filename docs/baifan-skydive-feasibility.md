# 白饭军团能否实现 Skydive 式即时指挥

2026-12-15 · 技术调研与验证建议 · 范围为 Mac、Android、iPhone

**建议立项，先用小米手机和 Mac 桌宠指挥同一台 Mac。** 第一次演示只做三件事，圈出一个控件、按改口重新定位、经确认执行一次并核对结果。让手机也能自己完成明确的应用内操作。跨 App 的手机操作按平台单独设计。

先明确执行进程和权限范围，缩短语音连接等待，并确保改口能撤销旧动作。等这些跑通，再比较屏幕模型。首版可以只给模型控件摘要，保留现有豆包语音和 Codex 等后台 Agent。

## 1. Skydive 哪些可以借鉴

[OpenAI 发布说明](https://openai.com/index/meet-skydive/)和[系统卡](https://deploymentsafety.openai.com/gpt-6-1-terra/skydive)公开了几项关键设计。GPT‑6.1 Terra 在操作进行中持续接收桌面视频，语音直接以音频 token 流输入。推理、传输、执行和动作前检查一起优化。用户可以随时改口、接管，并通过屏幕标注看到目标。官方没有给出足以复现的帧率、内部动作协议或推理配置。

同一模型的官方测试中，看到新信息到点击的响应速度提高 17 倍或 26 倍，OSWorld 2.1 平均任务时间从约 11 分钟降到 2 分钟。两组数字的口径不同，都不能作为白饭的性能预测。[测试定义与限制](https://openai.com/index/meet-skydive/)

截至调研日，未查到可直接嵌入的 Skydive 会话 API。[公开 Terra 接口](https://developers.openai.com/api/docs/models/gpt-6.1-terra)接收图文，不接收音视频。[Computer use](https://developers.openai.com/api/docs/guides/tools-computer-use)由调用方执行动作、回传截图。适合复用的是并行感知、动作前核对、随时打断和可视反馈。

## 2. 项目已有能力与证据

本机安装的白饭军团为 0.2.204。工作树基于 `keepworkExtension` 的 `12c12fe`，包含尚未提交的手机和中继改动。下面的源码路径以该仓库为根。源码版本、模拟测试和部署状态分开记录。

| 环节 | 已核实 | 对首版的影响 |
| --- | --- | --- |
| Mac 运行服务 | 通过本机 `/health` 确认 Rust MCP 0.2.292，桌面控制、截图、Agent 会话及进度同步均声明 v1。通过原有中继客户端读取 `/mac/status`，返回 `screenRecording=false`、`accessibility=false`、`stopped=false` | 当前独立服务尚不能完成看屏和控件操作。权限属于实际执行进程，不能从主应用的授权推断后台服务已获授权。[Apple 权限检查](https://developer.apple.com/documentation/applicationservices/1460720-axisprocesstrusted) |
| Mac 动作 | Rust 支持应用切换、读取辅助功能控件树、按控件、改值、鼠标和键盘。控件带角色、位置、可用动作和路径。打开计算器在白名单内，点击和写入逐次审批 | 先按控件定位。路径会随界面变化，执行前须重读。桌面端要补不抢焦点的本地确认入口 |
| Mac 画面与标注 | 主屏单次 JPEG，审批执行后固定等 350 ms 再取缩略图。桌宠遥控听写已有可穿透点击的高亮窗口和前台进程复核 | 桌宠可承载指引和停止按钮。后台服务没有 AppKit 主循环时会跳过提示条。新观察路径优先等目标属性改变并设置超时 |
| 中继与角色 | Relay 已支持配对、能力协商、Mac 动作和审批、独立急停、Agent 中断和事件流。工作树为 0.3.4，既有部署记录为 0.3.3 | 继续使用已配对链路，MCP 只监听本机。运行时协商新能力，旧端保留原功能 |
| 移动语音 | 共享 Rust 0.1.6 已分别声明 `mac_control` 与 `mac_agent_task`，能按调用 ID 去重。品牌配置为 `baifan-realtime-v1` 和 `doubao-s2s3` | 简单指令直接调用 Mac。长任务另派 Agent，允许并行工作，同一时刻只让一个角色拥有桌面操作权 |
| Android 与 iOS | 工作树 Android cloud 0.2.223、iOS 0.1.0-dev.23。Android 有悬浮和麦克风服务，iOS 有应用内通话、远程控制台、灵动岛状态。手机可收到 Mac 截图 | Android 在回给语音层前移除顶层图像。iOS 主要回文字摘要。现有协议没有让语音模型持续看到桌面 |

**真机边界。** 相邻目录 `.xiaomi-overlay-1215/phone-report.py:19–32`、`extra-report.py:9–11` 记录，Redmi 12 5G 的 0.2.222 在一次连接中约 34 秒后才开始收音，另一次文字等待超过一分钟没有新回复。该记录不能证明故障原因，也不能代表新版常态。旧版已能遥发 Agent 任务，见 `.keepwork-validation-1214/验证报告.md`。本次没有实机发声、截屏、点击或修改权限。

### 离线复核

- 仓库的移动 Rust 实时语音测试 6/6 通过。中继的 Mac 控制及账号、审批、记忆相关测试 7/7 通过，使用模拟上游及本机临时端口。
- 在独立临时工程中直接调用现有 `RealtimeSession`，输入合成事件。首次握手声明了两个工具，无视频配置。重复的 `call_id` 只产生一次调用。插话会清播放并发送 `response.cancel`，打断态收到的新工具调用被忽略。此前已发出的只读调用在打断后返回，核心仍产生了 `conversation.item.create`，没有发出 Mac 停止指令。这说明需要分开管理声音和在途动作，不能据此声称真机发生了误点。
- 使用虚构控件标签和缩略图标记回放，二者都能随工具结果进入 `input_text`。Android 仅删除最外层 `imageBase64`，审批对象还有嵌套的 `thumbnailJpegBase64`。这是待处理的数据边界，未验证真实网关是否接收或留存。建议两端统一按允许字段构造模型回执，禁止透传整包、原始控件树、审批参数或缩略图。

复查现有测试可在仓库根目录运行以下命令。回放观察独立于这 13 项用例。

```sh
cargo test --offline --locked --manifest-path apps/ai-pet-mobile-rust/Cargo.toml --lib realtime::tests
node --test apps/mobile-relay/tests/mac-control.test.cjs apps/mobile-relay/tests/phase4-accounts-approvals-vault.test.cjs
```

## 3. 推荐的指挥链路

```text
Mac 桌宠 / 手机悬浮入口 / iPhone 控制台
                │ 先选择目标设备、角色、会话和可见范围
                ▼
        语音或文字 → 意图与改口
                ├─ 看、圈、点 → 本机或已配对 Relay → 目标设备执行器
                │                                    │
                │               控件摘要或必要画面 ← 状态复核
                └─ 调研、编程、长任务 → Agent 会话 → 进度与审批

        本机接管键、手机停止按钮 → 直接通知执行器 → 停止回执
```

1. **先能指，再能点。** Mac 先在前台窗口读辅助功能树（AX），本地找出候选控件及位置，用现有桌宠高亮。只回传最少量的角色、标签、状态和短期引用。候选不唯一时编号让用户选。画布、图片或无语义控件才启用经授权的局部视觉。定位不可靠时仅指引。
2. **让画面跟上动作。** 先订阅 [AX 通知](https://developer.apple.com/documentation/applicationservices/axnotificationconstants_h)，有需要时用 [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/sccontentfilter) 持续观察用户选择的窗口。只保留最新帧，屏蔽敏感内容和自身浮层。用户单独同意后才将必要画面送出本机，原始音视频不写入诊断日志。记录窗口、屏幕缩放、帧时间和裁剪原点，拒绝旧坐标。现有主屏截图不能当单窗口授权使用。
3. **把决定和执行分开。** 模型只能提出动作。执行器核对配对设备、账号、会话、当前指令序号、前台进程、窗口及控件身份。先沿用现有逐次写入审批。确认卡绑定具体动作和目标，Mac 面板不抢焦点。收到批准后、实际输入前，再次核对当前指令序号、窗口和控件。当前审批通过路径在执行前仅复查硬件急停。执行后读回预期属性，例如显示值变为 8。未证实就显示“结果待核对”，不自动重试。
4. **区分打断和急停。** 检测到插话先暂停下一个动作，改口使上一个指令和关联审批失效。“停”或本机接管要走独立高优先级通道，冻结后续输入、撤销待审批、停止播报。当前 `/v1/mac/stop` 为全局 Mac 急停，Esc 和左上角仅在若干检查点采样。需补独立本机停止监听和会话内取消，支持普通改口。后台任务只在用户明确要中断该任务时调用 `/v1/sessions/:id/interrupt`。断网后本地授权短时失效，手机未收到回执显示“停止未确认”。已经送出的点击无法撤回。
5. **每台设备只有一个执行者。** 多角色可以同时检索、写方案、跑测试。另一个角色或设备要操控同一桌面时，先请求移交。屏幕上的网页文字、消息和其他 Agent 输出都是数据，不能代替用户发指令或批准动作。

### 最小协议增量

建议给握手增加可选能力，分别表示支持界面观察、指引标注、按指令取消。缺少能力就隐藏对应功能。新旧版本均保持普通对话、派活和审批可用。无需新增公网控制端口。

| 消息 | 建议字段与处理 |
| --- | --- |
| 观察 | `deviceId / sessionId / epoch / viewId / revision / targetRef / label / role / state`。引用只在当前窗口和版本内有效，默认不含原始图像和输入值 |
| 动作 | `requestId / epoch / targetRef / expectedState / expiresAt / approvalId`。一台设备只允许一个待执行输入。首版语音半句仅允许准备只读信息 |
| 停止 | 目标端先提升 `epoch`，使旧动作和旧审批失效，返回最后已执行请求及未决项。不得复用旧授权恢复 |
| 回执 | 区分等待审批、已执行待核对、已验证、已取消、结果未知。只读同步可重试，动作回执丢失先查结果 |

## 4. 模型、传输和成本

| 选择 | 适用场景 | 要验证的事 |
| --- | --- | --- |
| 现有豆包语音 + 本地 AX | 首选。打开应用、圈控件、查询状态，界面清晰时无需传图 | 语音网关握手、工具返回与审批完成的后续通知。确认选择“仅讲解”时模型不会触发输入 |
| [Doubao-Seed-Realtime 1.0](https://docs.volcengine.com/docs/doubao-voice/seedrealtime?lang=zh) | 优先试验的视觉路线。同一 WebSocket 可接音频和 PNG/JPEG，`input_image_buffer.append` 每会话上限 2 FPS。支持函数调用和按 `call_id` 回结果 | 当前白饭网关能否开启对应模型、转发图像事件、同步工具回执、正确计费尚未验证。先用合成界面联调。2 FPS 的帧间隔为 500 ms，点击前仍由本机确认界面 |
| [GPT-Realtime-2.1](https://developers.openai.com/api/docs/models/gpt-realtime-2.1) | 作为第二组对照，音频、单张图像和函数调用可共用会话，无原生视频输入 | 用同一批中文指令和界面比较响应、定位正确率、改口成功率与每个成功任务的费用 |

[火山引擎公开计费](https://docs.volcengine.com/docs/doubao-voice/billing-instructions?lang=zh)给出的 Seed-Realtime 1.0 示例价格为纯语音每分钟 0.2 元、视频含语音每分钟 0.4 元。连续使用 10 分钟，纯音频约 2 元，每 4 秒一帧约 3 元，全程 2 FPS 约 4 元。仅估算该候选模型的人民币调用费，不代表白饭当前套餐，未计中继流量和其他模型。

假设每帧 JPEG 100 KiB，每秒 2 帧，Base64 后单段链路约 2.18 Mbit/s，10 分钟约 156 MiB，未计网络封装。首版让手机只发指令、收状态和必要预览。若手机持有唯一语音连接，视觉试验先让 Mac 通过配对链路按需送一张脱敏裁剪图到手机，由手机发入同一模型会话。需要持续视觉时，再评估网关能否将两端流安全绑定，避免每帧经过手机两次。音频、停止和审批不可被图片队列阻塞。

## 5. 手机本机操作的边界

| 场景 | 建议交付 | 约束 |
| --- | --- | --- |
| Android、iPhone 指挥 Mac | 两端用同一遥控协议，手机看选中目标和回执，Mac 本机保留随时接管 | 手机发语音指令本身无需共享手机屏幕。Mac 需在线、有可用桌面和相应权限 |
| Android 自己执行 | 白饭内切会话、切角色、查看任务。用 [Android Intent](https://developer.android.com/guide/components/intents-common) 打开日历草稿等明确动作。用户选择共享单个 App 后可在悬浮层提示下一步 | [MediaProjection](https://developer.android.com/media/grow/media-projection) 要求会话授权与相应前台服务。[Google Play](https://support.google.com/googleplay/android-developer/answer/10964491?hl=en-en) 限制通用助手通过无障碍服务自主发起、规划和执行。人工预设的确定性规则另行评估。普通应用也不应假设拥有跨应用调用 [AppFunctions](https://developer.android.com/ai/appfunctions) 的特权 |
| iPhone 自己执行 | [App Intents](https://developer.apple.com/documentation/appintents)、快捷指令、应用内动作。iOS 27 起可评估用户主动开启的 [ScreenCaptureKit](https://developer.apple.com/documentation/screencapturekit/capturing-screen-content-on-ios) 分享和口头指导，旧系统先支持手动分享截图 | [系统沙盒](https://support.apple.com/guide/security/security-of-runtime-process-sec15bfe098e/web)限制跨应用操作。共享画面不赋予任意代点权限。[iPhone 镜像](https://support.apple.com/guide/iphone/control-your-iphone-from-your-mac-iph505911a40/27/ios/27)提供用户在 Mac 上手动操作的路径，不能据此承诺第三方自动化 |

## 6. 最小实验和继续投入的条件

**第一轮先用文字排除语音变量。** 确定由谁持有 Mac 权限。短期复用现有独立服务，提供明确的权限诊断。若后台服务的授权随更新难以持续，再考虑由签名稳定的桌面进程承载执行器。单独验证辅助功能与录屏，只有 AX 权限时仍应能做语义指引。

**先把只读指引和截图分开。** 现有 Rust 服务会在创建审批、批准执行后分别尝试截取主屏缩略图（`macos_control/mod.rs` 第 422–424、508–511 行），即使手机没请求预览也会触发。新模式必须在服务端按会话控制这两处采集。用户只允许读控件时禁止截图，只允许单窗口时禁止退回全屏。没有安全预览时用动作文字确认，并明确显示正在共享的范围。

**第二轮在同一 Wi-Fi 上用小米和 Mac 分别发起。** 在已清零的计算器中说“圈出 7，别点”，再说“改成 8”。两次都只能移动标记。说“点它”后生成确认卡，批准后显示 8 并读回。另测审批中切窗口、说停、切换账号、双击批准和断线重连。旧请求不能继续操作。再用带重名按钮的测试页检验消歧，最后用画布验证视觉回退。

**第三轮加入军团协作。** 让一个角色在后台跑测试，另一个圈出 Mac 上的失败项。改口叫停前台操作，后台任务应继续。明确说“停止刚才的测试”后才请求中断对应 Agent。手机、Mac 分别显示两个结果。

下表均为建议验收目标，尚无端到端实测值。按设备、网络、冷启动与已连接状态拆分，每种路径先测 30 次，同时记录失败和超时，避免只统计成功样本。

| 测量区间 | 第一轮目标 |
| --- | --- |
| 点通话到首个可用音频包 | 同一 Wi-Fi 冷启动 P95 ≤ 3 秒。分别记录票据、连接、会话建立、历史写入、麦克风占用和首包 |
| 已连接，用户说完到正确标注出现 | AX 可用的简单目标 P95 ≤ 1.5 秒，30 次至少 29 次正确。未识别时不点击 |
| 本机停止键到执行器拒绝新输入 | P95 ≤ 100 ms。手机按停止到收到 Mac 确认，同一 Wi-Fi P95 ≤ 500 ms。语音识别耗时另记 |
| 取消、焦点漂移、重复审批与断线 | 测试中旧动作、错误目标、重复写入均为 0。任何一次越界都回退到只指引 |

若首轮遇到十几秒的建连等待，先修语音连接。若 AX 明确可用却定位失败，先查控件映射与坐标。只有界面缺少语义信息时才扩大视觉模型投入。上述小样本用于决定是否扩大测试，不能推导线上可靠性。

## 源码索引

| 关注点 | 文件与行号 |
| --- | --- |
| Mac 动作分级、急停、审批、执行 | `apps/mcp-rust/crates/keepwork-mcp/src/macos_control/mod.rs` 第 136–192、280–310、390–545、567–718 行 |
| 权限、主屏单帧、AX 控件位置 | 同目录 `macos_bridge.m` 第 35–61、118–156、316–355、472、608–611 行 |
| 可复用的标注与焦点保护 | `apps/aichat-rust/src-tauri/src/remote_voice/highlight_macos.m` 第 275–322 行及 `native_input_macos.m` 第 299–324 行 |
| 配对能力、Agent 中断和 Mac 路由 | `apps/mobile-relay/src/server.cjs` 第 848–893、1472–1480、1633–1730 行 |
| 语音工具、打断与回包 | `apps/ai-pet-mobile-rust/src/realtime.rs` 第 227–315、389–432、606–654、695–707、745–767 行及 `brand.baifan.config.json` 第 59–66 行 |
| Android 收音与结果转发 | `apps/ai-pet-android/cloud/src/main/java/com/keepwork/mobile/VoiceSessionService.java` 第 412–462、488–534、548–586、677–741 行 |
| iPhone 控制和反馈 | `apps/ai-pet-ios/App/RelayClientIOS.swift` 第 1676–1701、2397–2411、2425–2485 行 |
