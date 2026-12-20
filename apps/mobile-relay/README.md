# Keepwork Mobile Relay (`keepwork-mobile-relay/v1`)

个人自用轻量中继服务：在保持 `keepwork-mcp`（`127.0.0.1:8089`）**仅监听回环地址**不变的前提下，通过私人 Tailscale Tailnet 的原生受信任 HTTPS（`tailscale serve`）让 Android 浮层桌宠（`com.keepwork.mobile`）向电脑本机的 **Codex / Antigravity (`agy`) / Claude Code** 等 Agent CLI 下发任务、接收实时状态流、联动角色工作动画，并在手机端审批工具调用。

## 安全边界

- **本机回环入口 `127.0.0.1:8091`**（代码强制拒绝 `0.0.0.0` 或非回环上游 `keepwork-mcp` 地址，`127.0.0.1:8089` 始终仅限本机回环）。
- **双通道零明文加密**：
  - **同一 Wi-Fi 直连（免 Tailscale，推荐）**：开启 `--lan-tls` 后，仅绑定当前活跃的 RFC1918 私网 Wi-Fi IP（如 `192.168.1.12:8444`，拒绝 `0.0.0.0` 与公网 IP），使用自动生成的本机 ECDSA P-256 证书（`~/.keepwork-mcp/mobile-relay-lan.crt/.key`，`0600`），通过 Bonjour/mDNS（`_baifan-relay._tcp`）仅广播设备 ID、主机名与证书 SHA-256 指纹（不广播任何密钥）；Android/iOS 端强制 **SHA-256 证书固定（Certificate Pinning）** + **2 分钟一次性 6 位数字配对码**（`POST /v1/pair/create` 仅限回环调用，最多试错 5 次），离家后自动 Failover 至 Tailscale HTTPS 地址。
  - **异地 / Tailscale 私网**：Tailscale WireGuard 私网 + `tailscale serve --https=8443` + `Authorization: Bearer <pairingToken>`（恒定时间校验，配置文件权限 `0600`，永不打印到常规运行日志）。
- **工作区白名单**：手机端只能提交预先登记的 `workspaceId`（如 `keepwork`、`feiyu`），中继层忽略客户端传入的任意原始磁盘路径。
- **审批不静默绕过**：终端命令与文件修改审批原样推送到手机浮层由你点击「允许 / 拒绝 / 取消」。

## 同一 Wi-Fi 免 Tailscale / 零终端一键配对（推荐）

### 1. 开启 Mac 开机自启（一次性配置，以后重启无需再开终端）

```sh
# 1) 初始化配置并开启局域网固定证书 TLS（首次执行）
node apps/mobile-relay/src/cli.cjs init --lan-tls \
  --workspace keepwork:/Users/mark/Projects/Keepwork/keepworkExtension \
  --workspace feiyu:/Users/mark/Projects/Feiyu

# 2) 安装 macOS LaunchAgent（开机自动启动 keepwork-mcp 与 mobile-relay --lan-tls）
node apps/mobile-relay/src/cli.cjs autostart install

# 查看状态或卸载开机自启：
node apps/mobile-relay/src/cli.cjs autostart status
node apps/mobile-relay/src/cli.cjs autostart uninstall
```

> 若只想临时前台运行，也可执行 `bash apps/mobile-relay/scripts/up.sh` 或 `node apps/mobile-relay/src/cli.cjs start --lan-tls`。当 MacBook 切换 Wi-Fi 导致局域网 IP 变化时，服务会自动重新绑定并保持同一证书指纹。

### 2. 在 Android 端 AirDrop 式一键配对（Mac 不用开终端、手机不用输码）

1. 确保手机与 Mac 连在同一 Wi-Fi，打开 Android 端工作区右上角 **远程电脑**。
2. 在顶部「同一 Wi-Fi 附近 Mac（免 Tailscale 自动发现）」点击出现的 Mac（**一键请求配对**），手机会显示一个 6 位安全核对码。
3. Mac 桌面会自动弹出系统原生授权窗显示相同核对码，在 Mac 上点一下 **「允许连接」** 即可自动完成 SHA-256 证书固定配对与握手；若在无桌面环境（如 Linux 服务器），Android 会自动平滑切换为 6 位码手动配对（`node apps/mobile-relay/src/cli.cjs pair`）。

## 异地接入（可选 Tailscale HTTPS）

### 1. 启动本机 `keepwork-mcp`（Rust 或 Node 任选其一）

例如直接打开 Keepwork 桌面端，或运行：

```sh
node apps/vscode-extension/dist/cli.js
```

### 2. 初始化中继配置与项目白名单

```sh
node apps/mobile-relay/src/cli.cjs init \
  --workspace keepwork:/Users/mark/Projects/Keepwork/keepworkExtension \
  --workspace feiyu:/Users/mark/Projects/Feiyu
```

该命令会在 `~/.keepwork-mcp/mobile-relay.json`（`0600`）写入配对 Token、工作区白名单与 9 位 `Feiyu/` 角色默认后端路由，并打印推荐的 `tailscale serve` 命令与 Android 配置地址。

### 3. 启动中继并挂载 Tailscale 私网 HTTPS

```sh
node apps/mobile-relay/src/cli.cjs start
```

另开终端挂载 Tailnet HTTPS（仅你的私人 Tailnet 可访问，**不要**使用 `funnel`）：

```sh
/Applications/Tailscale.app/Contents/MacOS/Tailscale serve --bg --https=8443 http://127.0.0.1:8091
```

查看当前连接与后端就绪状态（检查 `codex` / `gemini(agy)` / `claude` 是否可用）：

```sh
node apps/mobile-relay/src/cli.cjs status
```

### 4. 在 Android / iOS 端配对

- **Android（`com.keepwork.mobile`）**：在工作区右上角点 **远程电脑** 填入 Tailscale HTTPS 地址与配对 Token，测试连接后点 **悬浮宠** 即可跨 App 派活；点浮层底部 **语音** 按钮可进入前台连续语音输入面板（支持连续追加、停顿自动派发与可选语音播报回复）。
- **iOS（`KeepWork Extension`）**：切到 **AI Pet** 标签页，点 **远程电脑 & 灵动岛同步** 填入同一 Tailscale HTTPS 地址与配对 Token（Token 仅存 iOS Keychain），开启「同步到灵动岛」后即可把电脑端 Codex / Antigravity 任务进度与待审批角标实时同步到灵动岛和锁屏卡片，同时支持 App 内前台连续语音输入。

## Phase 2 协议扩展（向后兼容 `keepwork-mobile-relay/v1`）

- `GET /v1/handshake` 新增能力声明：`capabilities.liveSummary`、`capabilities.voiceTurns`。
- `POST /v1/sessions/:id/turns` 新增可选字段 `inputMode`（`"text"` 或 `"voice"`，缺省兼容旧客户端）。
- `GET /v1/live-summary` 与 `GET /v1/live-summary/events`（NDJSON）：输出 ≤ 1 KiB 脱敏状态摘要（仅含角色名、后端、工作区名、阶段与安全短标题，不含原始对话、路径、命令参数或 Token），用于 iOS 灵动岛同步与跨设备状态联动。

## 自动化测试

```sh
node --test apps/mobile-relay/tests/*.test.cjs
```

## Codex 任务进度同步

手机通过握手中的 `capabilities.progressSync` 判断能否主动同步。中继检测到 MCP 声明 `agentProgressSyncApi: "v1"` 时，允许已配对的用户向 `POST /v1/sessions/:id/sync` 发送空对象 `{}`。该操作沿用原会话所有者及账号，仅读取已有任务的状态和历史。旧服务缺少能力时，客户端读取现有 GET 会话快照；身份验证失败和网络异常仍向用户报告。同步、重新连接或打开历史记录都不能触发提交任务。

快照中的可选 `progressSync.state` 取值为 `normal`、`delayed`、`recovering` 或 `partial`。模块仍以会话的 `status` 表示任务是否结束。事件流的 `cursor` 允许跳跃，订阅者读取最新完整快照。中断时缺少终态的工具显示为结果未确认。执行详情仅在解锁后的控制台显示，锁屏摘要只包含简短状态。

## 悬浮语音和会话归属（Relay 0.3.4）

- 握手返回 `capabilities.sessionTargetChecks` 时，接入和派发可附带 `workspaceId`、`roleId`、`backend` 与 `accountId`。目标不符会返回 HTTP 409 和 `TARGET_MISMATCH`。请刷新原会话并让用户重新选择。旧客户端仍能省略新增参数。
- `GET /v1/agents/codex/accounts` 从 MCP 的 `/agents/codex/accounts` 读取默认及命名账号。仅在握手声明账号能力时使用。显式审批策略须取自所选引擎的 `approvalModes`。Codex 使用 `on-request` 或 `read-only` 等该引擎声明的值。服务不支持时返回 501，不自动换账号或改策略。
- 会话列表和详情返回 `accountId`、`approvalMode`、`title`、`busy` 和 `archived`。原生线程的目录名只供显示。接入时，以 MCP 按所有者返回的正式会话、真实目录和已有工作区授权为准。
- 任务派发检查 `submission.requestId`、`submission.state` 及 `session.id`。缺少匹配回执或接收连接中断时，按 `acceptanceUnknown` 重新同步原会话。禁止自动换请求 ID 重发。核对 `lastSubmission` 时必须匹配请求 ID。
- 消息的 `final` 说明文本是否已定稿。恢复语音上下文还需手机端获得工作区授权，只使用完结、未截断、过滤后的问答对，排除执行日志及审批。

### 启用指定角色记忆

角色记忆默认为关闭。电脑所有者可在本机 `mobile-relay.json` 中加入以下字段并重启 Relay。示例 ID 需要对应已有的 `vault.json`。授权范围覆盖持有这台 Relay 配对凭据的设备，只添加允许共享的角色。

```json
{
  "voiceVaults": {
    "deepseek": {
      "userId": "usr_example",
      "characterId": "chr_deepseek_feiyu"
    }
  }
}
```

握手通过 `capabilities.scopedCharacterVault` 和 `voiceVaults` 声明可用的角色绑定。手机访问 `GET /v1/vault/context` 或写入 `POST /v1/vault/receipts` 时提供精确的 `roleId`、`userId`、`characterId`。无角色的旧版读取只会取得空内容。绑定不匹配时拒绝访问，不自动创建或选择其他角色。

`instructionsSummary` 只包含过滤后的角色设定。手机获得同意后，可在查询中同时附加 `workspaceId`、`sessionId`、`accountId`。中继核对会话后，仅在 `activeHandoffs` 中返回带有这三个相同字段的未完成交接。归属不明的旧交接保留在电脑。语音回执仅存必要摘要，普通聊天默认不写入。

## Mac 截图权限与撤销

配套使用中继 0.3.6 和 Rust MCP 0.2.293。可在 Mac 的「帮助 → 打开本地 MCP 面板 → 概览 → Mac 截图权限」中明确授权或关闭。开启后，获准接入的客户端可持续获取整个主显示器画面，直到撤销。macOS 系统屏幕录制授权和键鼠控制各自独立。

手机可以提交布尔值 `false` 撤销。手机请求开启将收到 403，缺失、冲突或非布尔值返回 400。事件流仅含审批元数据，获准时可从即时响应或当前状态读取预览。旧中继可能把请求转成授权，旧 Rust 在审批前后仍可能自行取图。两个组件需要一起更新。
