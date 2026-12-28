# 千问办公 CLI 维护参考

后端 ID：`qwenwork`。官方安装来源：[千问办公](https://qwenwork.cn/download)。
安装说明最后人工核对：2026-12-28；该日期不代表所有系统的真实运行通过。

先读现有 CLI 路径和版本，复用可用安装。用户要求安装/更新本平台时，
通过已提供的 Keepwork `run_terminal` 和现有确认流程操作本机；检查请求
本身不安装其他平台。没有本机工具时说明前提，不声称浏览器已经执行。

## 安装与更新

- Windows：从[官方下载页](https://qwenwork.cn/download)安装或更新桌面客户端，再重新检测随附的 CLI。证据：official download。
- macOS：从[官方下载页](https://qwenwork.cn/download)安装或更新桌面客户端，再重新检测随附的 CLI。证据：official download。
- 检查版本：`qoderclicn --version`；安装后旧 GUI PATH 可能尚未刷新，
  先检查常见安装目录，不为此重复安装。
- [打开千问办公](https://qwenwork.cn/app)查看账号与用量。当前本机接入暂不支持该账号授权。
- 更新：沿用原安装渠道核对官方稳定版，再执行对应包管理器更新；先记录旧版本与回退方法。

- Windows 10+ 和 macOS 14+ 可在 AIChat 连接窗口点击「自动安装」。从官网下载本机架构对应的已签名桌面安装包并安装到当前用户，随后重新检测随附的 CLI。手动安装或更新仍可使用官方下载页。
- Keepwork MCP 可检测桌面版随附的 Qoder CLI CN。千问办公账号连接暂未开放，积分请在千问办公设置的「订阅和用量」查看。
- 如需指定安装检测路径，可在 MCP 进程环境中设置 KEEPWORK_QWENWORK_PATH 指向 qoderclicn 可执行文件。

## 维护验证

安装检测命令为 `qoderclicn`。
核对官方下载、安装后检测和官方账号入口。检查 AIChat 和 MCP 是否阻止使用 Qoder 授权及额度，
并确认既有 AIChat 会话可打开。分别记录安装证据和账号接入状态。

共享验证流程见仓库 `skills/agent-cli-verify/SKILL.md`。
全平台开发流程见 [维护 Skill](../../SKILL.md)。
