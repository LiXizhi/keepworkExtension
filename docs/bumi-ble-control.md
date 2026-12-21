# Bumi 机器人 BLE 控制实现

本文整理 `apps/aichat-rust` 中 Bumi 控制窗口的实现方式、BLE 协议、已接入指令、安全约束和验证方法。协议来源为 Noetix 3.2.2 Android 客户端（含 Flutter `libapp.so`）的静态逆向结果，安全要求、坐标系与工作模式参考[官方文档](https://web.noetixrobotics.com/docs/en/)及[官方 HighController 示例](https://github.com/Noetix-Robotics/noetix_sdk_bumi/blob/main/examples/py/test_high.py)。

小米 RC003 的方向键诊断、菜单键打开动作列表的操作和实机验收步骤见[小米蓝牙遥控器控制 Bumi 四向移动方案](bumi-xiaomi-remote-control.md)。关于在同一面板使用摄像头识别人和地面、按语音指令走到目标旁，见[小布米课堂摄像头与语音控制](bumi-camera-vision-navigation.md)。

## 1. 功能与入口

支持平台：macOS、Windows 的 Tauri 桌面端。

入口：

- macOS / Windows 菜单：「视图 → Bumi 机器人…」
- 系统托盘：「Bumi 机器人…」

当前功能：

- 一键查找并连接 Bumi；设备列表只在发现多台时出现；
- 断开已连接的设备；
- 查询电量和运行状态码；
- 按需查看电脑写出的 GATT 帧和机器人返回的通知，分别统计发送与接收；
- 连接后自动尝试进入普通行走模式。可手动重发或切换到全身行走（带协调摆臂）；
- 拖动中心摇杆连续调节前后速度，并可选择横向拖动控制转向或侧移。四周的方向按钮可用于点动。
- 一键起身和一键收纳；
- 跳舞、挥手、握手和欢呼；
- 手臂示教录制（最长 60 秒手动引导手臂摆动、命名保存）与自定义动作库查询、回放、删除；
- 在 Bumi 遥控模式中，用小米 RC003 说「向前走一步」可按选定档位前进一次，也可后退、侧移或转向。在行走模式下，前后与转向默认用标准档，幅度 64/127，持续 0.8 秒。移动期间约每 100 毫秒刷新一次，到时写入零速。语音键还支持「跳舞」「挥手」「握手」「欢呼」「停止」和按摄像头画面走到目标旁。
- 输入 UTF-8 文本让机器人说话；
- 设置 0–100% 音量；
- 跟随桌面端深浅色主题。

这个窗口通过蓝牙或 Wi-Fi 控制设备。打开窗口时不会自动连接 BLE；已保存的 Wi-Fi 目标会在后台自动发现并尝试重连。连接后的步态初始化只选择行走模式，自动重连不会重放此前缓存的运动指令。

## 2. 实现结构

控制窗口是一个独立的本地 Tauri Webview。机器人操作经 IPC 命令 `bumi_control` 进入 Rust 后端，再由 `btleplug 0.13.5` 调用系统 BLE 能力。该窗口通过 `bumi_remote_input` 启停原生遥控器按键监听。

```text
本地 bumi-control.html / TypeScript
              |
              | bumi_control IPC
              v
Rust 请求校验与窗口所有权管理
              |
              | btleplug
              v
macOS CoreBluetooth / Windows WinRT BLE
              |
              v
Bumi GATT 服务
```

主要文件：

| 文件 | 职责 |
| --- | --- |
| `apps/aichat-rust/bumi-control.html` | 本地窗口结构、CSP 和操作说明 |
| `apps/aichat-rust/src/bumi-control.ts` | 设备选择、按钮状态、移动队列、安全确认和 IPC 调用 |
| `apps/aichat-rust/src/bumi-control.css` | 窗口布局及深浅色主题 |
| `apps/aichat-rust/src-tauri/src/app/bumi.rs` | 窗口生命周期、请求模型、页面来源校验和快照 |
| `apps/aichat-rust/src-tauri/src/app/bumi/bluetooth.rs` | 扫描、连接、GATT、分包写入、通知监听、窗口定向事件和停止保护 |
| `apps/aichat-rust/src-tauri/src/app/bumi/bluetooth/wifi_auto.rs` | Wi-Fi 自动发现事件、目标匹配、后台重连调度与主动断开保护 |
| `apps/aichat-rust/src-tauri/src/app/bumi/protocol.rs` | BLE 指令编码、帧封装和响应解析 |
| `apps/aichat-rust/src-tauri/src/app/bumi/wifi_protocol.rs` | BLE Wi-Fi 配网（v1 明文 / v2 HKDF-SHA256 + AES-256-GCM）、UDP 9090 解析、TCP 8888 包络与 JSON 编解码 |
| `apps/aichat-rust/src-tauri/src/app/bumi/wifi.rs` | Windows 当前 Wi-Fi 读取（Win32 WLAN API）、按需 UDP 9090 扫描、TCP 8888 客户端（15 秒超时看门狗、5 秒心跳、3×2 秒连接重试） |
| `apps/aichat-rust/src-tauri/src/app/bumi/wifi_discovery.rs` | 常驻 UDP 9090 被动发现、广播去重、15 秒在线超时和监听失败重试 |
| `apps/aichat-rust/src-tauri/src/app/bumi/wifi_history.rs` | Wi-Fi 凭据与最后一次 Wi-Fi 连接目标的原子持久化 |
| `apps/aichat-rust/src/bumi-wifi.ts` | 控制台 Wi-Fi 配网、局域网连接、在线状态与自动重连面板（能力协商 `wifiControlVersion: 1` / `wifiAutoDiscoveryVersion: 1`） |
| `apps/aichat-rust/src-tauri/capabilities/bumi-control.json` | 仅授予 `bumi-control` 窗口本地 IPC 权限 |
| `apps/aichat-rust/src-tauri/permissions/desktop-commands.toml` | `allow-bumi-control` 权限定义 |
| `apps/aichat-rust/tests/bumi-control.test.cjs` | 菜单、ACL、打包、界面和安全约束回归测试 |

IPC 请求形状：

```json
{ "operation": "scan" }
{ "operation": "connect", "id": "<系统设备 ID>" }
{ "operation": "disconnect" }
{ "operation": "listen", "enabled": true }
{ "operation": "send", "command": { "action": "battery" } }
{ "operation": "send", "command": { "action": "move", "vx": 40, "vyaw": 0 } }
{ "operation": "send", "command": { "action": "speak", "text": "你好" } }
```

快照包含 `available`、`devices`、`connected`、`battery`、`status`、`moving`、`locomotionMode`、`walkMode` 和 `listening`。`status` 保留上一次查询得到的原始 BLE 状态码。Bumi 控制窗口按 NOETIX Run 3.2.2 的蓝牙状态表及该机型的模式名称，显示未启动（0）、准备（1）、行走（2）、全身行走（3）、保护（26）和失能（30），其他值显示原始编号。选择步态后可再次查询机器人上报的状态。

`locomotionMode` 记录本次连接最近成功写入的步态请求。`"walk"` 对应行走，原有值 `"run"` 在 Bumi/NTXB 界面对应全身行走，清除选择后为 `null`。机器人是否进入相应步态仍需确认。保留的 `walkMode` 仅在选择 `"walk"` 时为 `true`。旧快照缺少 `locomotionMode` 时，客户端可用 `walkMode: true` 识别行走选择。

本地快照用 `remoteMotionVersion: 2` 声明遥控器左右键默认控制转向。支持菜单键切换的后端另声明 `remoteMenuSwitch: true`，新版窗口在开启按键捕获时传入 `menuSwitch: true`。任一端仅支持原有四向遥控时，左右键继续控制转向。版本 1 和 2 的后端均支持摇杆发送侧向轴 `vy`，字段缺失或值未知时，摇杆保留前后和转向操作。

## 3. BLE 发现与连接

### 3.1 扫描过滤

官方客户端按名称匹配。桌面端只识别以 `NTX` 开头的名称，不区分大小写。同一轮扫描按蓝牙设备 ID 合并广播和系统记录，长名或短名任一匹配即视为发现。收到多个匹配名称时优先显示较长的名称。之后的广播即使缩短或省略名称，该轮仍保留已匹配的设备。

已实测设备示例：

```text
广播名称：NTXB12CBM2656CB01A0039
macOS UUID：B4462ABA-A453-1699-B8B2-7D168E61652B
广播服务：6E400001-B5A3-F393-E0A9-E50E24DCCA9E
```

macOS UUID 是系统分配的 CoreBluetooth 标识，不是机器人广播名称，也不应写成固定硬件地址。

NTXB 设备广播较稀疏，实测曾在扫描第 17 秒才首次出现。因此桌面端每轮扫描持续 **20 秒**。首轮结果为空时自动补扫一轮。设备被手机 App 或其他客户端连接后通常会停止广播。

首次使用时，系统可能先弹出蓝牙授权提示。允许后，标题栏会继续处理本次连接。扫描结束后，Windows 会按设备 ID 合并已经连接的 NTX 低功耗蓝牙设备，即使系统还没有缓存 GATT 服务信息。macOS 继续按 Bumi 控制服务查询系统连接。实际连接仍需验证控制服务的写入和通知特征。Windows 若仅发现 NTX 的经典蓝牙连接，会提示 BLE 控制链路未发现。

### 3.2 GATT 配置

| 用途 | UUID |
| --- | --- |
| 服务 | `061e8f00-8a56-11f0-a62c-00155dff3a7e` |
| 通知，机器人 → 电脑 | `061e8f01-8a56-11f0-a62c-00155dff3a7e` |
| 写入，电脑 → 机器人 | `061e8f02-8a56-11f0-a62c-00155dff3a7e` |
| CCCD | `00002902-0000-1000-8000-00805f9b34fb` |

从 Keepwork 主窗口右上角的 Bumi 弹窗点击「连接机器人」，即可在弹窗内完成搜索和连接。只有一台时自动连接，有多台时先选择。弹窗会显示蓝牙连接结果，已配对的 RC003 可继续在后台遥控。需要手动控制、查看电量或断开连接时，可点「打开机器人面板」。

完整控制台中的连接流程：

1. 用户点击“连接机器人”，或说“连接”。界面立即提示请等待约 20 秒；
2. 只有一台时直接连接。发现多台时暂停，等用户选择。未发现设备或连接失败时，从本轮开始算满 20 秒再试，最多自动重试 3 次。每轮扫描、连接和等待重试时均可点击“取消连接”。用户选定设备后只重试该设备。连接成功后自动查询电量和运行状态，两个查询按钮仍可手动再查；
3. 连接并发现服务；
4. 校验服务、写入特征和通知特征；
5. 优先使用 Write With Response，否则使用 Write Without Response；
6. 订阅通知特征。部分 NTXB 的通知特征有两个同名 CCCD，常规订阅只开启其中一个。Windows 桌面端会在 btleplug 独占服务前通过 WinRT 检查各个句柄，仅为未开启通知的项补上 Notify 位。单个 CCCD 仍使用常规订阅。桌面蓝牙直连不依赖本机 MCP 服务；
7. 建立当前窗口拥有的连接会话。

macOS 的蓝牙用途说明位于 `apps/aichat-rust/src-tauri/Info.plist`。修改权限或能力配置后，需要重启正在运行的开发桌面壳；Vite 页面热更新不会重新加载原生 ACL。

## 4. 数据帧格式

写入和通知均使用同一个包装：

```text
55 AA <LEN> <INNER...> <LEN>
```

- 前两个字节固定为 `55 AA`；
- `LEN = INNER 长度 + 4`；
- 最后一个字节重复 `LEN`，用于完整性检查；
- 它不是额外的求和或 CRC 校验；
- `INNER` 的第一个字节为操作码。

例如查询电量：

```text
INNER: 22
FRAME: 55 AA 05 22 05
```

NOETIX Run 3.2.2 的电量回包由 `BatteryHandler` 处理。操作码为 `0x26`，紧随其后的第一个字节是二进制电量百分比，后续字节不参与取值。例如 `55 AA 06 26 53 06` 中的 `53` 为十六进制，窗口应显示 83%。窗口只显示 0–100 范围内的有效读数。

发送时按 **20 字节**分包，兼容默认 BLE MTU。Write Without Response 的多包发送之间等待 15 ms；接收电量/状态查询时等待匹配的通知帧，查询超时为 4 秒。

## 5. 已接入指令

下表的“完整帧”包含 `55 AA`、长度和尾部字节。

| 功能 | IPC `action` | INNER | 完整帧或格式 |
| --- | --- | --- | --- |
| 查询电量 | `battery` | `22` | `55 AA 05 22 05` |
| 查询状态 | `status` | `31` | `55 AA 05 31 05` |
| 请求行走模式 | `walk` | `12 01` | `55 AA 06 12 01 06` |
| 请求全身行走（Bumi/NTXB） | `run` | `12 02` | `55 AA 06 12 02 06` |
| 跳舞 | `dance` | `1E 01` | `55 AA 06 1E 01 06` |
| 挥手 | `wave` | `12 03` | `55 AA 06 12 03 06` |
| 握手 | `handshake` | `12 04` | `55 AA 06 12 04 06` |
| 欢呼 | `cheer` | `12 05` | `55 AA 06 12 05 06` |
| 一键起身 | `standUp` | `12 08` | `55 AA 06 12 08 06` |
| 一键收纳 | `standToFall` | `12 09` | `55 AA 06 12 09 06` |
| 移动 | `move` | `13 <vx> <vyaw> <vy>` | `55 AA 08 13 <vx> <vyaw> <vy> 08` |
| 文字说话 | `speak` | `16 <UTF-8 文本>` | 长度随文本变化 |
| 设置音量 | `volume` | `32 <0…100>` | 例如 75%：`55 AA 06 32 4B 06` |
| 开始示教录制 | `startTeach` | `17` | `55 AA 05 17 05` |
| 停止示教录制 | `stopTeach` | `18` | `55 AA 05 18 05` |
| 保存示教动作 | `saveTeach` | `19 <UTF-8 名称>` | 名称最长 48 UTF-8 字节 |
| 查询示教动作库 | `teachList` | `1C` | `55 AA 05 1C 05`（回包为 `0x23` 分片 UTF-8 JSON） |
| 回放示教动作 | `playTeach` | `14 <teach_id>` | `55 AA 06 14 <id> 06` |
| 删除示教动作 | `deleteTeach` | `1B <teach_id>` | `55 AA 06 1B <id> 06` |

`Dance` 使用 `DANCE_ID = 0x1E` 加舞蹈编号 `01`，不是只发送进入舞蹈模式的 `KEYSTROKE 0`。

### 5.3 手臂示教录制与自定义动作库

桌面端通过快照中的 `teachVersion: 1` 声明示教能力（旧宿主省略该字段时自动隐藏示教面板，不影响基础控制）。

- 每次建立蓝牙连接时，桌面端主动读取这台机器人的动作库。用 RC003 打开真机动作菜单后，自定义动作按名称显示在跳舞、挥手、握手、欢呼之后。上下键选择，按确认键回放。若读取失败，可在控制窗口点击「刷新动作库」。
- 点击「开始示教录制」发送 `0x17`，启动 60 秒倒计时，并在录制期间锁定移动、步态与常用动作指令，防止手扶机器人手臂时误触发运动；
- 手动完成动作后点击「命名并结束录制」。输入名称时录制和倒计时继续，点击「保存动作」直接发送 `0x19` 结束并保存。载荷只包含名称的 UTF-8 字节，避免部分固件把时长字节当成名称尾字。录制期间放弃或达到 60 秒上限时发送 `0x18`，超时后仍可命名保存。
- 保存后给机器人预留 2 秒写入时间，再发 `0x1C` 回读动作库。若列表尚未出现对应名称和新 ID，窗口提示稍后刷新。刷新只读取列表。旧动作名称中可辨认的尾部控制字符在回读时清理。
- 动作库查询 `0x1C` 通过 `0x23`（`TEACH_LIST`）通知分片回传 UTF-8 JSON，后端按官方 `BtFragmentBuffer` 规则重组并解析出动作列表，支持按 `teach_id` 回放（`0x14`）和确认后删除（`0x1B`）；
- 走路时的摆臂由「全身行走」（`0x12 0x02`）步态自带；离线核对 NOETIX Run 3.2.2 协议后，BLE 移动帧 `0x13` 仅包含三轴速度，没有独立设置走路摆臂幅度或频率的指令。

### 5.1 方向坐标与移动帧

官方 DDS 接口 `publish_cmd(x, y, z, ...)` 把正 `x` 定义为前进、正 `y` 为左移、正 `z/yaw` 为左转。屏幕摇杆选「侧移」时，两侧的点动按钮显示「左移」「右移」，按住按钮与水平拖动一样使用侧向轴，转向轴为零。切回「转向」时，按钮恢复「左转」「右转」并使用转向轴。小米 RC003 单击或长按左右键转向，双击同侧方向键触发一次侧移，菜单键打开动作菜单。省略的侧向速度默认为零。[Bumi 官方文档](https://web.noetixrobotics.com/docs/en/) · [HighController 示例](https://github.com/Noetix-Robotics/noetix_sdk_bumi/blob/main/examples/py/test_high.py)

官方 App 的实际蓝牙发送路径是 Flutter 中的 `RobotCommandSender.sendJoy(vx, vy, vyaw)` → `BleCommand.createMoveCommand`，载荷为 `0x13` 加 **3 个**有符号字节：`round(vx·127)`、`round(vyaw·127)`、`round(vy·127)`，各自限制在 ±127。官方编程接口中 `forward` = `sendJoy(1, 0, 0)`、`backward` = `(-1, 0, 0)`、`turnLeft` = `(0, 0, 1)`、`turnRight` = `(0, 0, -1)`。

早期实现以 Java 层 `TcpConversionToBleUtils` 的两个速度字节为依据，组装出 7 字节帧。当前编码与下表中的固定字节可通过协议测试核对。目标固件收到这些字节后的动作需用真机验证。

在圆形摇杆内，以中心为原点，水平向右为正 `dx`，竖直向下为正 `dy`，半径为 1。桌面端将超出圆周的拖动限制在圆周上，保持拖动方向，纵向始终取 `vx = round(-dy × 127)`。水平分量 `round(-dx × 127)` 在默认「转向」模式下写入 `vyaw`，在「侧移」模式下写入 `vy`，另一轴为零。摇杆回到中心或松手时三个轴归零。

标准档下，四周方向按钮和遥控器方向键使用 `80/127` 的指令幅度，正负 80 按二进制补码编码为 `0x50` 和 `0xB0`，屏幕摇杆按拖动距离缩放到 ±127。低速和中速档使用较小的幅度。协议帧没有距离参数。若要确认实际走了多远，可在平地标出起点，松手并待机器人停止后量出位移。

| 操作 | `vx` | `vyaw` | `vy` | 完整帧 |
| --- | ---: | ---: | ---: | --- |
| 摇杆正前满推 | 127 | 0 | 0 | `55 AA 08 13 7F 00 00 08` |
| 摇杆正后满推 | -127 | 0 | 0 | `55 AA 08 13 81 00 00 08` |
| 转向模式左上拖动，`(dx, dy) = (-0.3, -0.4)` | 51 | 38 | 0 | `55 AA 08 13 33 26 00 08` |
| 侧移模式同样左上拖动 | 51 | 0 | 38 | `55 AA 08 13 33 00 26 08` |
| 按钮或遥控器前进 | 80 | 0 | 0 | `55 AA 08 13 50 00 00 08` |
| 按钮或遥控器后退 | -80 | 0 | 0 | `55 AA 08 13 B0 00 00 08` |
| 按钮或遥控器左转 | 0 | 80 | 0 | `55 AA 08 13 00 50 00 08` |
| 按钮或遥控器右转 | 0 | -80 | 0 | `55 AA 08 13 00 B0 00 08` |
| 按钮或遥控器左移 | 0 | 0 | 80 | `55 AA 08 13 00 00 50 08` |
| 按钮或遥控器右移 | 0 | 0 | -80 | `55 AA 08 13 00 00 B0 08` |
| 停止 | 0 | 0 | 0 | `55 AA 08 13 00 00 00 08` |

### 5.2 文字说话

文本使用 UTF-8 直接跟在 `0x16` 后。当前限制为 **120 个 UTF-8 字节**，不是 120 个汉字；40 个中文汉字通常已占 120 字节。

“你好”的完整帧：

```text
55 AA 0B 16 E4 BD A0 E5 A5 BD 0B
```

TTS 没有播放完成回执。“说话指令已发送”只表示 BLE 写入完成，不证明机器人已经发声。实际声音还受机器人音量、扬声器输出状态、语音功能和网络/语音服务状态影响。音量滑块是待设置值，不是从机器人读取的当前音量。

## 6. 蓝牙消息监听

连接设备后点击“开始监听”，面板分别记录本机通过 GATT 写出的帧与机器人返回的通知。开启监听只开始记录。要在机器人静止时检查双向通信，点击一次“查询电量”或“查询状态”。

| 现场现象 | 可以确认的信息 |
| --- | --- |
| 已开启监听，尚未操作，发送和接收均为零 | 当前尚无收发记录。 |
| 点击“查询电量”，出现发送 `0x22` 和接收 `0x26`，电量更新 | 本次查询完成了从电脑到机器人再返回窗口的整个过程。查询状态的对应操作码为 `0x31` 和 `0x51`。 |
| 发出 `0x22` 后 4 秒内接收计数没有增加 | 本机已写入查询指令，当前查询期间未观察到机器人通知。可再点一次“查询状态”，查看有无新的 `0x51` 回包。 |
| 发出 `0x22` 后有接收记录，但电量仍为“—” | 对照这次查询的收发时间与原始十六进制帧。只有其他操作码时，机器人回复了其他消息；若收到 `0x26`，需核对帧头、长度、尾字节及百分比。保留本次发送和接收的完整十六进制，可定位是哪一步未匹配。 |
| 按住方向按钮时出现移动帧，松手后出现零速度帧 | 可核对本机写出的方向、幅度和停止顺序。相邻两帧中前一帧为非零速度时，面板显示两次原生 GATT 写入完成之间的毫秒数，包括最后一次移动到零速度的间隔。实际迈步、朝向与停止要在现场观察。 |

停止监听、断开连接或销毁窗口会话会取消监听任务。收发记录通过 `bumi:message` 定向投递到当前控制窗口，`bumi:listener` 通知监听状态变化。

电量和状态独立查询。“上次查询状态”显示“行走（2）”说明该连接曾取得运行状态；排查当前电量查询时，请先展开“蓝牙消息监听”并点击“开始监听”，再点一次“查询电量”，以便按本次操作核对回包。

每条记录包含方向及以下信息：

| 字段 | 含义 |
| --- | --- |
| `receivedAt` | 记录时间，RFC 3339 格式 |
| `size` | 原始字节数 |
| `hex` | 大写十六进制原始帧 |
| `opcode` | 从合法帧内提取的操作码，无法识别时为 `null` |
| `summary` | 电量、状态或已知识别结果；多分片消息保留分片序号 |
| `text` | 可解码的 UTF-8 文本，最多显示 512 个字符 |
| `truncated` | 原始帧是否因显示上限而截断 |

单个通知最多显示前 1024 字节，窗口保留最近 200 条记录。日志仅存在当前页面内存中。动态内容使用 `textContent` 显示。

“清空”只清除当前窗口日志，不影响机器人或后续监听。

## 7. 移动与动作安全状态

可先连接再按操作说明起身。蓝牙连接、Wi-Fi 连接和 Wi-Fi 自动重连都会读取机器人当前状态。已处于普通行走（2）时可直接使用该步态。处于准备（1）或全身行走（3）时，桌面端会发送一次普通行走指令，并等机器人回报状态码 2 后开放移动控制。机器人刚启动或正在切换步态时，桌面端会在短时间内补查状态。机器人仍未就绪或未确认步态时，连接会保留，等它站稳后可点「进入行走模式」手动重试。[Noetix Run App 使用说明，第 4 节](https://app-api.noetixrobotics.com/infoToUse.html)

用户提供的 iOS 竖屏截图显示“行走”“全身行走”两个模式和四向摇杆。两个模式的 BLE 操作码与摇杆坐标来自对 Android NOETIX Run 3.2.2 的离线核对。Bumi/NTXB 的行走使用 `12 01`，全身行走使用 `12 02`，两种步态都由同一摇杆控制。官方 App 在 BOOMY 机型上有独立的 `12 12` 路径；本窗口支持的 Bumi/NTXB 使用上表中的指令。iOS 截图只用于核对可见交互，本轮尚未记录 iOS 蓝牙数据或实机步态。

手动选择步态时，当前桌面端在写入 `walk` 或 `run` 后查询状态。若机器人先回报准备（1），短暂等待后补查一次。收到所选步态的状态码（行走 2、全身行走 3）后，窗口才启用摇杆和低速点动。点动前请现场确认机器人站稳。执行跳舞、挥手、握手、欢呼、起身或收纳后，窗口会清除选择。在重新选择模式之前，后端拒绝非零速度指令。

拖动摇杆时可以在同一次手势中改变幅度和方向；按下低速点动按钮则立即发送该方向的低速指令。持续按住时，窗口按官方 App 手动摇杆的 **100 毫秒固定周期**刷新。到点时若上一笔写入仍在进行，就跳过本次刷新，等到下一个周期再发送。一次只写一帧，错过的周期会丢弃，因此面板实测的写入完成间隔可能超过 100 毫秒。

松开按钮、取消指针、失去指针捕获、窗口失焦、页面隐藏，或点击“停止”，都会取消后续刷新并发送零速度。使用键盘时，可将焦点移到方向按钮，按住空格或回车，松键即停止。

若松手时上一帧还在发送，窗口会在写入完成后立即发零速度。移动指令写入异常也会触发一次零速度停止。停止结果未知时，界面提示用户断开连接。移动中切换到其他命令前，后端先发零速度。断开连接或退出 Keepwork 时，如果后端仍记录有移动指令生效，它也会尝试发零速度。

## 8. 起身与收纳安全

已连接时，各页签上方均显示起身和收纳。状态为 0 时，点击顶部「确认并起身」即表示已核对下方条件。语音触发、姿态未知和收纳操作仍弹窗确认。起身或收纳指令只写入一次，等待确认期间锁定步态按钮。当前桌面端在起身状态确认后自动请求一次普通行走并读取步态，不发送移动指令。停止、断开连接或状态异常会取消后续切换。连接后和面板显示、隐藏时刷新电量，持续连接期间每 10 分钟更新一次。

### 一键起身

每次执行前确认：

- 机器人已开机并正面朝上平躺；
- 四肢自然放在腰部两侧，双腿伸直；
- 地面平坦、不打滑，脚底无异物；
- 周围 3m × 3m 内没有杂物或行人。

### 一键收纳

官方名称为“一键收纳”，不是让机器人自由倒下。每次执行前确认：

- 机器人当前处于站立姿态；
- 地面平坦、不打滑；
- 周围没有杂物或行人；
- 动作完成后立即将机器人扶稳并坐于地面。

## 9. 权限与窗口边界

- IPC 仅允许标签为 `bumi-control` 的本地窗口；
- 仅接受精确的 `/bumi-control.html`，拒绝查询参数、片段、用户信息和非预期端口；
- 开发来源仅允许调试构建中的 `http://127.0.0.1:1430`；
- 主窗口、宠物窗口和远程网页没有 `bumi_control` 权限；
- 机器人通知通过 `emit_to` 仅投递到 `bumi-control`，不广播到其他窗口；
- 禁止窗口导航到其他页面及打开新窗口；
- 已连接时关闭控制台只隐藏窗口。断开连接、销毁窗口会话或退出 Keepwork 会释放会话并断开设备。

## 10. 验证

在 `apps/aichat-rust` 中执行：

```bash
cargo test --manifest-path src-tauri/Cargo.toml --lib app::bumi --features dev-bins
node --test tests/bumi-control.test.cjs tests/bumi-motion.test.cjs
pnpm typecheck
pnpm build
```

现场只有一台可用 Bumi 时，可在新的测试进程中验证首次发现、GATT 连接和通知订阅。可设置环境变量 `BUMI_TEST_NAME` 限定完整设备名。用例只查询电量和状态，检查两条回包后断开本次会话，跳过步态初始化。

```bash
cargo test --manifest-path src-tauri/Cargo.toml --lib live_bumi_first_connection -- --ignored --nocapture
```

协议测试覆盖：

- 所有固定指令帧；
- 前进、后退、左转、右转与零速度的官方 8 字节移动帧；
- 中文 TTS UTF-8 编码及 120 字节边界；
- 电量/状态通知解析；
- 监听消息的摘要、UTF-8 文本和分片信息；
- 非法帧头、长度和尾部校验；
- 本地页面来源限制。

界面测试覆盖菜单入口、独立 ACL、生产入口、方向输入、停止按钮、行走和全身行走模式请求、安全确认、说话输入、监听开关、200 条日志上限、窗口定向事件和主题同步。

真实机器人的移动、动作和声音仍需要在平坦、安全的环境中逐项现场验收；单元测试和生产构建不能替代物理动作验证。

## 11. Windows 蓝牙配网与 Wi-Fi 控制（BLE → UDP 9090 → TCP 8888）

为解决部分 Windows 蓝牙适配器 BLE 通知不稳定或缺失回包的问题，桌面端支持与 NOETIX Run 3.2.2 一致的三段式 Wi-Fi 控制链路，由快照字段 `wifiControlVersion: 1` 协商启用：

1. **读取当前 Wi-Fi 与历史凭证**：Windows 通过 Win32 `WlanQueryInterface`（`wlan_intf_opcode_current_connection` / `wlan_intf_opcode_channel_number`）读取当前已连接的 SSID、BSSID 与频段并自动预填，也可手动输入。若 WinRT `NetworkOperatorTetheringManager` 报告本机移动热点为 `TetheringOperationalState::On`，则改为优先预填热点配置中的 SSID 和频段（快照以 `wifiInfo.isHotspot` 标识），未开启或读取失败时仍回退到当前连接的 Wi-Fi，再回退到最近的历史凭证；自动预填不会覆盖用户已手动修改的 SSID。用户提交配网时的 Wi-Fi 名称、密码与加密选项由 Rust 后端原子写入 `profile_dir/bumi-wifi-credentials.json`（最多保留最近 20 条，按 SSID 去重并按最近使用倒序排列），由快照字段 `wifiHistoryVersion: 1` 协商启用，供后续配网在下拉列表中直接选择复用或删除。
2. **BLE 配网（`0x1D`）**：扫描时合并 `btleplug` 适配器缓存外设（避免高频 BLE 环境下 16 槽广播通道丢包导致漏检稀疏广播的 `NTX*` 机器人），GATT 连接对稀疏广播导致的瞬时 `NotConnected` 最多重试 3 次，Windows 端等待 WinRT `ControlLink` 开启 `Notify` CCCD 就绪后再下发 Wi-Fi 凭据：
   - 加密 v2（默认，密钥默认使用机器人 BLE 名称 / `ble_psk`）：`HKDF-SHA256(ikm=ble_psk, salt="noetix-bumi-ble-wifi-v2", info="aes-256-gcm wifi credentials", L=32)` + 12 字节随机 nonce + AAD `[0x1D, 0x02, ssidLen]` + `AES-256-GCM(ssid || pwd)`；
   - 明文 v1（取消勾选加密时）：`[0x1D, ssidLen, ssid..., pwd...]`；
   - 外层沿用 `55 AA <len> <inner...> <len>` 帧格式。配网期间 Windows 同步通过 WinRT `ControlLink` 开启 `Notify` CCCD 以监听 `NET_RESULT (0x24)` 和分片 `ROBOT_IP_RESULT (0x53)`，并每 4 秒轮询 `GET_NET_RESULT (0x1F)`。
3. **局域网发现（UDP 9090 被动监听）**：Bumi 控制会话存活期间持续绑定 `0.0.0.0:9090`（`SO_REUSEADDR`）被动接收机器人广播的 JSON（`name / host / perception_ip / motion_ip`），按 `perception_ip` 去重；连续 15 秒未收到某设备广播后将其从在线列表移除。顶部徽章区分「Wi-Fi 在线 · 未连接」与「Wi-Fi 已连接」，Wi-Fi 面板显示监听、上线、离线和重连状态。正常情况下手动「扫描局域网」与配网等待复用同一发现服务；监听服务故障时回退到原有的独立 UDP 监听，并可输入 IP 手动连接。即使 Windows BLE 通知未返回，机器人连入同一路由器后仍可通过 UDP 9090 自动拿到 IP。监听失败时每 5 秒重试，快照以 `wifiAutoDiscoveryVersion: 1` 声明此能力。
4. **控制通道（TCP 8888）**：断开临时 BLE 配网链路后连接 `perception_ip:8888`（最多重试 3 次、间隔 2 秒），按 20 字节包络协议 `BE BA FE CA EF BE AD DE | dataLen(4 LE) | msgType(4 LE) | UTF-8 JSON | dataLen(4 LE)` 收发指令，内置 15 秒无数据断线看门狗和 5 秒只读 `get_status` 保活（实测 Bumi 固件不对 `heartbeat` 回包，改用 `get_status` 保持链路活跃并同步状态）。成功建立 Wi-Fi 连接后自动关闭所有本机到 Bumi 的 BLE 连接（包括 Windows WinRT `GattDeviceService`/`BluetoothLEDevice` 的 `Close()` 与 `btleplug` 断连），并允许在已连接 BLE 时直接切换到 Wi-Fi。连接后复用全部既有控制能力（步态确认、摇杆/点动、常用动作、起身收纳、语音播报、音量、示教动作库、小米 RC003 遥控、课堂视觉与虚拟教室数字孪生）。

**自动重连与主动断开语义**：

- 每次手动或自动建立 Wi-Fi 连接后，将最后目标的广播名称与最近 IP 保存到 `profile_dir/bumi-wifi-credentials.json` 的 `lastRobot`；该文件原有 Wi-Fi 凭据保持兼容。直接 IP 连接且尚不知道广播名称时保存空名称，只按该 IP 匹配；已知名称时按名称精确匹配（忽略大小写），因此 DHCP 换 IP 后仍可重连，同时避免误连其他 Bumi。
- 收到匹配目标的 UDP 广播后，原生后台任务通过同一连接互斥锁建立 TCP 8888；连接前再次核对窗口所有权、当前链路和目标，失败后等待 10 秒冷却，后续广播可再次触发。断线不会清除目标，机器人关机再开机回连 Wi-Fi 后无需重新配网或手动扫描。自动重连只执行新连接固有的步态初始化与只读查询，不恢复运动状态，也不重放未确认指令。
- 桌面端会员状态变为可用时，若存在 `lastRobot`，会恢复隐藏 Bumi 控制会话并启动自动发现；没有历史目标时不会在后台擅自连接局域网设备。首次使用或需要显示其他机器人时，打开 Bumi 面板即可开始被动发现。
- 启动发现 2 秒后及随后每 15 秒，空闲时检查是否需要重连。优先使用同名广播里的最新地址。无广播时只尝试已保存的私有或链路本地 IPv4 地址。若旧地址已有其他名称的广播则跳过。直连需要状态查询成功。准备状态下再查询一次并尝试进入普通行走，已有行走或全身行走状态则沿用。状态回包能确认协议，无法单独证明设备身份。
- 用户主动「断开连接」「禁用自动重连」或成功改用 BLE 时，只清除 `lastRobot`，保留 Wi-Fi 凭据；自动重连进行中也可取消。有已保存目标时，关闭控制台只会隐藏窗口并持续重连。窗口真正销毁会停止发现服务。

现场实机测试入口（需在 Windows 接入同一 2.4GHz 路由器并准备一台 Bumi）：

```bash
BUMI_WIFI_SSID="你的WiFi" BUMI_WIFI_PWD="你的密码" cargo test --manifest-path src-tauri/Cargo.toml --lib live_bumi_wifi_ble_provision_and_control -- --ignored --nocapture
```

## 12. 机器人内置摄像头图传（TCP 8888 + UDP 8080）

操作步骤与故障排查见[小布米 Wi-Fi 内置摄像头与课堂视觉](bumi-camera-vision-navigation.md)。以下描述 Keepwork 桌面端的实现，机型与固件兼容性以现场为准。

由快照字段 `robotCameraVersion: 1` 协商启用。通过离线核对 NOETIX Run 3.2.2（`libapp.so` Dart AOT 快照中 `ControlRobotController.openImgTrans`、`CameraRenderPage` 与 `VisionCmeraHelper`），Bumi 内置摄像头图传走的是 **TCP 8888 开关指令 + UDP 8080 原始图像帧**（而非 RTSP）：

1. **前置条件**：机器人已通过 Wi-Fi TCP 8888 建立连接（具备已验证的 `perception_ip`）。
2. **开启图传**：
   - 本机先尝试绑定 UDP `0.0.0.0:8080`。若绑定失败则改用临时端口并提示实际端口。
   - 在已有的 TCP 8888 链路发送 `{"cmd":"start_image"}`，成功后才开始请求图像。
   - 向 `<perception_ip>:8080` 发送原始 UTF-8 JSON `{"cmd":"start_stream"}`（无二进制包头）；
   - 每 1 秒发送一次 UDP 心跳 `{"cmd":"heartbeat"}`（首帧未到达前按 2 秒间隔最多补发 2 次 `start_stream`）。
3. **接收与展示**：
   - 仅接收来源 IP 与当前机器人 `perception_ip` 一致的 UDP 数据报，通过魔数识别完整图像帧（JPEG / PNG / WebP），忽略非图像文本包，并经 `bumi_robot_camera` Tauri `Channel` 推给已订阅的控制台和桌宠。
   - 在「课堂摄像头与语音 → 摄像头」下拉列表中自动注册为 `Bumi 内置摄像头（<设备名>）`（`bumi-robot`），可直接用于实时预览、水平镜像、只识别、课堂视觉导航与 AIChat 主聊天授权查看；Wi-Fi 面板中也提供「查看内置摄像头」快捷入口。
   - 从 0.2.506 起，通过 Wi-Fi 连接 Bumi 后，桌宠预览可以显示机器人的内置摄像头。控制台与桌宠可同时查看同一路图传。关闭控制台后桌宠可继续预览，隐藏桌宠会释放它的预览。仅通过蓝牙连接时，预览框会提示切换到 Wi-Fi。
   - 从 0.2.507 起，用鼠标水平拖动预览框外侧的手柄可调整大小。预览保持 16:9，并会根据桌宠所在屏幕的可用空间限制大小。
   - 从 0.2.508 起，桌宠视频默认隐藏。从桌宠聊天面板左下角点击摄像机按钮可显示 Bumi 视频，再点一次即可关闭桌宠预览。
   - 从 0.2.521 起，桌宠和已启用机器人口令的 RC003 可在视频预览关闭时按需调用机身图传。后台目的地导航要求已通过 Wi-Fi 连接、确认步态并启用单图规划。点「停止导航」或发送「小布米，停下来」可请求取消。
   - 桌宠「向前走一步」仅执行一次点动，不受前台自动续走开关影响。从 0.2.527 起，后台「向前走三步」等 2–10 步口令使用一张机载照片规划整段直行路线。详见[遥控器操作说明](bumi-xiaomi-remote-control.md)。
4. **等待与关闭**。约 8 秒没有收到有效图像时，原生端发出提示。控制台在首帧前显示等待状态。单次课堂截图另等最多 2 秒获取新帧，超时不复用预览中的旧图。
   - 同一机器人连接只有一路图传，控制台与桌宠分别订阅。单个窗口释放时移除对应订阅，另一个窗口仍可接收。最后一个订阅退出或连接终止时，客户端尝试发送 UDP `stop_stream`，释放本地端口，再经可用的 TCP 控制连接尝试发送 `stop_image`。链路已失效时无法确认机器人是否收到停止请求。
   - 入口见 [bumi-wifi.ts](../apps/aichat-rust/src/bumi-wifi.ts)，订阅与收帧见 [robot_camera.rs](../apps/aichat-rust/src-tauri/src/app/bumi/robot_camera.rs)，课堂截图见 [bumi-vision.ts](../apps/aichat-rust/src/bumi-vision.ts)，桌宠预览见 [petBumiCamera.ts](../apps/aichat-rust/src/petBumiCamera.ts)。

## 13. 机器人自带喇叭音频播放（NOETIX Run 3.2.2 音频逻辑）

由快照字段 `robotAudioVersion: 1` 协商启用（旧宿主省略该字段时隐藏「机器人喇叭与音频播放」面板，保留原有基础音量与语音指令能力）。桌面端不代播音频，所有声音均由机器人自带喇叭播放，严格区分蓝牙（BLE）与 Wi-Fi（TCP 8888 `TXT = 0`）两条链路的能力边界：

| 功能 | IPC `action` | Wi-Fi TCP 8888 JSON (`TXT = 0`) | BLE 帧 (`55 AA <len> ... <len>`) | 机器人回包 |
| --- | --- | --- | --- | --- |
| 文字说话（TTS） | `speak` | `{"cmd":"tts","data":{"text":"..."}}`（≤500 UTF-8 字节） | `0x16` (`VOICE_TEXT = 22`) + UTF-8（≤120 字节） | 无完成回执 |
| 停止说话 | `stopSpeak` | `{"cmd":"tts_stop"}` | 无对应操作码（仅 Wi-Fi） | 无 |
| 设置音量 | `volume` | `{"cmd":"set_volume","data":{"volume":0.0..1.0}}` | `0x32` (`SET_VOLUME = 50`) + `0..=100` 字节 | 不回读 |
| 查询本地音频列表 | `audioList` | `{"cmd":"show_audio_list"}` | 仅 Wi-Fi | `audio_list` 字符串数组（通过 `bumi:audio` 与快照 `audioFiles` 同步） |
| 播放本地音频 | `playAudio` | `{"cmd":"play_audio","data":{"filename":"..."}}` | 仅 Wi-Fi | 无（按文件名播放，不向喇叭推送原始 WAV 字节） |
| 停止本地音频 | `stopAudio` | `{"cmd":"stop_play"}` | 仅 Wi-Fi | 无 |
| 删除本地音频 | `deleteAudio` | `{"cmd":"delete_audio","data":{"filename":"..."}}` | 仅 Wi-Fi | 无（确认后删除并更新缓存列表） |
| 喜马拉雅播放/控制 | `xmlyPlay` / `xmlyPause` / `xmlyStop` / `xmlyNext` / `xmlyPrev` | `xmly_play`（含 `trackId`/`albumId`/`sort`/`currentTime`/`trackTitle`/`duration`）、`xmly_pause`、`xmly_stop`、`xmly_next`、`xmly_prev` | 仅 Wi-Fi | `xmly_return`（TCP `TXT` 原包经 `bumi:audio` 定向投递至 `bumi-control`） |

TCP 二进制消息类型 `WAV_BYTE = 1` 与 `VOICE = 5` 按官方接收行为保持忽略，仅解析 `TXT = 0` JSON 帧；同时兼容识别 `audio_upload_result`、`asr_text` 回包及 BLE `DOUBAO_VOICE_CONTROL_RESULT (0x55)` 分片回包重组。

## 14. 关闭机器人唤醒词

通过 Wi-Fi 或 macOS 蓝牙连接 Bumi 后，在「手动遥控 → 语音交互」点「关闭」。收到机器人回报后显示「已关闭」。可点「开启」恢复唤醒，或点「读取状态」核对当前设置。

Wi-Fi 设置沿用 NOETIX Run 3.2.2 的顺序。点击「关闭」或「开启」会直接发送一次设置指令，两秒后查询状态。即使从未收到语音状态，也不会先发查询阻塞设置。单独点「读取状态」只查询，不重发设置。

若 Wi-Fi 写入成功但未收到语音回包，界面提示「指令已发送，状态未确认」。本次操作的 `robotVoiceSent` 仅表示已发送的目标值，只有 `robotVoiceEnabled` 表示机器人回报的状态。可在 NOETIX Run 中核对语音开关和固件更新。实测一台固件 3.1.0 的 Bumi 可回报电量和步态，但未回报语音状态。不能据此判断开关是否生效，也不能按版本推断其他设备的能力。

Windows 蓝牙只发送开关指令，禁用「读取状态」，设置后也不查询。界面只提示已发送，需通过 Wi-Fi 核对状态。

桌面端按 NOETIX Run 3.2.2 的协议发送指令。BLE 用 `0x39` 加 `0` 或 `1` 设置，仅 macOS 等待两秒后用 `0x3A` 查询，并重组 `0x55` 分片。Wi-Fi 用 `set_bumi_voice_enabled` 设置 `data.internal_capture_audio_data_to_agent_enable`，用 `get_bumi_voice_enabled` 查询。状态以机器人回包中的布尔值为准。

## 15. 通过 Wi-Fi 更新机器人固件

1. 连接 Bumi，展开「Wi-Fi 设置与内置摄像头」下方的「机器人固件」。点「检查更新」可重新向机器人查询版本。蓝牙直连时请先切换到 Wi-Fi。
2. 机器人明确报告有更新且当前版本、目标版本完整时，面板展示版本变化和机器人提供的说明。点「更新固件」，核对设备和版本，再点「确认更新」。
3. 请让机器人停稳，结束示教和课堂任务，保持供电和网络畅通。桌面端为防止断电，在发送前要求实测电量至少为 30%。机器人自行下载和安装，期间不要关闭控制台或操作机器人。
4. 进度百分比只表示当前阶段。只有明确的成功回报才显示成功。若断线或长时间没有回报，请勿重复发起更新。等机器人完成重启，再手动连接核对版本。

桌面端通过快照 `firmwareUpdateVersion: 1` 提供入口。旧宿主缺少该能力时隐藏面板。Bumi 控制窗口使用 `firmwareCheck` 和 `firmwareUpdate`，两者均绑定当前连接。更新前通过同一 TCP 8888 连接重新读取 `hello.data.ota`、状态及电量，核对用户确认的两个版本，只发送一次 `{"cmd":"ota_update"}`。控制台不接收自定义固件地址或文件。握手仅提取显示所需字段，不将设备密钥传给界面。

按 NOETIX Run 3.2.2 的本地 Wi-Fi 协议解析 `ota_report.data.status`。-1 为失败，0 为空闲，1 为下载中，2 为已下载，3 为安装中，4 为成功。`bumi:firmware` 事件按连接 ID 和修订号过滤。更新期间阻止运动写入、保留停止操作，并暂停本次会话的自动重连，避免重启时自动选择步态。不会在超时、断线或重连后重放升级请求。

## 16. 解除 NOETIX 账号绑定

1. 等小布米停稳，结束课堂或示教并断开本地连接。在「Bumi 机器人」窗口顶部展开「解绑机器人」。解绑需要联网，机器人本身无需连接电脑。
2. 输入所有者的 NOETIX 手机号或邮箱，获取验证码。短信登录需在独立窗口完成滑块验证。输入验证码，点「登录并查看机器人」。
3. 按型号和机器人 ID 选择设备，核对共享人数后再点「确认解绑」。解绑会收回共享使用权限，其他手机号可以重新激活设备。只想停止本次控制时点「断开连接」即可。
4. 如果没有明确的成功提示，请先在 NOETIX Run 中核对设备归属。系统不会自动重发解绑请求。成功后仅清除名称与该机器人 ID 相符的 Wi-Fi 自动重连目标，不删除配网密码。

协议依据是用户提供的 NOETIX Run 3.2.2 APK。桌面快照以 `robotUnbindVersion: 1` 声明支持。只有本地控制窗口能调用 `bumi_unbind`。Rust 端通过固定 HTTPS 服务 `api.noetixrobotics.com/robot/api/v1` 登录并读取 `GET /auth/currentUser`，只展示可识别为本人所有的 Bumi。共享设备的「删除」不在本功能范围内。登录令牌只在原生端内存中短时使用，页面拿到的确认凭据限用一次，有效期五分钟。提交前重新读取账号列表，核对设备 ID、型号、所有者权限及共享人数。仅向 `POST /robot/unbind` 提交所选 `robotId`，仅数值 `code: 0` 表示成功。

本地测试使用模拟账号、设备、验证码服务和解绑回包。真实短信、邮件、滑块服务及云端解绑需要所有者账号另行验证。
