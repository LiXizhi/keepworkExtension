# Leio 私有 BUMI API

Leio 网页可以调用本机 Rust Keepwork MCP 的 BUMI HTTP 接口。接口默认关闭，通过本机配对启用，独立于 MCP 工具列表和 Agent Skill。蓝牙连接、动作执行和摄像头由 Windows 或 macOS 上的 AIChat 桌面端持有。

## 本机配对

1. 准备两把独立的随机密钥，每把是 32 字节随机数的 64 位十六进制表示。
2. 在 AIChat 桌面端和 Rust MCP 进程启动环境中设置相同的 `KEEPWORK_BUMI_HOST_KEY` 和 `KEEPWORK_BUMI_HOST_PORT`。端口应为未占用的本机端口，例如 `18089`。这把密钥只用于本机进程间通信。
3. 在 Rust MCP 进程启动环境中设置 `KEEPWORK_BUMI_BROWSER_KEY` 和 `KEEPWORK_BUMI_BROWSER_ORIGIN`。Origin 填 Leio 页面的精确来源，例如 `http://localhost:5173`，或部署在 Keepwork 下的 HTTPS 来源。重启已运行的桌面端和 daemon 以加载改动。
4. 在桌面端登录 Keepwork，打开 Bumi 控制窗口，连接机器人并勾选本次连接授权。视觉调用前开启要使用的摄像头，在预览中确认已选中机载前摄或现场摄像头。撤销授权或断开连接后，该次授权失效。
5. 在 Leio 页面内让操作者输入网页配对密钥，保存在当前页面内存。请求使用 `Authorization: Bearer <网页配对密钥>` 和 `Content-Type: application/json`。生产页面也使用操作者配对，密钥无需进入前端构建产物。

## 控制

`POST http://127.0.0.1:8089/private/bumi/v1/control`

以 `crypto.randomUUID()` 生成任务 ID，并用同一 ID 查询状态、补充选择或停止。

| 操作 | JSON 请求 |
| --- | --- |
| 开始 | `{"operation":"start","taskId":"<UUID>","command":"前进"}` |
| 查询 | `{"operation":"status","taskId":"<UUID>"}` |
| 补充选择 | `{"operation":"clarify","taskId":"<UUID>","command":"靠门的那位"}` |
| 停止任务 | `{"operation":"stop","taskId":"<UUID>"}` |
| 停止当前机器人 | `{"operation":"stop"}` |

返回任务的 `status`，以及可用时的 `message`、`taskId`。`accepted` 表示桌面已接收，最终状态需继续查询。支持桌面课堂已有的动作口令，例如单步前进、后退、转向、握手、挥手和打招呼。连续步进继续使用课堂摄像头预检，可在同次授权中先调用视觉接口取新帧。底层动作仍由桌面的前台、蓝牙、任务和场地检查约束。请求超时或连接中断时，用原任务 ID 查询，避免重新执行动作。

## 视觉与模型

`POST http://127.0.0.1:8089/private/bumi/v1/vision`

```json
{"prompt":"查看 Bumi 眼前桌面上有几只杯子，只返回数量。"}
```

桌面端从当前 Bumi 摄像头取一张新图，并使用当前 Keepwork 登录调用视觉模型。成功时仅返回 `{"text":"2"}`。网页只提交提示词，摄像头数据经桌面端提交给 Keepwork 模型，网页和 MCP daemon 均无需接收图像。模型结果作为文本返回，视觉调用本身不会执行机器人动作。

设置缺失时接口返回 HTTP 404，来源或密钥错误返回 403 或 401，旧桌面端或桌面端未启动时返回 503。已到达桌面的请求可能返回 `status: "unavailable"` 或 `status: "failed"`，例如连接授权未启用、摄像头未就绪或模型请求失败。
