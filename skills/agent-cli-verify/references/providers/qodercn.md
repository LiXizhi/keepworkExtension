# Qoder CN CLI 安装参考

这是产品运行时安装参考，不是独立 Skill。后端：`qodercn`。
官方来源：[Qoder CN](https://docs.qoder.cn/cli/installation)；核对日期：2026-12-28。

先查已有 CLI 路径和版本，只安装用户请求的平台。通过 Keepwork run_terminal 和现有确认流程执行；没有本机工具时不声称已安装。

- Windows：从 `https://static.qoder.com.cn/qoder-cli-cn/install.ps1` 下载临时脚本，检查当前官方内容后用 PowerShell 执行。证据：documented。
- macOS：从 `https://static.qoder.com.cn/qoder-cli-cn/install.sh` 下载临时脚本，检查当前官方内容后用 bash 执行。证据：documented。
- 版本：`qoderclicn --version`。
- 登录：`qoderclicn login`，由用户完成授权，不读取或复制凭据。

- 中国站官方脚本安装原生 Qoder CLI CN，无需 Node.js 或 npm。macOS 提供 arm64 和 x64。Windows 由官方脚本按系统选择适用的 x64 或 ARM64 原生包。
- macOS 常见入口为 ~/.local/bin/qoderclicn。Windows 用户目录为 %USERPROFILE%\.qoder-cn\bin\qoderclicn\qoderclicn.exe。可用 KEEPWORK_QODERCN_PATH 指定独立 qoderclicn。
- 在中国站完成 Qoder CN 账号授权，再检测 ACP 连接和模型。用量和额度可在交互终端用 /usage 查看，退出用 /logout。
- 国际站 Qoder 和原千问办公的聊天记录可在原会话查看。使用 Qoder CN 请新建会话。

安装后重新检测真实路径，验证握手、原生模型及真实请求；未登录、未测试不能报告通过。旧 GUI PATH 不代表安装丢失。
