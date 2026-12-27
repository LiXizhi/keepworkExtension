# 千问办公 CLI 安装参考

这是产品运行时安装参考，不是独立 Skill。后端：`qwenwork`。
官方来源：[千问办公](https://qwenwork.cn/download)；核对日期：2026-12-27。

先查已有 CLI 路径和版本，只安装用户请求的平台。通过 Keepwork run_terminal 和现有确认流程执行；没有本机工具时不声称已安装。

- Windows：从[官方下载页](https://qwenwork.cn/download)安装或更新桌面客户端，再重新检测随附的 CLI。证据：official download。
- macOS：从[官方下载页](https://qwenwork.cn/download)安装或更新桌面客户端，再重新检测随附的 CLI。证据：official download。
- 版本：`qoderclicn --version`。
- 登录：`qoderclicn login`，由用户完成授权，不读取或复制凭据。

- 使用千问办公桌面版随附的 Qoder CLI CN。使用检测到的完整路径执行登录命令，桌面端登录和 CLI 授权可能不同，实际额度以 CLI 账号为准。
- 请勿安装 Qwen Code 或执行 qwen /auth。若找不到随附的 CLI，可在 MCP 进程环境中设置 KEEPWORK_QWENWORK_PATH 指向 qoderclicn 可执行文件。

安装后重新检测真实路径，验证握手、原生模型及真实请求；未登录、未测试不能报告通过。旧 GUI PATH 不代表安装丢失。
