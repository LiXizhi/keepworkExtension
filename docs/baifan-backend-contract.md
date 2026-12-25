# 白饭军团（Baifan）自建前后端与客户端契约文档

本文档定义白饭军团完全脱离 Keepwork 服务端与账号体系后的统一前后端接口契约，供 **Fly.io 后端服务**、**白饭军团 Web 前端**、**Cloudflare Pages / R2 CDN** 与本仓库五大客户端（`apps/aichat-rust`、`apps/mcp-rust`、`apps/ai-pet-android`、`apps/ai-pet-ios`、`apps/mobile-relay`）并行开发与联调。

---

## 1. 统一域名与品牌配置中心

所有客户端的域名、端口、App ID、URL Scheme、本地目录均收敛于仓库根目录 [`brand.config.json`](../brand.config.json)：

| 配置项 | 当前占位值 | 实际部署替换方式 |
| --- | --- | --- |
| `web.chatEntryUrl` | `https://chat.baifan.app` | 替换为你的 Cloudflare Pages / Fly.io 前端主域名 |
| `web.allowedOrigins` | `["https://chat.baifan.app"]` | 与前端域名严格一致（不可配置 `*`） |
| `api.defaultBaseUrl` | `https://api.baifan.app/v1` | 替换为你的 Fly.io API 网关地址（含 `/v1`） |
| `api.allowedOrigins` | `["https://api.baifan.app"]` | 与 API 网关 Origin 严格一致 |
| `cdn.origin` | `https://cdn.baifan.app` | 替换为你的 Cloudflare R2 自定义域名 |
| `speech.endpoint` | `wss://rtc.baifan.app/speech?asr_format=pcm&asr_rate=16000` | 替换为你的 Fly.io 语音 WebSocket 网关地址 |
| `local.mcpPort` | `18099` | 本地 MCP 守护进程固定端口（与 Keepwork `8089` 隔离） |
| `local.mcpHomeDirName` | `.baifan-mcp` | 本地配置/凭证目录（`~/.baifan-mcp`） |
| `local.mdnsServiceType` | `_baifan-relay._tcp` | 局域网 Bonjour/mDNS 服务类型 |

> 切换为正式域名时，只需修改根目录 `brand.config.json` 与 `apps/aichat-rust/src-tauri/capabilities/default.json` 中的 `remote.urls`（以及 `assets/app-icons/manifest.json` 的 `remoteConfigUrl`），重新编译各端即可。运行 `node scripts/check-brand-config.cjs` 可校验配置完整性与零 Keepwork 硬编码残留。

---

## 2. 认证与账号服务（Fly.io API）

- **基础前缀**：`https://api.<your-domain>/v1`
- **认证机制**：`Authorization: Bearer <access_token>`（RS256/HS256 JWT，Access Token 建议 15m~2h，Refresh Token 7~30d）。

### 推荐接口清单

| 方法与路径 | 说明 | 请求体 / 响应要点 |
| --- | --- | --- |
| `POST /v1/auth/register` | 邮箱 / 手机号注册 | 请求：`{ email\|phone, password\|code, nickname }`；响应：`{ accessToken, refreshToken, expiresIn, user }` |
| `POST /v1/auth/login` | 密码或验证码登录 | 请求：`{ identifier, password\|code }`；响应：`{ accessToken, refreshToken, expiresIn, user }` |
| `POST /v1/auth/refresh` | 刷新 Access Token | 请求：`{ refreshToken }`；响应：`{ accessToken, refreshToken, expiresIn }` |
| `POST /v1/auth/logout` | 吊销 Refresh Token | 请求：`{ refreshToken }`；响应：`{ ok: true }` |
| `GET /v1/auth/me` | 查询当前用户信息与额度 | 响应：`{ id, nickname, avatarUrl, plan, quota }` |
| `GET /v1/auth/oauth/:provider/start` | 可选第三方登录（Google/Apple/微信） | 桌面壳自动放行 `brand.config.json` 中 `web.authPopupHosts` 与 `web.authPopupPaths`（`/login`、`/auth`、`/oauth`、`/sso`）作为应用内弹窗 |

---

## 3. AI 模型网关契约（行业标准 OpenAI Chat Completions 协议）

移动端已有的 KeepWork 图文路由、自建网关迁移顺序与模型选型见[白饭语音与看屏架构](baifan-voice-vision-architecture.md)。本节描述自建接口，不能据此推断现有手机端的上游模型。

本仓库 `apps/mcp-rust` 已升级为**默认使用标准 OpenAI Chat Completions 协议**（`api.modelProtocol = "openai"`），可直接对接 OpenRouter、DeepSeek、Qwen/通义、Kimi/Moonshot、GLM/智谱、MiniMax、OpenAI、LiteLLM、New-API、One-API 或你自建的 Fly.io 中转网关。

### 3.1 端点与请求头

- **URL**：`POST {apiBaseUrl}/chat/completions`（例如 `https://api.baifan.app/v1/chat/completions`）
- **Headers**：
  - `Authorization: Bearer <user_access_token>`
  - `Content-Type: application/json`

### 3.2 请求体（Request Body）

```json
{
  "model": "default",
  "stream": true,
  "messages": [
    { "role": "system", "content": "..." },
    { "role": "user", "content": "帮我看看当前目录有哪些文件" },
    {
      "role": "assistant",
      "content": null,
      "tool_calls": [
        {
          "id": "call_01",
          "type": "function",
          "function": {
            "name": "list_dir",
            "arguments": "{\"path\":\".\"}"
          }
        }
      ]
    },
    {
      "role": "tool",
      "tool_call_id": "call_01",
      "name": "list_dir",
      "content": "README.md\nsrc/"
    }
  ],
  "tools": [
    {
      "type": "function",
      "function": {
        "name": "run_terminal",
        "description": "...",
        "parameters": {
          "type": "object",
          "properties": { "command": { "type": "string" } },
          "required": ["command"]
        }
      }
    }
  ],
  "tool_choice": "auto"
}
```

> **关于 `localTools` 的淘汰与兼容说明**：
> - 原 Keepwork 私有协议通过非标字段 `localTools` 结合私有接口 `/core/v0/gpt/chat` 传递工具定义，仅 Keepwork 网关能识别。
> - 新版 `apps/mcp-rust` 默认使用标准 `tools` + `tool_choice: "auto"`，**全面兼容所有支持 OpenAI 协议的主流模型与聚合网关**（OpenAI / Claude via OpenRouter / Gemini via OpenRouter / DeepSeek / Qwen / Kimi / GLM / MiniMax）。
> - 客户端解析 SSE 流时同时支持：
>   1. 标准 `choices[0].delta.tool_calls`（按 `index` 增量拼接 `id` / `function.name` / `function.arguments`，仅在 `finish_reason === "tool_calls"` 且参数严格解析为合法 JSON Object 时才触发执行，拒绝截断/半截参数误执行）；
>   2. 兼容推理模型的 `choices[0].delta.reasoning_content`（安全隔离，不混入正文与工具参数）；
>   3. 保留 DSML 文本工具调用兜底解析（适配未原生返回 `tool_calls` 的部分开源/国产模型）。
> - 如遇极少数历史兼容场景，前端可在 Presence 上报中显式传 `modelProtocol: "keepwork"` 回退旧协议（默认不开启）。

### 3.3 流式响应（SSE Response）

- `Content-Type: text/event-stream`
- 每帧格式：`data: {"choices":[{"delta":{"content":"...","reasoning_content":"...","tool_calls":[...]},"finish_reason":null}]}\n\n`
- 结束帧：`data: [DONE]\n\n`

### 3.4 模型列表接口（供 Web 前端展示模型选择器）

- `GET /v1/models`
- 响应：`{ "data": [{ "id": "deepseek/deepseek-chat", "label": "DeepSeek V3", "supportsTools": true, "supportsVision": false, "supportsReasoning": false }] }`

---

## 4. 白饭军团业务数据与云同步（Fly.io API + Postgres/SQLite + R2）

| 能力域 | 建议接口 | 说明 |
| --- | --- | --- |
| 角色 / 分身配置 | `GET/POST/PUT/DELETE /v1/personas` | 同步角色设定、绑定的模型、外观预设、音色偏好 |
| 会话与消息历史 | `GET/POST /v1/conversations`<br>`GET/POST /v1/conversations/:id/messages` | 替代 Keepwork 云端聊天记录与多端同步 |
| 文件与图片上传 | `POST /v1/files/presign` | Fly.io 校验 JWT 后签发 Cloudflare R2 限时预签名 PUT URL（避免大文件经过 Fly.io 流量中转）；返回 `{ uploadUrl, publicUrl, key, expiresIn }` |
| 日历与提醒（可选） | `GET/POST/DELETE /v1/reminders` | 替代 Keepwork 日历提醒接口 |

---

## 5. 云端实时语音识别 WebSocket 契约（Fly.io Voice Gateway）

本节限定为桌面遥控器语音输入。移动端的双向通话还涉及看屏授权、语音合成、插话取消和播放回执，见[移动端通话方案](baifan-voice-vision-architecture.md)。

桌面端遥控器语音输入（`apps/aichat-rust/src-tauri/src/remote_voice/asr.rs`）直连：

- **默认地址**：`brand.config.json` -> `speech.endpoint`（例如 `wss://rtc.baifan.app/speech?asr_format=pcm&asr_rate=16000`）
- **可选覆盖环境变量**：
  - `BAIFAN_SPEECH_ENDPOINT`：允许覆写 `wss://`（或开发期 `ws://127.0.0.1` / `ws://localhost`）地址
  - `BAIFAN_SPEECH_TOKEN`：可选 Bearer 鉴权（客户端将附带 `Authorization: Bearer <token>` 握手头；服务端可对接阿里云 Paraformer / 火山引擎豆包 ASR / Deepgram / OpenAI Realtime）

### WebSocket 帧协议

1. **连接建立后服务端下发就绪帧**（Text JSON）：
   ```json
   { "type": "ready" }
   ```
2. **客户端上行音频帧**（Binary）：
   - 原始 16kHz、单声道、16-bit signed little-endian PCM（PCM16LE），约每 80~200ms 一帧。
3. **服务端实时下发增量识别结果**（Text JSON）：
   ```json
   { "type": "asr", "text": "帮我打开", "done": false }
   ```
4. **客户端松开语音键发送结束帧**（Text JSON）：
   ```json
   { "type": "asr_end" }
   ```
5. **服务端下发最终完整文本**（Text JSON）：
   ```json
   { "type": "asr", "text": "帮我打开项目目录", "done": true }
   ```
6. **错误帧**（Text JSON）：
   ```json
   { "type": "error", "message": "upstream asr unavailable" }
   ```

---

## 6. Cloudflare R2 静态分发与热更新清单契约

仓库提供零依赖发布工具 [`scripts/lib/r2-release.cjs`](../scripts/lib/r2-release.cjs)，支持 AWS SigV4 上传至 R2、公开 CDN SHA-256 校验、Cloudflare 缓存刷新以及 ECDSA P-256 清单签名。

### 6.1 R2 对象路径规范

| 资产类型 | R2 Key（公开访问前缀 `https://cdn.<domain>/`） | Cache-Control 建议 |
| --- | --- | --- |
| 桌面壳更新清单 | `baifan/desktop/<target>/latest-client.json` | `public, max-age=60` |
| 桌面壳安装包 | `baifan/desktop/<version>/<filename>` | `public, max-age=31536000, immutable` |
| Rust MCP 运行时清单 | `baifan/mcp-rs/<platform>-<arch>.json` | `public, max-age=60` |
| Rust MCP 运行时压缩包 | `baifan/mcp-rs/<version>/<platform>-<arch>.zip` | `public, max-age=31536000, immutable` |
| 动态 App 图标配置 | `baifan/app-icon.json` | `public, max-age=300`（配合 ETag/304） |
| 宠物动作清单（ECDSA 签名） | `baifan/pet-assets/manifest.v2.json` | `public, max-age=300`（配合 ETag/304） |
| 宠物 WebP 动画分片 | `baifan/pet-assets/sha256/<hh>/<sha256>.webp` | `public, max-age=31536000, immutable` |

### 6.2 桌面壳清单 `latest-client.json` 结构

```json
{
  "schemaVersion": 1,
  "product": "baifan-desktop",
  "version": "0.2.200",
  "target": "macos-universal",
  "publishedAt": "2026-12-12T00:00:00Z",
  "installer": {
    "url": "https://cdn.baifan.app/baifan/desktop/0.2.200/Baifan_0.2.200_universal.dmg",
    "sha256": "<64-hex>",
    "size": 12345678
  }
}
```

### 6.3 Rust MCP 清单 `<platform>-<arch>.json` 结构

```json
{
  "schemaVersion": 2,
  "product": "baifan-mcp-runtime",
  "engine": "rust",
  "platform": "macos",
  "arch": "arm64",
  "version": "0.2.84",
  "commit": "<40-hex-git-sha>",
  "builtAt": "2026-12-12T00:00:00Z",
  "url": "https://cdn.baifan.app/baifan/mcp-rs/0.2.84/macos-arm64.zip",
  "sha256": "<64-hex>",
  "size": 4567890
}
```

### 6.4 宠物动作签名清单 `manifest.v2.json`（ECDSA P-256 Envelope）

```json
{
  "signatureAlg": "ecdsa-p256-sha256",
  "payloadJson": "{\"schemaVersion\":2,\"version\":\"2026.12.12\",\"baseUrls\":[\"https://cdn.baifan.app/baifan/pet-assets/sha256\"],\"roles\":{...},\"scenes\":{...}}",
  "signature": "<base64-der-ecdsa-signature>"
}
```

- 将生成的 ECDSA P-256 公钥（SPKI DER Base64）写入 `brand.config.json` 的 `cdn.petAssetsPublicKeySpki` 后，Android/iOS 客户端即可在无电脑中继时直接安全拉取并验签 R2 上的动态动作包。

---

## 7. 白饭军团 Web 前端对接桌面/移动端桥接指南

改版后的白饭军团前端（部署在 `brand.web.chatEntryUrl`）无需改动即可直接复用本仓库的原生能力：

1. **本地 MCP 守护进程探测与调用**
   - 探测：`GET http://127.0.0.1:18099/health`（端口可由 `window.__AICHAT_DESKTOP_BOOTSTRAP__?.mcpPort ?? window.__BAIFAN_MOBILE_BRIDGE__?.mcpPort ?? 18099` 动态读取，避免硬编码）。
   - 正常返回：`{ ok: true, name: "baifan-mcp", runtimeEngine: "rust", runtimeProduct: "baifan-mcp-runtime", modelProtocol: "openai", ... }`。
   - 前端登录成功后，通过 `POST http://127.0.0.1:18099/agents/presence` 上报：
     ```json
     {
       "ownerKey": "<stable-user-id-hash-32+chars>",
       "apiBaseUrl": "https://api.baifan.app/v1",
       "token": "<user-jwt-access-token>",
       "model": "default",
       "modelProtocol": "openai"
     }
     ```
     本地分身（Persona）后台执行任务时，将自动用该 `apiBaseUrl` + `token` 调用你的 Fly.io `/v1/chat/completions`。
2. **桌面壳 Bridge v1 (`window.aichatDesktop`)**
   - 桌面壳仅向顶层且 URL 严格匹配 `brand.web.chatEntryUrl`（或本地开发源）的页面注入只读冻结对象 `window.aichatDesktop`（`version: 1`）。
   - 提供本地文件夹授权（`pickFolder` / `roots` / `file`）、原生终端（`terminal`）、悬浮宠物联动（`publishPetState` / `onPetCommand`）、截图授权、版本更新查询与安装。
3. **首屏就绪信号（推荐）**
   - 前端首屏挂载完成后，在 `document.documentElement` 设置 `data-workbench-ready="true"`，桌面壳会立即平滑显示主窗口并移除启动过渡样式。
