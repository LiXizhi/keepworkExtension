---
name: paracraft-cmd
description: Find and run common Paracraft slash commands on the selected desktop or Web client, and verify the effect.
---

# 帕拉卡 CMD 技能

这里的 CMD 是帕拉卡引擎的斜杠命令，不是 Windows CMD 或 PowerShell。先核对客户端、世界与用户授权。

1. **查语法**：先用已绑定客户端的 `command_catalog({name:"goto"})`；按用途搜索用 `query` 或 `category`，全量用 `nextOffset` 翻页。旧引擎没有目录时，读取同一客户端的官方 `paracraft-cmds.md` 或下列已验证用法。目录只表示已注册，平台、游戏模式、权限或插件仍可能限制执行。
2. **执行**：AIChat 网页工具调用 `paracraft_run_command({command:"/..."})`；AIChat 桌面专用入口调用 `paracraft_desktop({action:"run_command",params:{command:"/..."}})`；独立 MCP 调用 `paracraft_cli({action:"run_command",clientId,params:{command:"/..."}})`。每次只发一条命令。桌面会话只可执行该入口支持的命令；不要拿 Web、终端或裸 MCP 绕过限制。
3. **验收**：命令回执只说明引擎接受调用。用场景读回、代码读回或新截图验证实际结果；超时先读状态，不盲重试。

## 常用任务

- **移动主角**：用 `get_scene_info({anchor:"player"})` 读方块坐标。`/goto x y z` 或 `/tp x y z` 是传送；落地后再次读坐标。`/walk x y z` 依赖调用实体，必须验证确实改变了主角位置，不能把传送、宠物或演员移动报告为步行。
- **放置方块**：先 `/mode edit` 并检查位置已加载、为空或明确可覆盖；用 `/setblock x y z CodeBlock`（219）或 `/setblock x y z Lever`（190）。用 `query_scene` 或 `read_scene_object` 复查坐标、ID 和数据。`/mode edit` 不是保存或解除权限。
- **运行真实代码方块**：先读写并回读源码；`update_code_block` 不执行代码。给相邻拉杆供电时，先读拉杆数据，再对**拉杆**坐标执行 `/activate x y z`，不对代码方块直接调用。地面朝向测试中，`5 → 13` 表示打开。代码里用 `log("hello")` 写日志、用 `cmd("/tip -duration 10000 hello")` 显示演示输出；激活后立即截新图。
- **时间天气**：`/time now` 查询；`/time 0` 设正午。`/rain 5`、`/snow 5 10` 设置效果；对应的 `/rain 0`、`/snow 0` 停止。查看实际画面并按需恢复。这些命令需由所选入口提供执行能力。
- **世界生命周期**：新建、切换、保存优先使用结构化世界工具；不要用斜杠命令跳过确认。只在用户要求时保存，不把本地保存等同于发布。
