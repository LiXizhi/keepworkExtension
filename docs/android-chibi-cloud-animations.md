# Android AI Chibi 云端动态动画方案与 Phase 1–2 实现规范

> 目标：在不增大 Android 安装包（`com.keepwork.mobile`，`cloud-debug.apk` 保持在 **~3.2–3.6 MB**）的前提下，通过**零体积本地微动效 + 云端动态下载 Animated WebP + 动态签名清单与多源分发 + 全生命周期状态机**，让 Android 端 AI Chibi 拥有持续、丰富、低内存、国内高速可用的动作体验。

---

## 1. 现状诊断（实测数据）

| 指标 | 当前离线测试包 (`:app`) | 当前云端轻量包 (`:cloud`) | 问题归因 |
| --- | --- | --- | --- |
| APK 体积 | **641 MB** | **3.2 MB** | `:cloud` 仅打包 9 张静态 PNG 头像（~500 KB）+ 索引清单 + `libkeepwork_mobile.so`（2.6 MB） |
| 基础日常状态动画（7 态） | 无 | **无** | 桌面端 `apps/aichat-rust/assets/ainiang/` 的 7 态（`idle / listening / thinking / speaking / happy / sleeping / error`，共 28 MB PNG）尚未接入 Android，平时全为静态头像 |
| 工作场景单文件体积 | ~721 KB（900 张合计 ~635 MB） | 721 KB 均价（实测 `claude/coding.webp` 943 KB） | 1536×1024 静态 12×8 Sprite Atlas 无法利用帧间冗余压缩 |
| 单动画解码内存 | **6 MB / 张** | **6 MB / 张** | `BitmapFactory.decodeStream` 将 1536×1024 ARGB_8888 整图常驻内存 |
| 云端下载源 | 无 | 仅 `raw.githubusercontent.com` | 国内移动网络易超时失败；`OverlayPetView` 异常被静默忽略，用户无感知且无法重试 |
| 触发覆盖率 | 仅图册预览 | 仅 6 类工具动作 & 命中关键词 | 待机、收音、思考、审批、完成、报错、待命休眠均调用 `stopAnimation()` 退回静态图 |
| 目录可更新性 | 需发版 | 需发版 | `scene-cloud.json` 随 APK 静态打包，`work-catalog.json` 通过 `include_str!` 编译进 `.so` |

---

## 2. 总体架构：4 层动画体系

```mermaid
flowchart TB
    subgraph APK["Android APK (≤ 3.6 MB, 零新增帧图)"]
        L0["L0 程序化微动效 (0 KB)<br/>呼吸 / 拖拽倾斜 / 松手果冻回弹 / 音量脉动 / 加载光环"]
        SM["统一状态机 (PetState)<br/>IDLE / LISTENING / THINKING / WORKING / WAITING_APPROVAL / SPEAKING / HAPPY / ERROR / SLEEPING"]
        Player["PetAnimView 统一播放器<br/>API 28+: ImageDecoder + AnimatedImageDrawable (<300 KB RAM)<br/>兼容回退: 1536×1024 Atlas Canvas + 静态首帧"]
        Cache["SceneCache v2<br/>Per-Hash Single-Flight 并发 + Pinned(16MiB) / LRU(96MiB)<br/>多源容灾 + Native SHA-256 校验"]
        Manifest["PetManifestStore<br/>内置基线 + 云端 ETag 热更新 + ECDSA P-256 验签"]
    end

    subgraph Cloud["云端与本机多源分发 (HTTPS Only)"]
        Relay["源 1（个人已配对优先）<br/>mobile-relay /v1/pet-assets/*<br/>Tailscale 私网直拉电脑本地实时转码缓存"]
        CDN["源 2（公网主源）<br/>国内高速 OSS/CDN<br/>/pet/v2/sha256/<ab>/<hash>.webp (immutable)"]
        Mirror["源 3（自定义镜像 / GitHub 兜底）<br/>用户自定义 HTTPS 镜像 → raw.githubusercontent.com"]
    end

    SM --> L0
    SM --> Player
    Player --> Cache
    Cache --> Manifest
    Cache --> Relay
    Cache --> CDN
    Cache --> Mirror
```

### 分层定位与体积预算

| 层级 | 内容 | APK 增量 | 云端体积（实测） | 拉取策略 |
| --- | --- | --- | --- | --- |
| **L0 程序化微动效** | 呼吸缩放、拖拽速度倾斜、松手回弹、点击弹跳、审批摇摆、麦克风音量脉动、休眠慢呼吸 | **0 KB** | 0 KB | 本地实时驱动，零延迟 |
| **L1 角色基础 7 态包** | `idle / listening / thinking / speaking / happy / sleeping / error`（160×160，16 帧，4 秒循环 Animated WebP） | **0 KB** | 单态 **~48 KB**，单角色 7 态 **~300–350 KB**（较桌面 PNG 降 78%–97.8%） | 选角/切角后立即后台静默预取（蜂窝允许），写入 Pinned 区不淘汰 |
| **L2 900+ 工作场景库** | 9 角色 × 100 工作动作 + 后续扩展动作（128×128，6 秒 Animated WebP） | **0 KB** | 8 fps (48 帧) **~250–290 KB**；16 fps (96 帧) **~500–560 KB**；流式解码内存 **< 300 KB** | Wi-Fi 预热当前角色 Top-8 高频动作 + 其余按需下载 + 96 MiB LRU |
| **L3 骨骼互动层（Phase 3 规划）** | Rive (`.riv`) 或 Spine 2D 骨骼皮肤包（视线跟随、摸头、实时口型、换装） | ~300–500 KB（仅渲染器） | ~100–300 KB / 角色 | 云端按角色下发，与 L2 复杂道具动图混排 |

---

## 3. 实测转码基准（`ffmpeg` + `img2webp`）

在当前仓库真实素材上的实测结果（macOS Apple Silicon，`libwebp` `img2webp`）：

| 素材 | 原桌面格式与体积 | 旧版移动静态图集 | 新版 Animated WebP 体积 | 相对旧版节省 | Android 解码内存 |
| --- | --- | --- | --- | --- | --- |
| `gpt/idle` (16 帧) | PNG 3072×192, **217 KB** | 未接入 | 160×160, `-lossy -q 80 -m 4`: **~48 KB** | **-78%** | **< 250 KB** |
| `claude/idle` (16 帧) | PNG 2560×1440, **2,250 KB** | 未接入 | 160×160, `-lossy -q 80 -m 4`: **48.7 KB** | **-97.8%** | **< 250 KB** |
| `gpt/coding` (6 秒场景) | 桌面 WebP, **2.2 MB** | 1536×1024 Atlas, **~721 KB**（最高 1.1 MB） | 128×128 8fps (48 帧): **282 KB**<br>128×128 16fps (96 帧): **562 KB** | **-61%** (8fps)<br>**-22%** (16fps) | **6 MB → < 300 KB** (-95%) |

### 转码与发布工具链

统一由 [scripts/prepare-cloud-pet-animations.cjs](../scripts/prepare-cloud-pet-animations.cjs) 提供：
- 支持按 `--core-only`（仅 9 角色 × 7 态 = 63 个核心动图）、`--roles <csv>`、`--actions <csv>`、`--all` 增量转码。
- 解码策略：**单次 `ffmpeg` 解码为原始 RGBA 流 → Node 内存切分帧 → `img2webp -min_size -lossy`**，避免循环重复解码整张大图。
- 输出内容寻址目录 `sha256/<前2位>/<sha256>.webp` 与 `manifest.v2.json`（可选 `--sign-key <ecdsa-p256-private.pem>` 生成签名封装）。

---

## 4. 云端动态清单协议（`manifest.v2.json`）与安全边界

### 4.1 协议结构

```json
{
  "schemaVersion": 2,
  "version": "2026.12.09.1",
  "generatedAt": "2026-12-09T08:30:00Z",
  "baseUrls": [
    "https://cdn.keepwork.com/pet/v2/sha256/"
  ],
  "fallbackBaseUrls": [],
  "roles": {
    "gpt": {
      "name": "小龙女 · GPT",
      "hotActions": ["coding", "debugging", "research", "writing", "testing", "review", "design", "planning"],
      "poses": {
        "idle": {
          "sha256": "<64-hex>",
          "bytes": 49198,
          "format": "webp_anim",
          "width": 160,
          "height": 160,
          "frames": 16,
          "durationMs": 4000,
          "tier": "core"
        }
      }
    }
  },
  "scenes": {
    "gpt/coding": {
      "sha256": "<64-hex>",
      "bytes": 288768,
      "format": "webp_anim",
      "width": 128,
      "height": 128,
      "frames": 48,
      "durationMs": 6000,
      "tier": "hot",
      "legacySha256": "<legacy-64-hex>",
      "legacyUrl": "https://raw.githubusercontent.com/..."
    }
  }
}
```

### 4.2 签名与完整性校验（零额外包体依赖）

- **公网 CDN 动态清单验签**：采用 **ECDSA P-256 (`SHA256withECDSA`)**（Android API 26+ 原生 `java.security.Signature` 与 Node `node:crypto` 均内置支持，无需引入第三方密码库，APK 增量 0 KB）：
  - 签名信封格式：`{ "payloadJson": "<canonical JSON>", "signatureAlg": "ecdsa-p256-sha256", "keyId": "kp-pet-v2", "signature": "<base64 DER>" }`。
  - 公网 URL 拉取的动态清单在验签通过前绝不生效；若无有效公钥或验签失败，安全回退到 APK 内置基线清单。
- **个人已配对 `mobile-relay` 通道**：已通过 HTTPS + Tailscale 私网 + 64 位 Bearer Token 认证，直接信任 `/v1/pet-assets/manifest`，同时每个下载文件仍强制执行：
  1. 严格 `https://`（禁止明文 HTTP 与 URL 内嵌凭据）；
  2. 单文件上限 ≤ 8 MiB；
  3. Native Rust `kw_scene_verify(path, sha256)` 逐字节摘要校验；
  4. 临时文件校验通过后 `ATOMIC_MOVE` 原子落盘。
- **向后兼容**：
  - 保留原有 `assets/docs/scene-cloud.json` 与 `assets/docs/work-actions.html`（iOS 与图册 WebView 零破坏）；
  - 新客户端连接旧版 `mobile-relay`（无 `capabilities.petAssets`）时自动优雅降级为 CDN / 自定义镜像 / GitHub 兜底源；
  - 旧客户端连接新版 `mobile-relay` 时忽略新增的 `capabilities.petAssets` 和 `workHint.pose` 字段，完全不受影响。

---

## 5. `mobile-relay` 本地加速源与动作推断扩充

### 5.1 本机素材只读中继接口（`apps/mobile-relay/src/petAssets.cjs`）

在 `GET /v1/handshake` 增补能力声明：`capabilities.petAssets: true | false`。

新增两条需 Bearer 鉴权的只读路由（严格绑定回环 `127.0.0.1:8091`，经用户私人 `tailscale serve` 暴露）：
- `GET /v1/pet-assets/manifest`：返回当前电脑本地可用素材的 `manifest.v2.json`（支持 `ETag` / `If-None-Match` 返回 `304`）。包含全部 9 角色 × 7 核心态（启动或首次请求按需转码缓存至 `~/.keepwork-mcp/pet-asset-cache/`）与 900 套工作场景索引。
- `GET /v1/pet-assets/sha256/:hash`：校验 `^[a-f0-9]{64}$` 且仅限已登记在服务端索引中的哈希（绝不拼接外部路径），命中本地缓存直接流式返回 `image/webp` + `Cache-Control: public, max-age=31536000, immutable`；未命中时实时转码、核验摘要后原子落盘并返回。

### 5.2 动作推断扩充（`apps/mobile-relay/src/compact.cjs`）

- 将原本仅有的 6 个动作映射扩充至 **25+ 常见研发与办公动作**：`version-control`、`debugging`、`profiling`、`testing`、`review`、`deployment`、`database-query`、`design`、`interface-prototype`、`slides`、`spreadsheet`、`localization`、`api-documentation`、`video`、`audio-mixing`、`retouching`、`analysis`、`scheduling`、`email`、`summarizing`、`writing`、`editing`、`research`、`coding` 等。
- `workHint` 增补显式状态字段 `pose`（`idle / thinking / working / waiting_approval / happy / error`），供移动端状态机直接驱动。

---

## 6. Android 端全生命周期状态机与渲染实现（Phase 1 + 2）

### 6.1 状态机流转（`PetState`）

| 状态 | 触发时机 | 播放的云端动画 | 叠加的 L0 微动效 |
| --- | --- | --- | --- |
| `IDLE` | 默认待机、任务结束后 | L1 `idle` 循环（空闲 30–45s 随机穿插一次轻动作） | 柔和呼吸律动 |
| `LISTENING` | `VoiceInputActivity` 开启麦克风收音 | L1 `listening` 循环 | 随麦克风分贝实时缩放脉动 |
| `THINKING` | 派发任务、AI 思考中（尚无具体工具动作） | L1 `thinking` 循环 | 轻柔上下悬浮 |
| `WORKING` | 命中工具调用或聊天关键词 | L2 对应 6 秒工作场景（`coding / debugging / ...`） | 切入轻微果冻弹跳 |
| `WAITING_APPROVAL` | 等待工具审批 | L1 `listening` / `thinking` + 橙色角标 | 周期轻晃提醒 |
| `SPEAKING` | `VoiceSessionController` TTS 播报回复 | L1 `speaking` 循环 | 说话节拍轻弹 |
| `HAPPY` | 任务完成（持续 4.5s）、保存文件成功、双击互动、切换角色 | L1 `happy` | 开心轻跳 + 挤压落地 |
| `ERROR` | 网络异常、执行失败（持续 5s） | L1 `error` | 水平阻尼抖动 |
| `SLEEPING` | `PetStandby` 本地待命或长时间无交互 | L1 `sleeping` 循环 | 4.2s 慢速深呼吸 |

### 6.2 关键 Android 模块设计

1. **`PetMotionController.java`**（L0 物理微动效）：统一驱动呼吸、拖拽速度倾斜、松手贴边果冻回弹、点击弹跳、审批晃动、错误抖动与语音分贝脉动，全程遵守 `ValueAnimator.areAnimatorsEnabled()`。
2. **`PetAnimView.java`**（统一双格式播放器）：
   - 检测 WebP 头 `VP8X` `ANIM` 标志位；
   - API 28+ 对 `webp_anim` 使用 `ImageDecoder.createSource(file)` + `AnimatedImageDrawable` 流式硬解播放（< 300 KB RAM）；
   - 自动兼容旧版 `1536×1024` 静态图集（Canvas 16fps 裁剪绘制）及 API 26–27 设备；
   - 内置静默首帧兜底、外圈柔和加载环及可见性暂停控制。
3. **`PetManifestStore.java`**（动态清单仓库）：管理内置基线、本地缓存远端清单、`ETag` 增量拉取、ECDSA P-256 验签、自定义 HTTPS 镜像地址配置及多源 URL 生成。
4. **`SceneCache.java` v2**（并发单飞缓存与预取）：
   - `ConcurrentHashMap<String, CompletableFuture<File>>` 按 hash 单飞去重，消除全局下载串行锁；
   - 双区缓存：`pinned/`（16 MiB，L1 7 态常驻不淘汰）+ `scenes/`（96 MiB LRU）；
   - 选角立即预取当前角色 L1 7 态；Wi-Fi 下静默预取当前角色 Top-8 常用场景；
   - 暴露缓存统计、手动预取、清理缓存与刷新清单 API。
5. **交互入口全面打通**：
   - `OverlayPetView` + `PetOverlayService` + `OverlayDragHelper`（拖拽物理倾斜 + 贴边回弹 + 全状态机 + 非静默错误状态同步）；
   - `WorkingPet`（入场即活、工作/保存/点击全反馈、重试与进度提示）；
   - `PetStandby`（本地待命播放 `SLEEPING` 动图；设置页新增「动画与缓存管理」面板）；
   - `VoiceInputActivity`（顶部头像升级为实时 `PetAnimView`，同步 `LISTENING` / 音量脉动 / `SPEAKING` / `THINKING` / `HAPPY` / `ERROR`）。

---

## 7. 演进路线

- **Phase 1（本次交付）**：L0 零体积物理微动效 + L1 7 态动图转码与接入 + `mobile-relay` 本地高速素材通道 + 全端（浮宠/工作区/语音/待命）状态机打通。
- **Phase 2（本次交付）**：Animated WebP 900 场景转码管线 + `ImageDecoder/AnimatedImageDrawable` 流式低内存播放器 + 动态清单 `manifest.v2.json`（ETag + ECDSA P-256 验签 + 多源故障转移）+ Single-Flight 分层缓存/Wi-Fi 预取/缓存管理 UI + `compact.cjs`/`scenes.rs` 动作分类扩充。
- **Phase 3（后续规划）**：引入 Rive (`.riv`) 骨骼层承接高互动微动作（摸头、眼神跟随、实时音频口型、服装配饰），与 L2 云端道具动图混排；上线公网正式 Keepwork CDN 域名并开启生产签名密钥轮换。
