# SSH 直连与 Keepwork 设备共享

在 AIChat 打开「云端会话 → 连接管理 → 连接电脑」。已知远端系统账号和地址时，选择「SSH 主机」。要把本机文件夹共享给其他设备或团队成员，选择「Keepwork 设备」。

## 外部 SSH 主机

连接方需要本地 Rust MCP 和系统 OpenSSH 客户端。远端只需有可达的 SSH 服务和可登录的系统账号，无需安装 Keepwork、交换申请码或配置共享目录。终端和文件均从本机直连远端，不经过 Keepwork 中继。

1. 点「添加 SSH 主机」，输入 `reader@studio.example`、`reader@studio.example:2222`、`reader@[2001:db8::1]:2222`，或粘贴 `ssh -p 2222 reader@studio.example`。默认端口是 22。也可点「从 SSH 配置选择」，核对本机配置中提取的地址、端口、系统用户名和私钥路径。
2. 如果希望本机记住密码，在「SSH 账号密码（选填）」填入远端系统账号的密码，点「保存主机」。可在高级设置中指定私钥路径，留空时使用 OpenSSH 默认密钥或 SSH Agent。展开主机探测会话，或点主机旁的「终端」「文件」时才会连接。
3. 首次连接时，请通过可信渠道向管理员核对主机指纹后再确认。已记录的指纹发生变化时，连接会被拒绝。终端和 SFTP 均可使用保存的密码。连接时手动输入的密码、私钥口令只用于本次登录。

macOS 将 SSH 密码加密写入本机文件，Windows 使用当前用户在本机的凭据管理器。升级后，原先使用 macOS 钥匙串的主机可以直接手动登录，也可以编辑主机，重新输入一次 SSH 账号密码并保存，启用文件存储。

编辑时密码框始终为空。保留原地址、端口和用户名时，密码留空可保留原值，输入新密码可更新，勾选「清除已保存的密码」可移除。点「保存主机」后生效。修改地址、端口或用户名会移除原密码。断开连接不清除密码，移除主机会一并清除密码。

凭据库无法访问时，保存会提示失败。登录时如果没有读到凭据或密码错误，可以按 OpenSSH 提示手动输入。需要交互式多因素认证的服务器请留空或清除保存的密码，按提示登录。旧版本或不支持凭据库的平台仍可手动登录。

| 入口 | 远端需要提供 | 可执行的操作 |
| --- | --- | --- |
| 主机名或「探测 SSH 会话」 | SFTP v3 子系统 | 探测当前 SSH 登录用户的 CLI 日志，在主聊天区查看。 |
| SSH 会话中的「发送」 | SSH exec，使用远端原生 CLI | POSIX 主机上续聊支持的 Codex、Claude Code、CodeBuddy 与 WorkBuddy 文字会话。 |
| 终端 | 交互式 SSH 登录和 PTY | 以该系统账号执行命令。命令可能修改或删除文件，断开连接无法撤销已执行的操作。 |
| 文件 | SFTP v3 子系统 | 从账号主目录开始，向上可到 SFTP 的 `/`。按远端权限浏览、预览、下载或上传新文件。单文件上限 8 MiB，上传不覆盖同名文件。 |

旧版专用密钥可能被服务器限制为仅执行 `keepwork-files-v1`。要使用终端或 SFTP，请选择具有对应权限的普通 SSH 凭据。既有只读授权不会自动获得终端或上传权限。

## Keepwork 设备

上方显示同账号和团队的设备，在线设备排在前面。点「添加设备」可粘贴已有的个人共享密钥或团队邀请。设备名称旁的「共享文件」和「远程终端」与侧栏入口使用同一套权限。连接断开、设备替换或账号切换后，旧面板的确认不能用于新连接。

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

## 兼容旧客户端的受限 SSH 文件服务

旧客户端的「浏览授权文件」使用专用公钥和固定命令。以下步骤仅供维护旧连接。普通 SSH 直连跳过本节。

1. 远端 macOS/Linux 机主提供支持 `restrict` 的 OpenSSH 服务和稳定路径下的 Rust MCP。连接方在旧界面生成 `KW-SSH-1:` 申请码或提供专用 Ed25519 公钥，私钥留在连接方。
2. 机主在旧版「设置本机 SSH 只读授权」核实申请人、目录和有效期（默认 24 小时，最长七天）。核对 `restrict,command="… --ssh-files-policy …" ssh-ed25519 …` 后，手动将受限公钥行追加到正确账号的 `~/.ssh/authorized_keys`。同一密钥不能另有无约束授权。策略归该 SSH 账号所有，权限 0600。
3. 连接方核实主机指纹并登记到系统 `known_hosts`，再通过旧客户端访问。只有旧版受限文件协议支持把 SSH 目录经中继共享给成员，须单独指定成员、目录、有效期并同意中继。

退出团队会停止后续中继交付。已安装的专用 SSH 公钥需由机主在「共享这台电脑的文件 → 管理已有授权」单独撤销授权或移除公钥行。已经复制或下载的文件无法远程收回。用直连界面重新保存主机会停止该主机旧的中继共享。

## 文件共享的数据流与隐私

```mermaid
flowchart LR
    V[查看者：本次同意中继] --> R[现有 Keepwork 中继]
    R --> H[主机 AIChat：验证真实成员及团队授权]
    H --> M[回环 Rust MCP：独立成员/目录/期限/同意校验]
    M --> L[本机已共享目录]
    M -->|旧版受限 SSH 共享| S[系统 OpenSSH：已核实主机密钥]
    S --> F[固定命令文件服务：受限目录与私有策略]
```

文件共享未使用终端的端到端加密通道。通过中继共享时，服务端技术上可以读取文件正文、名称及所传元数据，机主和查看者界面均明确说明这一点。本次没有修改中继服务器的留存策略，不能保证其不记录数据。

本机新代码不把文件正文自动写入聊天历史、模型上下文、localStorage、IndexedDB、应用日志或下载缓存。浏览器仅在当前面板内存和临时 Blob URL 中组装文件，关闭、导航或切换账号时清理 URL。后端只在内存保留有上限的只读快照；HTTP 请求与响应使用 `no-store`。用户主动点击下载后保存的文件归用户管理。SSH 配置仅存原生私有目录，成员看到的连接目录只含获准 ID 和显示名称，不暴露私钥路径或未共享目录绝对路径。

## 只读共享的权限和路径边界

实现分别位于 `apps/mcp-rust/crates/keepwork-mcp/src/ssh_files/` 和 apps 仓库 AIChat 的 `js/remote/remote_ssh_*.js`。不复用 `/fs/*`、本机全部工作空间、终端或 Agent 权限。

- AIChat 由已认证中继上下文产生 owner/actor/binding/relay，忽略请求自报身份。每次调用前后重新检查账号、连接和团队授权。
- Rust broker 逐次验证机主、成员、共享根、期限、中继同意和配置修订号。旧表单不能覆盖已更新或撤销的授权；异步返回前再次检查修订。句柄绑定账号、真实成员、peer、连接代次、profile、目录和权限修订。
- 远端策略按专用公钥隔离，逐请求及响应前重读策略。策略修改、到期、撤销、根目录替换均使旧快照不可继续读取。
- POSIX `openat` 按组件使用 `O_NOFOLLOW`，目录描述符固定父目录；读取完成后再核对当前路径对象及根目录身份。拒绝绝对/父级/混合分隔路径、编码歧义、软链接、硬链接、特殊文件。目录列表不展示链接或隐藏敏感项。
- 不允许整个 home、home 的上级、磁盘根或系统敏感根。所有点开头名称、常见私钥/凭据文件名及私钥后缀均拒绝。文件名过滤无法识别全部敏感内容，优先选专用共享目录。对能改动宿主文件系统或 SSH 配置的本机用户，本服务不宣称提供操作系统沙箱。
- 不提供写入、删除、任意 shell、PTY、端口/Agent/X11 转发、模型调用、归档或搜索接口。其他原有高权限工具仍遵循原有授权，文件功能不代表整机隔离。

## 协议与兼容

Rust `/health` 在系统 OpenSSH 可用时以 `sshFilesApi: "readonly-v1"` 声明旧版只读协议。本机临时目录使用独立的 `terminalRootsApi` 声明，旧版 Rust MCP 可通过 `export-list` 声明已有的目录能力。AIChat 在 `POST /ssh-files` 的 `profiles` 响应中识别 `sshDirectApi: "openssh-v1"` 后启用直连。缺少直连能力时，旧客户端可继续使用受限文件协议，AIChat 不会改用其他主机或本机终端。Node MCP 不提供 `/ssh-files`。两端可使用不同产品版本，普通聊天继续可用。

`POST /ssh-files` 仅在回环可用，必须有允许的 Origin，沿用可选 MCP Bearer 配对认证。机主通过 `profiles/save/remove/disconnect` 管理连接，通过 `export-list/export-create/export-revoke` 管理旧版目录授权。中继适配器只允许 `action: rpc` 的 `catalog/roots/list/open/read/close`，不能转发配置、SSH 终端或 SFTP 操作。

支持本机配置导入的 Rust MCP 在 `profiles` 中声明 `sshConfigApi: "hosts-v1"`。仅本机的 `{"action":"ssh-config-hosts","owner":"…"}` 返回 `hosts` 和可选 `partial`，不接受路径、成员或连接参数。只有点击导入时才读固定文件（最多 256 KiB），最多提供 128 个具名候选。仅提取简单 Host 段内的 HostName、User、Port 和单个 IdentityFile。未读取私钥内容，未调用 ssh -G，不执行命令，不展开通配默认值、Include 或 Match。含跳板、代理、自定义主机密钥文件或附加命令的段会跳过。遗漏设置时提示用户核对。导入后直连仍使用隔离配置并校验主机密钥。团队 catalog 和中继 rpc 不接受发现请求，也不返回配置路径。

### 本机直连

客户端只向本机提交已保存的 `owner`、`profileId`、`revision` 及操作参数。每个 JSON 请求上限 32 KiB。更改主机、断开或移除连接会关闭该配置的直连会话。禁止通过请求覆盖主机地址、指定其他可执行程序或附加命令行参数。

- `sshTerminal: true` 时可用 `direct-terminal` 携带 `cols`、`rows` 在 PTY 直接启动系统 SSH。后续输入、输出、调整窗口和关闭使用同一 Origin 的 `/terminal/sessions/:id` 接口。登录失败不会启动本地命令行。
- `direct-sftp` 以 `operation.method` 指定 `connect`、`answer`、`list`、`read`、`upload` 或 `close`。SSH 使用标准 SFTP v3 子系统。OpenSSH 通过临时的回环 SSH_ASKPASS 助手获取本次指纹确认或登录口令。确认必须匹配当前会话和问题编号。密码不会写入命令行、环境变量或配置文件。
- 会话绑定 Origin、机主、配置和修订号。SFTP 与直连聊天共用四个连接槽位。登录提示等待两分钟，SFTP 空闲五分钟自动关闭。目录最多列出 4096 项，跳过符号链接和特殊文件。上传按最多 16 KiB 的原始字节分块，收齐后独占创建文件。传输中断可能留下部分新文件，请检查远端后再操作。

### 会话探测

展开主机时，AIChat 使用机主独立的直连 SFTP 会话。确认登录后的响应可选返回 `readWindowVersion: 1`。仅在此时发送 `operation: {method: "read-window", path, tail}`。返回的 `data` 为 Base64，`truncated` 说明是否截断。文件开头最多 65,536 字节，尾部最多 2,000,000 字节。该操作沿用直连的机主、Origin、配置修订号和文件类型检查。普通 `read` 的 8 MiB 上限不变。目录项有修改时间时，`modifiedAt` 为 Unix 毫秒。旧客户端可忽略新增字段。旧服务仍可通过普通读取查看上限内的历史。

登录响应可选声明 `chatVersion: 1`。用户发送时，`direct-sftp` 的 `chat-connect` 为固定的 CLI 平台、原生 UUID 和 POSIX 工作目录建立独立 SSH exec 会话，沿用主机指纹、凭据库和 `answer` 登录流程。服务端仅接受一次 `chat-send` 文字提交，上限 16,000 个 UTF-8 字节，运行上限三分钟。路径、会话 ID 和文字从标准输入传递。服务端根据 CLI 返回的原生 ID 验证回复。CodeBuddy 和 Claude Code 使用无内置工具及仅显式 MCP 配置的无头模式，Codex 使用只读沙箱。断开、超时或无法确认结果时，客户端保留草稿并提示先刷新原会话。旧客户端可忽略该字段，此能力也不对团队 RPC 开放。

Keepwork 设备的会话目录可在「本账号的会话」中按设备打开。为兼容旧客户端，Rust MCP 仍将启动时生成的 `instanceId` 写入 `~/.keepwork-mcp/instance.json`，并在 `/admin/status` 返回。旧版 `ssh-session-source` 仅对已验证的同账号设备提供此标识。

AIChat 分页读取当前 SSH 登录用户主目录下的 Codex、Claude Code、CodeBuddy、WorkBuddy、Copilot CLI 标准日志。探测和查看历史只读取日志文字。收起主机时释放探测连接，活动的终端和文件窗口可以继续使用。

### 本机保存 SSH 账号密码

- 支持时，`profiles` 在 `sshDirectApi: "openssh-v1"` 之外返回 `sshPasswordApi: "system-v1"` 和当前机主的 `savedPasswordIds`。列表只说明哪些配置关联了凭据，读取列表不会打开凭据库。没有取回明文的接口。客户端在加载列表时固定本机服务地址与配对信息。两者发生变化时必须重新打开连接管理。
- `save-with-password` 只接受 `action`、`owner`、`profile`、`password` 四个字段。字符串表示设置或更新密码，长度为 1 至 1024 个 UTF-8 字节，保留首尾空格，拒绝换行、回车和 NUL。`null` 表示清除。普通 `save` 沿用原来的请求格式。结果不确定时，重新读取列表核对，不自动重试。
- `profiles.json` 保持原有字段。关联凭据时，修订号含两个随机标识，分别用于凭据查找和编辑冲突检测。凭据查找还绑定机主、配置 ID、主机、端口和远端用户。macOS 文件存储使用 `p2` 修订号前缀，旧服务可以读取主机配置并手动登录。新版 macOS 将原钥匙串的 `p1` 条目视为需要手动登录，旧条目留在系统钥匙串内。
- macOS 使用 AES-256-GCM，密文和随机生成的密钥保存在 MCP 数据目录的 `ssh-files-v1/.passwords/`，目录权限为 `0700`，文件权限为 `0600`。工作区 `/fs/*` 拒绝访问凭据文件或其目录。同时取得密钥文件和密文的进程可以读取密码，完整备份应按凭据处理。
- 只有协商成功且配置已关联密码时，`direct-terminal` 和 `direct-sftp` 的首次 `connect` 请求才带顶层 `useSavedPassword: true`。这类连接仅允许 OpenSSH 公钥和密码认证，避免将密码用于服务器自定义的交互提示。SSH_ASKPASS 只为匹配当前账号和主机的密码问题自动回答一次。不会扫描终端输出或往 PTY 输入密码。旧版只读 RPC 和团队共享不使用这些凭据。
- 终端的 `/output` 可额外返回 `sshPrompt`，含 `promptId`、`prompt` 和 `confirm`。通过 `direct-terminal-answer` 提交机主、配置 ID、修订号、`sessionId`、`promptId` 和 `answer`。指纹确认只接受用户明确提交的 `yes`。关闭终端时撤销待答问题。

### 旧版只读协议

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

设置下述测试环境变量后，可用 `cargo test --manifest-path apps/mcp-rust/Cargo.toml --lib ssh_files -- --include-ignored --skip native_credential_roundtrip` 一起运行标准 SSH 和旧协议测试。直连夹具 `tests/fixtures/direct_ssh.py` 使用临时主机密钥、口令和文件，验证 PTY 交互、指纹确认及变更拒绝、密码自动登录、手动重试、SFTP 读写、历史预览的归属检查和同名文件保护。本地 OpenSSH 子系统测试另验证大于 8 MiB 的日志可分段预览，普通下载仍拒绝超限文件。回显服务不执行命令。

macOS 常规测试使用临时目录中的真实加密文件，验证重开配置、权限、密文完整性、凭据归属和旧配置重新保存。其他平台的常规测试使用内存凭据库。Windows 可单独运行 `cargo test --manifest-path apps/mcp-rust/Cargo.toml --lib ssh_files::vault::native_credential_roundtrip -- --ignored`，该测试创建、读取并清理一条随机命名的临时系统凭据。

加密 SSH 线缆测试为显式 opt-in，避免默认测试依赖 Python：先在临时 venv 安装 Paramiko，并编译本地 keepwork-mcp，再设置 `KEEPWORK_SSH_TEST_PYTHON`、`KEEPWORK_SSH_TEST_BINARY`，运行上面的 lib 测试加 `real_ssh_broker -- --ignored`。测试专用构造器只覆盖 synthetic known_hosts 路径，生产配置没有跳过验证的入口。夹具仅监听 `127.0.0.1`，生成临时主机/访问密钥，真实 OpenSSH 连接实际 Rust stdio 服务；验证未登记主机密钥、错误访问密钥、目录过滤、句柄归属和读取中撤销。不是跨机器生产部署验收。

AIChat `remote-ssh-files` 配置执行新接口、现有远程会话合同、界面及模块检查。浏览器使用隔离账号/网络夹具；真实 CSS reset 下覆盖居中、设备 ID 传参、空状态、同意前零请求、文本不执行脚本、授权撤销和账号切换。日志记录在各仓库测试文档中。
