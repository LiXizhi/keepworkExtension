# AIChat presence

`/health` reports `aichatPresenceApi: "post-sse-v1"`. New AIChat clients use `POST /aichat/presence?stream=1`: register the current page/login in memory, then keep one SSE response open with secret-free 25-second heartbeats. Login remains in the request body, never the URL or response. Each live MCP session has at most one presence stream; disconnect and daemon shutdown clean up streams while retaining the latest remembered login. Existing Origin/live-session validation is unchanged.

Legacy `POST /aichat/presence` still returns `{ remembered: true }` for older clients. New AIChat clients fall back to the existing periodic POST when the capability is absent. Update/restart the MCP runtime and refresh AIChat to use streaming. Verify with `node --test scripts/aichat-presence.test.cjs`.

# Browser Dashboard

Open `http://127.0.0.1:8089/dashboard` (or `/`) while the daemon is running.
The dashboard refreshes service status, connected clients, and paginated tool history every two seconds.
Overview shows the MCP application version, bundle build time (in the browser's local time zone), Git commit,
server host (VS Code/Cursor extension, Local Helper, standalone or AIChat Desktop NodeRuntime),
host version when reported, entry/executable paths, Node.js version, OS/architecture and start time.
The service API version is shown separately from the application version. Missing metadata is marked as unavailable.
Product builds and development watch rebuilds stamp their own package version, commit and UTC build time into the bundle;
restarting a daemon does not change that build time. Update/rebuild and restart the running daemon to see source changes.
`/health` and `/admin/status` share `runtimeVersion`, `runtimeCommit`, `runtimeBuiltAt`, `hostKind` and optional `hostVersion`;
the executable/entry paths and Node.js environment are only added to the admin response.
It also offers Copy MCP URL, Open AIChat, and Stop service with confirmation.
When authentication is enabled, enter the pairing token from `~/.keepwork-mcp/token`; it stays in page memory only.
Start/restart, workspace configuration, and the integrated terminal remain in VS Code or Local Helper.
The dashboard uses the existing admin APIs and does not start another server.
The **AI 对话** tab lazily embeds `https://keepwork.com/chat` with `chat=new&persist=0` and a local
`/dashboard/skills/keepwork-mcp-assistant/SKILL.md` Skill. Switching tabs retains the in-memory chat;
refreshing the dashboard resets it. The chat fills the area beside the sidebar without an extra heading or toolbar. The Skill explains MCP and guides actions
through existing AIChat tools and confirmations, without forwarding the dashboard pairing token.
Keepwork login, local-network browser permission and AIChat MCP pairing may be required.
The sidebar separates Overview, History, Clients, Paracrafts and Developer > API docs;
each view has a shareable hash URL (for example `/dashboard#history`). History is loaded only in its own view.
Developer > Tools & skills lists searchable built-in MCP tools, skills and skill references, with descriptions and expandable input schemas/resource URIs. Developer > API docs contains HTTP authentication notes, parameters and JavaScript fetch examples. Both views use `/admin/api-docs` and have separate filters; the catalog is directly accessible at `/dashboard#tools-skills`.
The server generates this catalog from structured definitions in `src/mcp/apiDocs.ts`, the live Paracraft action set,
and runtime integration availability. Add HTTP endpoint definitions there when adding new routes. Tool and packaged-skill metadata is read through the same runtime's `tools/list` and `resources/list` registrations without executing tools, reading skill bodies or creating HTTP client sessions; the dashboard assistant skill is included as well.
Run `node --test scripts/dashboard.test.cjs` for HTTP tests. With a running unauthenticated development daemon and Edge installed,
run `node --test scripts/dashboard-browser.test.cjs` for browser validation (`DASHBOARD_URL` overrides the default URL).

# Windows Desktop Control

The `computer_use` MCP tool adds Windows primary-screen computer use with revocable native session approval, a capture-excluded screen outline, and a **Take Back Control** button. Permission must be renewed after revocation or two idle minutes. See [scope, setup, privacy and validation](docs/computer-use.md). It does not provide unattended or secure-desktop control.

# Keepwork Extension Repository

This repository contains the shared Keepwork MCP runtime and its separately packaged applications.

AIChat can use the local Rust MCP and system OpenSSH to open a remote terminal or browse and transfer files with SFTP. Expand a saved host to preview supported CLI histories over SFTP or view the full session list from a matching online AIChat device signed in to your account. On macOS and Windows, you can save an SSH account password in Keychain or Credential Manager for both connections. The remote computer only needs a normal SSH account and the corresponding server features. Keepwork device shares and legacy read-only connections retain separate access controls. See [setup, privacy, limits and tests](docs/remote-ssh-files-design.md).

## Repository layout

- `src/core` and `src/mcp`: shared local capabilities and MCP server
- `apps/vscode-extension`: Second brain(keepwork) for VS Code/Cursor, embedded CLI launcher and VSIX packaging
- `apps/local-helper`: Windows tray helper and unified MCP + local-model installer packaging
- `apps/aichat-desktop`: Windows/macOS AIChat window, native folder grants and PTY, independently updated MCP; see [desktop setup and releases](apps/aichat-desktop/README.md)
- `apps/local-model-runtime`: staged Windows x64 model service bundled only by Local Helper; never part of the VSIX
- `apps/mcp-runtime`: standalone NodeRuntime for Windows x64 and macOS arm64/x64; [build and automatic CDN release](apps/mcp-runtime/README.md), [external download contract](docs/node-runtime-cdn.md)

Each application owns its manifest, dependencies, entry points, tests and build output. Applications may import the shared root source, but they do not import each other.

After a CDN release, open **GitHub Actions → the workflow run → Summary** to find clickable download links with the version, platform, file size and SHA-256. Links are recorded after upload and CDN verification succeed; fixed URLs may be overwritten by later releases. For builds without CDN publication, download the files from the run's **Artifacts** section.

The VS Code extension provides only editor and MCP capabilities on port `8089`. The Windows x64 KP Local Helper installer provides the same MCP service on `8089` and supervises the separate local-model process on `18089`. A model change therefore requires a Local Helper version increase and a complete Helper update.

The VS Code extension, **Second brain(keepwork)**, is your digital brain powered by LLM wiki and tools. Its embedded [AIChat](https://keepwork.com/chat) workspace puts a personal second brain at the center of AI assistance, with knowledge workflows and HTML tools for students, teachers and everyday tasks. It also connects to Keepwork projects and runs a **local MCP daemon** for terminal, file and other local capabilities. Its Marketplace ID remains `Xizhi.keepwork`.

## Features

### VS Code Copilot: automatic MCP and Paracraft skill discovery

On current VS Code versions, activating Keepwork registers the **Keepwork** MCP
server with Copilot through the native MCP server definition provider. Copilot
discovers and connects to it when chat needs MCP tools; no `.vscode/mcp.json` or
manual URL/token setup is required. The connection starts or attaches to the same
loopback daemon used by AIChat and uses its configured port and authentication.
VS Code retains control of server trust, tool permissions and disabled tools.
Only changes to connection settings invalidate discovery; unrelated preferences
leave the advertised server in place. Concurrent startup and connection requests
share one daemon startup. This editor integration supplies MCP tools to Copilot;
AIChat's `copilot` backend separately uses Copilot CLI and its native model catalog.

The extension also contributes the packaged **paracraft-create** Agent Skill,
including its references and examples. Ask Copilot in agent mode to “使用
paracraft-create 创建一个本地世界并搭建小亭子”. Copilot can load the skill when
relevant and operate Paracraft through `paracraft_cli`.

`keepwork.mcp.connectCopilot` defaults to `true`; set it to `false` to stop
advertising the MCP server to Copilot. `keepwork.mcp.enableHttp=false` also removes
it. Older editors without the native MCP API retain the existing extension
features and can configure MCP manually. Agent Skill discovery requires a VS Code
version with `chatSkills` support and enabled Agent Skills.

### Clone Repository from Keepwork
1. Press `Ctrl+Shift+P` → **Keepwork: Clone Repository**
2. Enter a Keepwork URL (e.g. `https://keepwork.com/{owner}/{repo}/...`)
3. The repository is cloned via VS Code's built-in Git (`https://git.keepwork.com/{owner}/{repo}`)

### Open in Keepwork
1. Right-click a file in the Explorer
2. Select **Open in Keepwork**

### Local MCP server (AIChat)

The extension starts **at most one** daemon on `http://127.0.0.1:8089`, even if many VS Code windows are open. Extra windows attach to the same process. Closing a window does **not** stop the daemon (AIChat tabs may still be using it).

Status bar: `Keepwork MCP` (plus client count). Hover for a summary; click for clients and call history (paged; the panel does not load the full log at once).

**Tools**

| Tool | Purpose |
|------|---------|
| `run_terminal` | Run a shell command under the workspace root (AIChat asks you to confirm) |
| `grep_files` | Search file contents under the root |
| `mcp_status` | Report root, port, pid, ripgrep |
| `web_search` | Search the public web from this machine; returns minified JSON (`title` / `url` / `snippet`) |
| `fetch_url` | Fetch one public http(s) page, render HTML in local Edge/Chrome when possible, extract structured text as minified JSON |


`GET /health` includes `workspaceRoot` so AIChat can map cloud workspace slots onto a cwd relative to that root. It also reports `paracraftClients` when desktop Paracraft processes have registered, `webserverBase` (`http://127.0.0.1:<port>/webserver`) so web-paracraft can bind the NPL code wiki, and `fsApi: "workspace"` when local-disk list/write/delete are available. `GET /exists?path=` checks that a typed local absolute path exists; AIChat must verify that path before using `/fs/*`. `run_terminal` accepts that path as `cwd` so a bound local disk folder does not fall back to `workspace/<foldername>`. AIChat local-disk `list_dir` / `search_files` / `read_file` / writes use `/fs/list`, `/fs/search`, `/fs/file`, `/fs/dir` (includes symbolic links and junctions). Local web-paracraft can overlay git files with `?searchroot=<abs>&searchpath=<rel>` via `GET /fs/file` (one file per request, **raw on-disk bytes**, MIME from the extension, no `charset=` — same API as a normal file URL; optional `?base64=true` JSON is unused by the overlay; loopback, confined to that root).

Local file reads and writes accept PPT/PPTX up to 500 MiB, PDF up to 100 MiB and other files up to 1 GiB. The `/fs/file` PUT request body uses the same per-file limit; other HTTP request bodies retain their existing cap. The native AIChat Desktop file adapter uses the same limits. Restart the MCP daemon after updating its runtime for these changes to take effect.

`GET /health` also reports `terminalApi: "pty-session-v1"`. AIChat uses this capability for its user-operated xterm.js workspace Terminal tab; it is not registered as another LLM MCP tool:

- `POST /terminal/sessions` — create a PTY in `{ cwd, cols, rows }`
- `POST /terminal/sessions/:id/input` — write raw keyboard/input data
- `GET /terminal/sessions/:id/stream?cursor=` — keep one NDJSON response open for incremental PTY output, with cursor replay on reconnect
- `GET /terminal/sessions/:id/output?cursor=` — compatibility endpoint for bounded incremental polling
- `POST /terminal/sessions/:id/resize` — update PTY columns and rows
- `POST /terminal/sessions/:id/interrupt` — compatibility Ctrl+C endpoint
- `DELETE /terminal/sessions/:id` — close and forget the session

Sessions are bound to the creating allowed Origin, use the same optional Bearer token as `/mcp`, cap concurrent PTYs and output, expire after inactivity, and close when the daemon stops. Windows uses ConPTY with PowerShell; Unix uses the configured shell. ANSI rendering, cursor control, history keys, Ctrl+C, resize, and interactive CLI/TUI programs work through xterm.js.

**Paracraft CLI hub** (`/paracraft/*`, same loopback server): desktop Paracraft registers on start. If Keepwork MCP is up, the client long-polls jobs (and heartbeats) until the hub goes down. The daemon also scans loopback NPL HTTP (`8099-8115` `/ajax/paracraft_cli`) so a client that started while the daemon was down can still be found. If a client reports an NPL HTTP `nplPort` and the hub can ping it, dispatch goes to that port and skips long-poll. AIChat `ParacraftTool.html` lists desktop clients and dispatches `run_command` / `screenshot` / `open_world` / `exit` / `bring_to_front`. Client register/poll stay open on loopback. List/dispatch use the pairing token only when `requireAuth` is on.

Standard MCP clients use one `paracraft_cli` tool with `action`, optional
`clientId`, and `params`. Call `help` for action names or `help` with
`params.action` for one schema. Call `skill` for the root workflow or with
`params.path` to load one reference. Only the root skill resource is advertised.
Read the engine's `creation.md` page before generating source. `createScene`
automatically asks the virtual pet to find a loaded, empty construction site;
the user need not supply coordinates. Scripts have normal CodeBlock authority.
Execution returns a job ID; poll it and reuse the same request ID after a
transport timeout. Source completion and persistent callbacks are separate.
Images use native MCP image content, with session and camera metadata. Fresh
captures never substitute cached images. Camera captures accept a MovieBlock
position and time to verify a pose without moving the player. Saving source,
exporting assets, saving the world, and publishing remain separate operations.
The stdio entry point forwards Paracraft requests to the singleton HTTP hub and
uses its existing optional authentication. Desktop acceptance is separate from
the deferred AIChat and WASM integrations. Tests: `node --test
scripts/paracraft-creation.test.cjs`.

The CLI gateway also forwards `read_official_wiki` with `{path:"index.md"}` or a linked registered topic. The engine validates paths and returns whole bounded bundled Markdown with read-only provenance, even before world entry. It never reads world overrides or arbitrary disk paths. Old clients may reject the action; no duplicate manual fallback is provided.

**WASM NPL code wiki** (`/webserver/<instance>/…`): web-paracraft cannot bind `:8099`. It probes `GET /health` for `webserverBase`, registers, and stores `webserverRoot` as NPL `WebServer:site_url()`. This daemon then proxies console / debugger / ajax into that WASM instance as batched `http_request` jobs (cookie `Keepwork-WebServer` for root-absolute `/wp-includes` and `/ajax`). Full write-up: [docs/paracraft-cli.md](docs/paracraft-cli.md). Engine side: paraworld `docs/aries/paracraft-cli.md`.

**Calendar reminders** (`/calendar/reminders`): AIChat’s personal calendar tool POSTs the next 7 days of reminders. The daemon stores `~/.keepwork-mcp/calendar-reminders.json` and fires timers. When this extension is active, a notification offers **打开日历**, which opens the `openUrl` (usually `https://keepwork.com/chat?tool=calendar` or a local `AIChat.html?tool=calendar`). Due reminders retry if VS Code was closed.

Default **workspace root** (confinement parent) is `~/.keepwork-mcp/workspace`. AIChat uses a slot under it:

- no workspace selected → `~/.keepwork-mcp/workspace/default`
- workspace named `Foo` (including a local folder with no usable abs path) → `~/.keepwork-mcp/workspace/Foo`

It is **not** the open VS Code project. Configure the parent with `keepwork.mcp.workspaceRoot`, `~/.keepwork-mcp/config.json`, or Command Palette:

- **Keepwork: Open MCP Working Directory** — reveal the folder in the OS file manager
- **Keepwork: Change MCP Working Directory** — pick another folder (saved globally, daemon restarts)
- **Keepwork: Show Terminal** — open / reuse the **Keepwork** integrated terminal at the bottom of VS Code

When the extension is active, `run_terminal` prefers that reused VS Code terminal (default profile). The bridge requires shell-integration completion signals; Windows `cmd.exe` falls back before dispatch. A 1.5-second health probe bounds connection checks, and an unavailable or stalled bridge is bypassed for 60 seconds (a newly registered editor bridge can be tried immediately). Execution waits have a real deadline even if the output reader stalls. A lost response after dispatch reports uncertain execution instead of replaying the command through spawn. A timed-out editor command may still be running. Regression checks: `node --test scripts/terminal-bridge.test.cjs scripts/terminal-encoding.test.cjs`. If VS Code is closed or its bridge is unavailable, the CLI daemon falls back to a hidden shell spawn. On macOS and Linux, spawn resolves exported variables from the user's login interactive `bash`, `fish`, or `zsh` environment first, so CLI paths configured in shell startup files are available; if environment capture fails, it falls back to the daemon's inherited environment.

## Run the MCP daemon

### Option 0 — KP Local Helper (web AIChat, no editor)

The same repository can produce a per-user Windows tray installer that contains the MCP runtime, Node runtime, and PTY native files. Users install it once and continue using the web AIChat; VS Code and a system Node installation are not required. The helper starts at login, attaches to an existing compatible daemon, supervises its own MCP worker, relays calendar notifications, and updates from the configured HTTPS feed.

Build and release instructions: [apps/local-helper/README.md](apps/local-helper/README.md).

### Option A — VS Code / Cursor
Open `apps/vscode-extension` as the VS Code workspace and press F5 **Run Extension** while developing. On activate it probes `:8089` and spawns the app-local `dist/cli.js` if the port is free. Requires `node` on PATH.

### Option B — CLI (no editor)

```powershell
cd c:\lxzsrc\keepworkExtension
npm ci
npm ci --prefix apps/vscode-extension
npm run compile:only --prefix apps/vscode-extension
npm start --prefix apps/vscode-extension
```

Optional flags: `--port 8089` `--root %USERPROFILE%\.keepwork-mcp\workspace`. `--stdio` speaks MCP over stdin/stdout for Cursor.

Pairing token is **off by default**. AIChat connects to `:8089` with no paste step. To require a token: VS Code setting `keepwork.mcp.requireAuth`, env `KEEPWORK_MCP_REQUIRE_AUTH=1`, CLI `--require-auth`, or `"requireAuth": true` in `~/.keepwork-mcp/config.json`. Then paste `~/.keepwork-mcp/token` from the Craft menu **令牌** action.

Workspace root (first match wins): `--root` / `KEEPWORK_MCP_ROOT` / VS Code `keepwork.mcp.workspaceRoot` / `~/.keepwork-mcp/config.json` / **`~/.keepwork-mcp/workspace`**.

Example `~/.keepwork-mcp/config.json`:

```json
{ "workspaceRoot": "C:/Users/you/.keepwork-mcp/workspace", "port": 8089 }
```

### Connect AIChat

1. Start the daemon (Option A or B).
2. Open [https://keepwork.com/chat](https://keepwork.com/chat) (or local `AIChat.html`).
3. Click the **Craft** pill → **Keepwork（内置）**. Multiple AIChat tabs share the daemon. Add extra loopback MCP URLs from **＋ 添加 MCP 服务器**.

### Cursor stdio

```json
{
  "mcpServers": {
    "keepwork": {
      "command": "node",
      "args": ["c:/lxzsrc/keepworkExtension/apps/vscode-extension/dist/cli.js", "--stdio"],
      "env": { "KEEPWORK_MCP_ROOT": "C:/Users/you/.keepwork-mcp/workspace" }
    }
  }
}
```

## Security

- Binds **127.0.0.1 only**. Do not expose port 8089 on the LAN.
- MCP and admin APIs are **open on loopback by default**. Set `keepwork.mcp.requireAuth` to require `~/.keepwork-mcp/token`.
- Commands cannot leave the workspace root. A small deny-list blocks `format`, `shutdown`, `rm -rf /`, etc.
- AIChat confirms every `run_terminal` call in the UI.
- The AIChat Terminal tab is direct user input, so it bypasses the model confirmation bar and command deny-list parsing. It is available only for a verified local-folder cwd and remains protected by loopback Origin/auth, owner binding, bounded sessions/output, idle cleanup, and explicit close.
- `web_search` / `fetch_url` only allow public http(s). Localhost, private IPs, and metadata hosts are blocked. HTML is parsed on this machine; the model receives minified JSON only.

## Publish to Visual Studio Marketplace

The extension is published as [`Xizhi.keepwork`](https://marketplace.visualstudio.com/items?itemName=Xizhi.keepwork). Use Microsoft Entra ID authentication rather than a Personal Access Token (PAT).

### One-time setup on Windows

1. Install Azure CLI:

  ```powershell
  winget install --exact --id Microsoft.AzureCLI
  ```

2. Sign in with Windows Web Account Manager (WAM). Security Defaults block device-code flow, so do not use `--use-device-code`:

  ```powershell
  az config set core.login_experience_v2=off
  az login --tenant <tenant-id> --allow-no-subscriptions
  ```

3. In [Marketplace publisher management](https://marketplace.visualstudio.com/manage/publishers/Xizhi), add the signed-in Entra identity to publisher `Xizhi` with the **Contributor** role. If Marketplace needs the Entra profile ID, retrieve it without printing an access token:

  ```powershell
  az rest -u https://app.vssps.visualstudio.com/_apis/profile/profiles/me `
    --resource 499b84ac-1321-427f-aa17-267ca6975798 `
    --query id -o tsv
  ```

### Package and publish

The VS Code application owns its release version. Its `package` command compiles the extension, increments that patch version, and creates `keepwork-<version>.vsix` under `apps/vscode-extension`. Review the new version before publishing.

```powershell
npm ci
npm ci --prefix apps/vscode-extension
npm run package --prefix apps/vscode-extension
.\apps\vscode-extension\node_modules\.bin\vsce.cmd publish --azure-credential `
  --packagePath .\apps\vscode-extension\keepwork-<version>.vsix
```

If Azure CLI was installed after VS Code started, restart VS Code or expose it to the current terminal before running `vsce`:

```powershell
$env:PATH = 'C:\Program Files\Microsoft SDKs\Azure\CLI2\wbin;' + $env:PATH
```

Use `scripts/publish-marketplace.ps1` for coordinated publication. After a separately completed VSIX upload, dispatch `keepwork-stable.yml` on the matching main revision with its `marketplace_version`. A successful Desktop code job uploads the shared app ZIP and the signed manifest, reusing the approved platform dependencies.

Publishing an existing VSIX does not rebuild, increment the version, commit, or create a Git tag. Verify the release on the [public listing](https://marketplace.visualstudio.com/items?itemName=Xizhi.keepwork); propagation can take a few minutes. For automated publishing, follow Microsoft's workload identity federation and managed identity workflow instead of storing interactive credentials.

## Requirements

- Node.js 18+
- Git on PATH (clone command)
- VS Code / Cursor 1.85+ for the extension UI

## AIChat folder browser

AIChat can browse and select a local folder entirely inside its web UI. Both desktop applications share the daemon's `folderBrowserApi: "folders-v1"` capability. `/fs/locations` supplies configured Windows/macOS common folders and drives/volumes; `/fs/browse` supplies one directory's child folders, breadcrumbs, hidden/link metadata, filtering and pagination. Both endpoints require an approved Origin and the pairing token when authentication is enabled. Updating the installed desktop app and restarting its daemon enables the feature; older installations retain AIChat's manual-path and browser-access fallbacks.

## License

MIT

## On-demand browser debugging

The shared daemon advertises `browserApi: "browser-v1"` and registers `browser_session`, `browser_snapshot`, `browser_action`, `browser_diagnostics`, and `browser_screenshot` over HTTP MCP. AIChat caches these definitions outside its ordinary LLM tools and discovers them only through `runWorkspaceCmd` → `queryBrowserTools` (`backend: "managed"`). It calls them through `callBrowserTool` and supplies the Agent-tree ID itself.

The implementation uses `playwright-core` 1.57.0 to preserve Node 18 compatibility. Both products package this dependency externally; the Local Helper unpacks it from ASAR. System Edge/Chrome is preferred (or set `EDGE_PATH`/`CHROME_PATH`). If neither is available, the daemon downloads a built-in Chromium fallback on demand to `~/.keepwork-mcp/browsers` via playwright-core's bundled installer; `browser_session create` initiates a single-flight background download and returns an actionable retry message until ready. New sessions are headless and nonpersistent by default; `visible: true` explicitly opens a separate browser window. They do not inherit the user's existing cookies or AIChat login. Public and localhost HTTP(S) URLs work; local file/browser-internal URLs and arbitrary JavaScript evaluation are not exposed.

Each session belongs to its HTTP MCP session plus Agent-tree ID. Operations are serialized per page. Limits: four browser sessions, eight pages each, 15-minute idle expiry, 200 diagnostic records per page, 200 snapshot elements, 3 MB viewport JPEGs. Session deletion, MCP disconnect and daemon shutdown close owned browsers. Password inputs are masked in screenshots; credentials are redacted from diagnostics and URL metadata. No screenshot bytes or browser action arguments are written to MCP call history.

AIChat's discovered `browser_inspect_visual` wrapper captures an image, runs a separate tool-free vision request, and returns text observations to its main agent. Keepwork itself does not call an LLM. Older clients may discover the MCP definitions normally; older daemons leave AIChat's managed-browser capability unavailable without affecting existing tools.

Validation: `node --test scripts/browser*.test.cjs`, shared/application typechecks, application builds and `node apps/local-helper/scripts/check-package-boundaries.cjs`. Browser tests use system Edge/Chrome and isolated fixture servers; the HTTP test uses a temporary home and does not attach to the user's daemon. Updating the source does not replace a running installed extension; install the new product and restart MCP to use it.

## Paracraft art creation skill

Use the bundled [Paracraft creation skill](skills/paracraft-create/SKILL.md) to
build editable voxel scenes and animated assets through MCP. Read it remotely
through the single `paracraft_cli` tool (action `skill`). Only the root skill
is advertised; action schemas and supporting guides load on demand. [Installation, Codex connection and live testing](docs/paracraft-creation-skill.md).

Paracraft startup is available inside the same `paracraft_cli` gateway:
`{action:"launch",params:{projectId:530}}` reuses a ready desktop project or opens
its installed Windows protocol handler. Poll `launch_status` with the returned
`launchId` if it is still waiting. No `clientId` is needed until startup completes.
See [connection guide](skills/paracraft-create/references/connection.md).
## AIChat agent harnesses

The shared daemon exposes `/agents/*` for AIChat's **Harness** dropdown. Codex runs
through a hidden stdio App Server, with persistent sessions, streaming, approvals,
interruption and multi-repository checks. Browser and Desktop use the same runtime;
KP Local Helper is not required. See [API and setup](docs/agent-harnesses.md).

### Agent CLI verification

The shared `/agents` API supports Codex, Claude Code, Cursor, Trae, Qwen Code,
Gemini CLI, Kimi CLI, OpenCode, WorkBuddy, CodeBuddy and Copilot CLI. Creation accepts an optional `backend`; existing clients default
to Codex. See [the contract and setup](docs/agent-harnesses.md).
The packaged `agent-cli-verify` MCP/VS Code skill provides offline and real acceptance:
`node --test scripts/agent-sessions.test.cjs scripts/agent-backends.test.cjs`, then
`node scripts/agent-cli-smoke.cjs`. Unavailable providers fail the all-provider check.

The dashboard **Personas / 分身** tab (`/dashboard#personas`) shows persona totals, active tasks, message and schedule counts, and managed MCP conversation / retained CLI / active headless-worker sessions. `/admin/personas` uses the existing admin authentication and Origin checks and returns metadata only, without message bodies, prompts, credentials or approval payloads. Completed execution sessions may be removed while the MCP conversation remains. The AIChat persona dashboard icon opens this tab on the currently configured MCP origin.

CLI setup guides (`agent-cli-verify` and its installation/provider references) are configuration-only. Normal MCP sessions do not register or advertise them. The developer dashboard explicitly includes them for inspection and labels them accordingly; Second Brain setup loads its selected provider configuration on demand.

AIChat automatic client names read `hostname` (Node.js `os.hostname()`) from authenticated `GET /admin/status`; `mcp_status` also includes it. The public `/health` response does not expose the hostname. Existing Origin and optional pairing-token checks still apply.

### Alibaba temporary file uploads

The shared loopback daemon advertises `/health.modelStudioUploadApi: "temporary-upload-v1"`. AIChat video-to-PPT uses `/model-studio/temporary-files/request` for Alibaba temporary upload policy and streamed OSS multipart uploads; no additional `3018` server is needed. Requests retain the daemon's explicit trusted Origin and optional pairing-token checks. `Authorization` is reserved for MCP authentication; the transient Alibaba key uses `X-DashScope-Api-Key` and is forwarded only to the two official upload-policy endpoints. It is never stored, logged, sent to OSS or included in a URL. Inference stays browser-to-Alibaba. Uploads reject redirects, arbitrary targets and bodies above 960MB. See the dashboard API catalog. Validation: `node --test scripts/model-studio-upload.test.cjs`.
