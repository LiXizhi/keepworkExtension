# SSH 只读文件：首版实现与部署

日期：2026-12-29。代码已实现，尚未发布。只读列表、预览、下载分别受目录、成员、有效期和中继同意约束。没有改 KeepworkSDK、中继服务端、SSH 服务配置或用户的 authorized_keys。

## 入口与部署

在 AIChat 云端会话中，点击设备行右侧的终端图标（`>_`）即可打开该设备的「SSH 只读文件」。如果这是本机且还没有连接，可以选择「共享这台电脑的文件」或「连接另一台电脑」。在存放文件的电脑上选第一个，在发起连接的电脑上选第二个。也可以从「连接管理 → SSH 文件连接与授权」进入。机主先部署受限服务，再保存连接。保存连接默认关闭团队共享。

1. 在被访问的 macOS/Linux 主机安装本次 Rust MCP 二进制，放到稳定的绝对路径。主机须已提供可达的 OpenSSH 服务。此功能不会自动启用 SSH、打开防火墙、暴露 MCP 端口或建立反向隧道。
2. 在该主机登录 AIChat，打开「共享这台电脑的文件」。选择专用共享子目录或填写其绝对路径，再输入连接方的专用 **Ed25519 公钥**和有效时间（最多七天）。显示名称默认取文件夹名，目录 ID 自动生成。创建成功后，窗口会展示需要安装的配置。
3. 创建后检查生成的 `restrict,command="… --ssh-files-policy …" ssh-ed25519 …` 公钥行，由机主手动安装到正确 SSH 账号的 authorized_keys。使用专用密钥，勿保留同一密钥的无约束授权行。命令中的二进制和策略路径必须持续有效，策略归该 SSH 账号所有、权限 0600。系统 OpenSSH 需支持 `restrict`。
4. 在发起 SSH 的机器上，预先独立核实服务器指纹并登记到系统 known_hosts。首版不提供跳过主机验证、自动信任新指纹、密码保存或首次信任弹窗。认证使用现有系统密钥/SSH Agent，或表单中的专用私钥绝对路径；私钥字节不会进入浏览器和中继。
5. 在「连接另一台电脑」填写真实主机地址、端口、SSH 用户和密钥路径，再点「保存并检查连接」。如果两端都在同一台电脑，安装授权后可点「用本机地址继续设置」，将地址预填为 `127.0.0.1`。如检查失败，可以从已保存连接单独重试。首版忽略用户 ssh_config，不支持 SSH 别名、ProxyJump 或自定义命令。直接 SSH 只执行固定 `keepwork-files-v1`，远端 forced command 转入本程序的专用 stdio 模式。
6. 如需中继分享，编辑已保存的连接，展开「共享给 Keepwork 成员」，明确勾选允许中继、指定 Keepwork 用户名和到期时间，再从该连接选择目录。成员还须通过现有团队/账号会话授权，团队聊天读写权限不会自动授予文件权限。
7. 查看者每次打开远程面板，都须同意本次中继转发提示。机主可以编辑授权、关闭中继、移除连接、撤销远端目录授权。断开 SSH 使当前传输失效，但不取消仍有效的长期共享设置。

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

现有中继没有端到端加密。使用中继时，其服务端技术上可以读取文件正文、名称及所传元数据；机主和查看者界面均明确说明这一点。本次没有修改中继服务器的留存策略，不能保证其不记录数据。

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

Rust `/health` 在系统 OpenSSH 可用时公布 `sshFilesApi: "readonly-v1"`。旧 Node MCP 不公布且不实现此接口；新页面将错误限制在 SSH 面板，原有聊天不受影响，不要求相同产品版本，也不把默认 Rust 改回 Node。

`POST /ssh-files` 仅回环：必须有允许的 Origin，沿用可选 MCP Bearer 配对认证，JSON 请求最大 32 KiB。机主 action 为 `profiles/save/remove/disconnect/export-list/export-create/export-revoke`；中继适配器只允许 `action: rpc`，方法 `catalog/roots/list/open/read/close`。不能转发配置操作。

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
