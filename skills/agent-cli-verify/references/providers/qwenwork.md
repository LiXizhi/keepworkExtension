# 千问办公 CLI 安装参考

这是产品运行时安装参考，不是独立 Skill。后端：`qwenwork`。
官方来源：[千问办公](https://qwenwork.cn/download)；核对日期：2026-12-28。

先查已有 CLI 路径和版本，只安装用户请求的平台。通过 Keepwork run_terminal 和现有确认流程执行；没有本机工具时不声称已安装。

- Windows：从[官方下载页](https://qwenwork.cn/download)安装或更新桌面客户端，再重新检测随附的 CLI。证据：official download。
- macOS：从[官方下载页](https://qwenwork.cn/download)安装或更新桌面客户端，再重新检测随附的 CLI。证据：official download。
- 版本：`qoderclicn --version`。
- [打开千问办公](https://qwenwork.cn/app)查看账号与用量。当前本机接入暂不支持该账号授权。

- Windows 10+ 和 macOS 14+ 可在 AIChat 连接窗口点击「自动安装」。从官网下载本机架构对应的已签名桌面安装包并安装到当前用户，随后重新检测随附的 CLI。手动安装或更新仍可使用官方下载页。
- Keepwork MCP 可检测桌面版随附的 Qoder CLI CN。千问办公账号连接暂未开放，积分请在千问办公设置的「订阅和用量」查看。
- 如需指定安装检测路径，可在 MCP 进程环境中设置 KEEPWORK_QWENWORK_PATH 指向 qoderclicn 可执行文件。

安装后重新检测桌面版安装状态。
