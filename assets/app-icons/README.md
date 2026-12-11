# 白饭军团 — 大肥鱼多表情 App 图标资源与远程轮换说明

本目录维护「白饭军团」跨端客户端（Android 正式包、Android 开发包、iOS、macOS/Windows 桌面端）的应用图标原图与多表情配置清单。

## 1. 预置表情清单（`manifest.json`）

| 表情 ID | 显示名 | 说明 | Android Alias | iOS Asset |
| --- | --- | --- | --- | --- |
| `default` | 糖醋大厨（默认） | 主安装图标（附图） | `.LauncherDefault` | `AppIcon` |
| `happy` | 开心送花 | 大肥鱼开心表情 | `.LauncherHappy` | `AppIconHappy` |
| `thinking` | 认真搬砖 | 大肥鱼敲代码表情 | `.LauncherThinking` | `AppIconThinking` |
| `sleeping` | 摸鱼打盹 | 大肥鱼睡觉表情 | `.LauncherSleeping` | `AppIconSleeping` |
| `cake` | 干饭吃蛋糕 | 大肥鱼吃蛋糕表情 | `.LauncherCake` | `AppIconCake` |
| `determined` | 加油鼓劲 | 大肥鱼鼓劲表情 | `.LauncherDetermined` | `AppIconDetermined` |

- Android 端（API 26+）采用单个 `drawable-nodpi` 324×324 WebP 自适应前景 + `mipmap-xxhdpi` 144×144 WebP 兼容图，每套新增表情仅占约 **20–40 KB**。
- 桌面端内置 192×192 PNG 表情包用于运行时动态切换 Dock / 托盘 / 窗口图标，每套仅约 **30–50 KB**。

## 2. 官网远程定期切换（已安装 App 无需重装）

客户端默认处于「跟随官网定期切换（`auto`）」模式，定期请求 `https://cdn.keepwork.com/keepwork/baifan/app-icon.json`（支持 `ETag` / `304`，可在各端设置或环境变量覆盖地址）：

```json
{
  "schemaVersion": 1,
  "activeIcon": "default",
  "campaign": "2026-12-baifan-launch",
  "updatedAt": "2026-12-11T08:00:00Z",
  "schedule": [
    {
      "id": "cake",
      "startAt": "2026-12-24T00:00:00+08:00",
      "endAt": "2026-12-26T23:59:59+08:00"
    }
  ]
}
```

- **定时生效**：优先匹配 `schedule` 中覆盖当前时间的条目，否则采用 `activeIcon`。
- **前向兼容**：老版本 App 收到未预置的新表情 ID 时会自动忽略并保持现有图标，不影响正常使用；离线或请求失败时静默保持原样。
- **用户优先**：用户一旦在应用设置/托盘中手动选定某个固定表情，即切换为手动模式，不再被远程配置覆盖，直到重新切回「跟随官网定期切换」。
- **平台行为**：
  - **Android**：通过 `<activity-alias>` 切换桌面图标；远程自动切换会延迟到 App 退至后台（`onStop`）时生效，避免打断当前聊天或语音。
  - **iOS**：通过 `UIApplication.shared.setAlternateIconName` 切换预置图标；切换时 iOS 系统会弹出原生确认提示。
  - **桌面端**：macOS 运行时即时更新 Dock 与托盘图标，Windows 更新窗口与托盘图标。

## 3. 官网发新包一键换图

替换默认安装图标或任意预置表情图后，执行以下命令即可一次性重新生成四端全部图标：

```bash
# 仅替换默认主图标（如官网下期新表情出包）
node scripts/generate-app-icons.cjs --default path/to/new-feiyu.png

# 替换指定预置表情槽位
node scripts/generate-app-icons.cjs --preset happy=path/to/feiyu-happy-1024.png

# 使用当前 assets/app-icons/expressions/ 全部重新生成
node scripts/generate-app-icons.cjs
```
