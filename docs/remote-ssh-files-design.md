# SSH 只读文件：首版实现与部署

更新于 2026-12-30。代码已实现，尚未发布。只读列表、预览、下载分别受目录、成员、有效期和中继同意约束。没有改 KeepworkSDK、中继服务端、SSH 服务配置或用户的 authorized_keys。

## 入口与部署

在 AIChat 打开「云端会话 → 连接管理 → 连接电脑」。上方显示同账号和团队的设备，在线设备排在前面。点「添加设备」可粘贴已有的个人共享密钥或团队邀请。设备名称旁的「共享文件」和「远程终端」与侧栏入口使用同一套权限。连接断开、设备替换或账号切换后，旧面板的确认不能用于新连接。

设备行的文件夹用于查看已授权的共享文件。本机尚无共享时直接进入目录选择，也可从「连接管理 → 共享这台电脑的文件」进入。支持 `localShareApi: members-v1` 的本机服务可把选定目录只读共享给自己的其他设备或指定成员。双方明确同意通过 Keepwork 中继传输，受已有设备访问权限、目录授权和有效期约束。普通共享无需设置 SSH。

终端图标（`>_`）独立发起交互式终端申请。同账号设备或已有写权限的团队成员可以申请。机主核对账号和连接码后，选择本次访问范围。双方必须支持 `scoped-terminal-v2`，旧的无范围终端协议无法连接。机主可以随时断开。每次申请独立授权，断线后不自动恢复。

- 默认「仅访问指定目录」，初始不勾选目录。机主可选 1 至 8 个目录。AIChat 只解释 `ls`、`pwd`、`cd`、`cat`、`help`、`clear` 和 `exit`，虚拟根目录只列选中的名称。此模式不启动系统 shell，不向对端提供本机绝对路径、文件句柄或授权 ID。已共享目录逐次验证 `local:` 授权的成员、根和有效期。临时目录单独授权，不进入普通文件共享列表。
- 机主选择「完全访问」并额外勾选风险确认后，AIChat 才可为远程申请在回环 `/terminal/sessions` 新建 PTY。对方能以本机服务的系统账号执行任意命令及读写共享目录外的文件。断开不撤销已执行的命令或保证终止独立后台任务。普通文件共享、会话内容和模型工具的权限独立管理。

Windows 上的「仅访问指定目录」和「共享这台电脑的文件」均支持本机 NTFS 盘上的子文件夹。机主可从已共享给申请人的目录中选择，也可为本次终端临时添加文件夹。这两种本机授权均无需安装 OpenSSH。目录联接、符号链接、其他重解析点、文件硬链接和备用数据流不在授权范围内。Windows Rust MCP 在 `export-list` 返回 `localShareApi: "members-v1"` 和 `sshExportSupported: false`，外部 SSH 文件服务端仍由 macOS/Linux 提供。

### 仅限本机的临时目录接口

支持临时目录的 Windows、macOS 和 Linux Rust MCP 在 `/health` 和 `POST /ssh-files` 的 `export-list` 响应中声明 `terminalRootsApi: "readonly-v1"`。下列动作仅供机主页面调用，复用 Origin 和配对校验。团队中继的 `rpc` 不接受这些动作，也不能把临时授权当作文件配置。请求均带 `owner`、`member`、`sessionId`，拒绝额外字段。缺少能力时不自动改为完全访问。

| 动作 | 参数及作用 |
| --- | --- |
| `terminal-roots-create` | 机主选中的绝对路径数组 `roots` 和毫秒截止时间 `expiresAt`。打开并固定目录，返回 `grantId`。仅驻留内存，同时最多 16 份，最长 30 分钟。 |
| `terminal-roots-read` | `grantId`、目录序号 `index`、相对路径 `path`、`method`。相对已打开的父目录逐级查找，拒绝越界、链接和敏感路径。读前后核对授权和目录身份。`list` 最多返回 128 条，`cat` 仅返回不含 NUL 的 UTF-8 文本，最多 64 KiB。 |
| `terminal-roots-revoke` | 使用 `grantId` 撤销并丢弃在途结果。会话结束时机主主动撤销，进程内另有过期清理。 |

### 外部 SSH 主机

「连接电脑」下方列出已保存的 SSH 主机。点「浏览授权文件」只打开所选主机。展开「更多操作」可检查、编辑、断开或移除连接。首次添加的流程参考 [Codex 的主机选择及配置发现](https://learn.chatgpt.com/docs/remote-connections)。Keepwork 的外部 SSH 只运行受限文件服务，普通 SSH 登录权限本身不提供此服务。

1. 已部署受限服务并登记主机指纹时，点「添加 SSH 主机」，输入 `reader@studio.example`、`reader@studio.example:2222`、`reader@[2001:db8::1]:2222`，或粘贴 `ssh -p 2222 reader@studio.example`。页面只解析地址字段，拒绝额外选项和命令。默认端口为 22，名称与私钥路径可在高级设置中更改。
2. 也可点「从 SSH 配置选择」，核对从本机 `~/.ssh/config` 提取的直连地址、系统用户名、端口及密钥路径。缺少用户名时在 `@` 前补全。选择只填表，点「保存并检查连接」才保存并发起连接。旧版服务不会显示配置导入，手动添加和已保存连接继续可用。
3. 首次部署时，机主需在 macOS/Linux 上安装 Rust MCP 到稳定的绝对路径，并提供可达的 OpenSSH 服务。此功能不会自动启用 SSH、修改防火墙、暴露 MCP 端口或建立反向隧道。
4. 没有专用密钥时，发起连接的 macOS/Linux 电脑可展开「申请 SSH 授权」，生成并复制申请码给机主。私钥保存在本机。关闭页面后可恢复同一份申请。也可通过高级设置使用已有密钥。
5. 机主打开「连接电脑 → 设置本机 SSH 只读授权」，核实申请人并选好目录，粘贴申请码或从高级选项提供专用 Ed25519 公钥。点「创建只读授权」，核对生成的 `restrict,command="… --ssh-files-policy …" ssh-ed25519 …` 公钥行，手动追加到正确账号的 `~/.ssh/authorized_keys`。勿保留同一密钥的无约束授权行。二进制和策略路径必须持续有效，策略归该 SSH 账号所有、权限 0600。系统 OpenSSH 需支持 `restrict`。授权默认 24 小时，最长七天。
6. 连接方独立核实服务器指纹并登记到系统 known_hosts。按第 1 步添加连接，或用已保存主机的「检查连接」重试。同机测试可用 `127.0.0.1`。
7. 新连接默认私有。需中继分享时，从已保存主机选择「编辑连接与授权」，显式允许中继、指定 Keepwork 用户名和有效期，再选择目录。改名保留准确截止时间。更换主机、账号、端口或密钥后，原共享停止，保存后需重新选择授权。成员仍须通过团队或账号会话授权，并在每次查看时同意中继。断开 SSH 使当前传输失效，仍在有效期内的长期共享可通过编辑或移除连接取消。

访问申请用 `KW-SSH-1:` 标识，其余部分是专用 SSH 公钥的 Base64 表示。机主创建并安装受限授权后，申请对应的本机私钥才能用于访问该目录。直接 SSH 忽略用户 ssh_config，使用已登记的主机密钥，只执行固定 `keepwork-files-v1`。远端 forced command 转入本程序的专用 stdio 模式。

直接 SSH 公钥授权与团队授权是两个层次：退出团队立即阻止后续中继交付；已安装的专用 SSH 公钥需在“撤销目录授权”中独立撤销，或由机主移除。已经显示、复制或下载到查看者的数据无法远程收回。

## 数据流与隐私

```mermaid
flowchart LR
    V[查看者：本次同意中继] --> R[现有 Keepwork 中继]
    R --> H[主机 AIChat：验证真实成员及团队授权]
    H --> M[回环 Rust MCP：独立成员/目录/期限/同意校验]
    M --> S[系统 OpenSSH：已核实主机密钥]
    S --> F[固定命令文件服务：受限目录与私有策略]
```

文件共享未使用终端的端到端加密通道。通过中继共享时，服务端技术上可以读取文件正文、名称及所传元数据，机主和查看者界面均明确说明这一点。本次没有修改中继服务器的留存策略，不能保证其不记录数据。

本机新代码不把文件正文自动写入聊天历史、模型上下文、localStorage、IndexedDB、应用日志或下载缓存。浏览器仅在当前面板内存和临时 Blob URL 中组装文件，关闭、导航或切换账号时清理 URL。后端只在内存保留有上限的只读快照；HTTP 请求与响应使用 `no-store`。用户主动点击下载后保存的文件归用户管理。SSH 配置仅存原生私有目录，成员看到的连接目录只含获准 ID 和显示名称，不暴露私钥路径或未共享目录绝对路径。

## 权限和路径边界

实现分别位于 `apps/mcp-rust/crates/keepwork-mcp/src/ssh_files/` 和 apps 仓库 AIChat 的 `js/remote/remote_ssh_*.js`。不复用 `/fs/*`、本机全部工作空间、终端或 Agent 权限。

- AIChat 由已认证中继上下文产生 owner/actor/binding/relay，忽略请求自报身份。每次调用前后重新检查账号、连接和团队授权。
- Rust broker 逐次验证机主、成员、共享根、期限、中继同意和配置修订号。旧表单不能覆盖已更新或撤销的授权；异步返回前再次检查修订。句柄绑定账号、真实成员、peer、连接代次、profile、目录和权限修订。
- 远端策略按专用公钥隔离，逐请求及响应前重读策略。策略修改、到期、撤销、根目录替换均使旧快照不可继续读取。
- POSIX `openat` 按组件使用 `O_NOFOLLOW`，目录描述符固定父目录；读取完成后再核对当前路径对象及根目录身份。拒绝绝对/父级/混合分隔路径、编码歧义、软链接、硬链接、特殊文件。目录列表不展示链接或隐藏敏感项。
- 不允许整个 home、home 的上级、磁盘根或系统敏感根。所有点开头名称、常见私钥/凭据文件名及私钥后缀均拒绝。文件名过滤无法识别全部敏感内容，优先选专用共享目录。对能改动宿主文件系统或 SSH 配置的本机用户，本服务不宣称提供操作系统沙箱。
- 不提供写入、删除、任意 shell、PTY、端口/Agent/X11 转发、模型调用、归档或搜索接口。其他原有高权限工具仍遵循原有授权，文件功能不代表整机隔离。

## 协议与兼容

Rust `/health` 在系统 OpenSSH 可用时公布 `sshFilesApi: "readonly-v1"`。本机临时目录使用独立的 `terminalRootsApi` 声明。旧版 Rust MCP 可通过 `export-list` 提供已有的目录能力，旧 Node MCP 不实现 `/ssh-files`。AIChat 按能力启用目录功能，原有聊天不受影响，两端可使用不同产品版本。

`POST /ssh-files` 仅回环：必须有允许的 Origin，沿用可选 MCP Bearer 配对认证，JSON 请求最大 32 KiB。机主 action 为 `profiles/save/remove/disconnect/export-list/export-create/export-revoke`；中继适配器只允许 `action: rpc`，方法 `catalog/roots/list/open/read/close`。不能转发配置操作。

支持本机配置导入的 Rust MCP 在 `profiles` 中声明 `sshConfigApi: "hosts-v1"`。仅本机的 `{"action":"ssh-config-hosts","owner":"…"}` 返回 `hosts` 和可选 `partial`，不接受路径、成员或连接参数。只有点击导入时才读固定文件（最多 256 KiB），最多提供 128 个具名候选。仅提取简单 Host 段内的 HostName、User、Port 和单个 IdentityFile。未读取私钥内容，未调用 ssh -G，不执行命令，不展开通配默认值、Include 或 Match。含跳板、代理、自定义主机密钥文件或附加命令的段会跳过。遗漏设置时提示用户核对。导入后直连仍以隔离配置、固定命令和严格主机验证运行。团队 catalog 和中继 rpc 不接受发现请求，也不返回配置路径。

支持生成访问申请的 macOS/Linux Rust MCP 在本机 `profiles` 响应公布 `identityApi: "managed-v1"`。`identity-prepare` 接收本机 `owner` 和 UUID `requestId`，使用系统 `ssh-keygen` 生成每份申请的独立密钥，返回 `publicKey` 和 `identityFile` 路径。该配置操作沿用本机接口的 Origin 和可选配对认证。重试同一 UUID 返回原密钥，`existingOnly: true` 只读取已有结果，缺失时返回 `ssh-identity-missing`。密钥存储在 `ssh-files-v1/.identities/` 的私有目录，最多 128 份。已保存的连接继续使用既有的 `identityFile` 字段。SSH 服务设置、`authorized_keys` 和主机指纹由机主和连接方各自管理。

SSH 固定命令 `keepwork-files-v1`。JSONL stdio 支持 `hello/roots/list/open/read/close`，`hello.sshFilesVersion:1`，拒绝未知操作和影响权限的未知参数。单文件 8 MiB、分块 4096 字节、每页 12 条、目录扫描 4096 项、相对目录深度 24、快照空闲 60 秒、每个 SSH 进程最多四个快照；broker 最多四个连接和十六个传输。错误只返回有界代码，不回传 SSH stderr、策略路径或根外内容。Windows 可作为系统 OpenSSH 客户端，受限文件服务端首版只支持 macOS/Linux；尚未完成 Windows 实机验证。

SSH 原生配置在 MCP 数据目录的 `ssh-files-v1/`，不在工作空间或 Git 仓库。HTTP 不增加 MCP 模型工具，不修改全局终端 deny-list。

## 参考与验证

参考 [LiXizhi/protected-codex-proxy](https://github.com/LiXizhi/protected-codex-proxy) 的固定入口、目录登记和默认拒绝形式，以及其权限说明。没有复制代理代码；其原生模式沿用机主权限，不足以充当团队文件隔离。

可重复的原生检查：

```sh
cargo test --manifest-path apps/mcp-rust/crates/keepwork-mcp/Cargo.toml --lib ssh_files
cargo test --manifest-path apps/mcp-rust/crates/keepwork-mcp/Cargo.toml --test ssh_files
```

加密 SSH 线缆测试为显式 opt-in，避免默认测试依赖 Python：先在临时 venv 安装 Paramiko，并编译本地 keepwork-mcp，再设置 `KEEPWORK_SSH_TEST_PYTHON`、`KEEPWORK_SSH_TEST_BINARY`，运行上面的 lib 测试加 `real_ssh_broker -- --ignored`。测试专用构造器只覆盖 synthetic known_hosts 路径，生产配置没有跳过验证的入口。夹具仅监听 `127.0.0.1`，生成临时主机/访问密钥，真实 OpenSSH 连接实际 Rust stdio 服务；验证未登记主机密钥、错误访问密钥、目录过滤、句柄归属和读取中撤销。不是跨机器生产部署验收。

AIChat `remote-ssh-files` 配置执行新接口、现有远程会话合同、界面及模块检查。浏览器使用隔离账号/网络夹具；真实 CSS reset 下覆盖居中、设备 ID 传参、空状态、同意前零请求、文本不执行脚本、授权撤销和账号切换。日志记录在各仓库测试文档中。
