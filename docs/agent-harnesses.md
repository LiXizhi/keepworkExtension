# AIChat agent sessions

Optional image contract: health advertises `agentImageTurnApi: "v1"`. POST `/agents/sessions/{id}/image-turns` uses the existing authenticated turn contract plus a required `images` array of 1–4 inline PNG/JPEG/WebP/GIF data URLs, 4 MiB combined. ACP requires `promptCapabilities.image`; text-only adapters reject before submitting. The legacy `turns` request remains unchanged.

`src/core/agentSessions.ts` owns sessions; `codexHarness.ts` implements the stdio
Codex adapter; `acpHarness.ts` adapts native ACP servers; `claudeHarness.ts` adapts Claude bidirectional stream-json; `antigravityHarness.ts` adapts native agy NDJSON under the stable `gemini` persistence key; `traeHarness.ts` adapts open-source Trae Agent one-shot runs under the stable `trae` key. `src/mcp/agentHttp.ts` exposes the API on the shared daemon.
Native CLI sessions have no KP Local Helper or editor-window dependency. Optional
Copilot custom-model sessions require the VS Code model bridge described below.

Rust MCP implements its own native session manager under
`apps/mcp-rust/crates/keepwork-mcp/src/agents`, without a Node daemon or Node tool
proxy. Its native transports support ACP providers (including WorkBuddy/CodeBuddy),
Codex App Server and Claude bidirectional stream-json, owner-scoped text sessions,
request receipts, approval and
interrupt handling, NDJSON snapshots and the current AIChat page-context bridge.
See the [Rust contract](rust-runtime-migration.md#原生-cli-会话切片rust-运行时-0218)
for the initial slice's limits. Rust 0.2.32 also implements the optional image
contract above, including native Codex/Claude blocks and capability-gated ACP
images (DeepSeek and other registered ACP providers). Inline image bytes are
removed from daemon snapshots and cached history. Antigravity execution, non-Codex native-history import,
the Copilot editor bridge and background cloud/Git file execution remain
unsupported there; the fuller Node behavior described below is not a claim of
Rust feature parity. Rust background local-file mutations require Craft;
remote operations use explicitly online page tools. Git draft import preserves
data but does not claim remote conflict verification or commit support.
Copilot's native per-session MCP-server binding is unavailable in this Rust
contract, so an explicit `contextVersion: 1` session is rejected before a prompt;
inventory or model discovery must not be presented as a usable AIChat tool bridge.
Existing Node Codex registry rows without items have a limited compatibility
adapter: the first owned session GET reads the native thread without resuming
it or sending a prompt, then caches its visible history. Failure is explicit;
ordinary Rust cached-history reads do not launch a CLI. Rust also supports the
[native Codex catalog and history attachment](#native-codex-history-in-aichat)
through the existing Codex aliases and generic native-session routes. Opening an
imported history reads the original thread without resuming it; only an explicit
new turn resumes it. Other backends' native catalog/import routes remain unsupported.

```mermaid
flowchart LR
    Browser[AIChat browser] --> HTTP[Shared loopback /agents API]
    Desktop[AIChat Desktop] --> HTTP
    HTTP --> Sessions[AgentSessions registry and overlap warnings]
    Sessions --> Adapter[HarnessAdapter / CodexHarness / AcpHarness / ClaudeHarness / AntigravityHarness / TraeHarness]
    Adapter -->|hidden stdio| Codex[Codex App Server]
    Adapter -->|Claude stream-json| Claude[Claude Code native CLI]
    Adapter -->|ACP stdio| CLIs[Cursor / Qoder CN / Qwen Code / Kimi / OpenCode / CodeBuddy / Copilot / DeepSeek]
    Adapter -->|native NDJSON| Antigravity[Antigravity CLI: agy]
    Adapter -->|run + trajectory| Trae[Trae Agent: trae-cli]
    Adapter --> CopilotRouter[CopilotHarness: native + optional editor models]
    CopilotRouter -->|isolated BYOK ACP process| EditorCLI[Copilot CLI tools and sessions]
    EditorCLI -->|authenticated loopback Chat Completions| EditorBridge[VS Code modelBridge]
    EditorBridge -->|Language Model API| EditorProvider[Configured custom provider]
    Sessions --> Registry[(Local session registry)]
    Codex --> History[(Native Codex history and authentication)]
```

### Optional Copilot VS Code models

`copilotHarness.ts` merges native models with non-`copilot` providers discovered
through `vscodeModels.ts`. The extension's `modelBridge.ts` starts a separate
authenticated loopback server and registers `~/.keepwork-mcp/model-bridge.json`.
Only model metadata crosses discovery; provider credentials stay in VS Code.
The most recently registered editor window supplies the models. Reconnect refreshes
discovery; closing VS Code leaves native CLI models usable. No browser CORS or
unauthenticated model endpoint is exposed, and its token cannot run terminal commands.

Selected editor models use distinct `vscode:<base64url-id>` IDs. One isolated ACP
process per selected custom model receives a private BYOK environment pointing to
the bridge. The custom process uses Copilot offline mode to prevent GitHub model
fallback; VS Code still connects to the selected provider normally. Normal Copilot
runs keep their native environment and model catalog.
Session-to-model routes are persisted locally without credentials; permission IDs
and process exits are scoped so separate processes cannot answer or interrupt one
another's sessions. Switching provider or custom model requires a new conversation.

The model bridge converts text, function definitions/calls/results and streaming
responses to the stable VS Code Language Model API. It never executes tools: Copilot
does. System/developer content becomes explicitly labelled user instructions because
the stable API has no system role. Images and provider-specific effort controls are
not supported. Disconnect cancels inference and never triggers prompt replay or
subscription fallback. First use may require the editor's model-access consent.

The CLI help must advertise BYOK environment and offline-mode support. Copilot 0.0.403 installed on
the validation machine lacks this support, so custom models produce an upgrade
notice instead of becoming selectable. Real custom inference is not yet verified.
The ordinary CLI path remains usable. No user CLI or extension installation was changed.

Source validation: `npm run check:shared`, `npm run typecheck --prefix apps/vscode-extension`,
`node --test scripts/copilot-model-bridge.test.cjs apps/vscode-extension/scripts/model-bridge.test.cjs`,
and the existing agent-session/backend/discovery tests. Fixtures cover discovery,
private routing, SSE/tool round trips, consent/provider failures, interruption,
editor restart and offline history. AIChat's `tests/e2e/harness_backends.test.mjs`
checks browser selection and routing IDs with isolated model fixtures.

`/health` advertises `agentSessionApi: "v1"`. All `/agents/*` requests require an
explicit allowed Origin and a random `X-Agent-Owner` capability (32–128 ASCII
letters/digits/hyphens), kept locally by AIChat per account. The registry hashes it
with the Origin. Existing optional bearer authentication applies. Never log these
headers or include them in conversation exports.

| Endpoint | Request / result |
| --- | --- |
| `GET /agents/backends?probe=executable` | Read-only installation inventory; no native processes started |
| `GET /agents/backends` | Availability, authentication and model capabilities |
| `GET /agents/backends?backend=codex` | Only the selected provider; does not start or await other CLIs |
| `POST /agents/login` | Codex-managed browser login; returns authorization URL |
| `GET /agents/sessions?cursor=0` | Up to 100 owner session summaries and `nextCursor` |
| `POST /agents/sessions` | `{backend?: registered backend ID, conversationId, roots, rootNames?, model?}`; idempotent per owner/backend/conversation |
| `GET /agents/sessions/:id` | Resume/read and return normalized snapshot |
| `PATCH /agents/sessions/:id` | `{title?, archived?, remove?}`; removal archives |
| `POST /agents/sessions/:id/turns` | `{requestId, text, model?, effort?}`; duplicate IDs do not execute twice; accepted new turns may return advisory `warnings` |
| `POST /agents/sessions/:id/interrupt` | Interrupt current turn |
| `POST /agents/sessions/:id/respond` | `{id, decision}` or `{id, answers: {questionId: text}}` |
| `GET /agents/sessions/:id/events?cursor=` | NDJSON snapshots; initial snapshot always reconciles state |

Snapshots carry status, thread/turn/item IDs, the last submission ID/state, bounded visible items and pending
requests. Disconnects remove listeners without interrupting execution. No arbitrary
RPC forwarding or browser-supplied executable commands are accepted.

Rust daemons advertising `agentAccountApi: "codex-profiles-v1"` support named
Codex accounts. Each named account has a `CODEX_HOME` managed by Codex and
an independent process. Signing in uses Codex's own authorization flow.
Profile metadata contains only an opaque ID and a display name. The `default`
account uses the daemon's existing native CLI environment.

On systems with GrokX installed, the Rust daemon also lists GrokX's registered
Codex profiles with a `(GrokX)` suffix. It reads account IDs and labels from
GrokX's `state.db` (or legacy `state.json`) and points Codex directly at
`<GrokX AppData>/cli-accounts/codex/<id>`. On macOS this AppData directory is
`~/Library/Application Support/com.chenliao.grokx`. The roster is managed in
GrokX. Keepwork uses the same CLI sign-in for a listed GrokX profile and leaves
existing Keepwork profiles and their session bindings in place. The legacy
Win7 runtime does not discover GrokX profiles.

Keepwork-created profiles remain private to their agent owner and Origin.
GrokX profiles are native machine accounts, like `default`. Keepwork exposes
owner- and Origin-scoped references to them. Sessions remain owner-scoped.
If a GrokX profile disappears, its bound named session reports that the
account is unavailable.

| Endpoint | Request / result |
| --- | --- |
| `GET /agents/codex/accounts` | `{accounts: [{id, name}]}` including `default` |
| `GET /agents/account-native-codex/:accountId?cursor=` | With `agentNativeAccountApi: "codex-profiles-v1"`, returns `{accountId, sessions, nextCursor}` for one named profile |
| `GET /agents/account-native-codex/:accountId/:threadId` | Reads the named profile's native thread and returns the owned snapshot including `accountId` |
| `POST /agents/codex/accounts` | `{name}` creates a named account and returns `{id, name}` |
| `POST /agents/codex/accounts/:id/login` | `{}` starts authorization for this account and returns `{url}` |
| `GET /agents/backends?backend=codex&accountId=:id` | Native readiness and models for that account; named responses echo `accountId` |
| `POST /agents/account-sessions` or `POST /agents/account-approval-sessions` | Existing create payload with required named `accountId`; same approval rules |
| `/agents/account-sessions/:id` and its `turns`, `approval-turns`, `image-turns`, `approval-image-turns`, `respond`, `interrupt`, and `events` paths | Existing owned session contracts for the stored account |

The stored account is immutable on a native session. Switching the visible
chat starts a new native execution context on its next send, with conversation
history provided as context. Other chats continue with their own accounts.
Dedicated named paths let clients reject a downgrade before attempting a
mutation with different account semantics. Legacy default session routes
and the default native history browser remain available.

In AIChat, open **Codex → Settings → Proxy settings** to set the outbound
proxy for Codex processes launched by Keepwork MCP. It is shared by the
default, named, and GrokX Codex accounts in this daemon. It accepts an HTTP,
HTTPS, SOCKS5 or SOCKS5H URL without credentials. Saving a blank address
restores the daemon's inherited proxy settings. Loopback hosts bypass a
configured proxy. New connections and subsequent turns use the saved setting.
An active turn keeps its current process through completion.

Rust MCP advertises `codexProxyApi: "proxy-v1"` in `/health`.
`GET /agents/codex/proxy` returns `{version: 1, url}`, and
`PATCH /agents/codex/proxy` accepts `{url}` and returns the same snapshot.
Both use the existing local agent Origin, owner-header and pairing checks.

The picker uses targeted backend queries. The unfiltered endpoint remains an
explicit all-provider diagnostic and can wait for a slow provider's handshake.
For ACP model discovery, targeted queries accept `cwd` and `conversationId` before
the first prompt, or an owned `sessionId` afterwards, plus optional `model`.
The adapter creates a bounded metadata-only native session with no prompt/tool
execution. It reuses that session on creation for the same owner/conversation/root;
this does not bind the browser draft's workspace. Before any local root is selected,
a daemon-owned empty `model-discovery` directory supplies the metadata session cwd.
Model discovery failure is
reported as `modelsError`, independently of executable/handshake availability.

During metadata discovery without `sessionId`, `model` is a saved preference hint.
Rust MCP ignores it when the native catalog explicitly omits that model, returning
the available catalog instead. Existing-session model changes and explicit
session/turn execution choices remain strict. Platform selection discovers the
catalog before applying saved preferences, so it also works with older daemons
that reject obsolete hints. A replaced model clears its saved reasoning effort;
DeepSeek continues to prefer an advertised account model when no valid preference
exists. Selection never submits a prompt or replays a turn.

The browser also keeps a background connection probe separate from an explicit
platform selection. A busy status alone does not discard a card click. Only
duplicate clicks on the current pending selection are coalesced; switching away
and back gives the last selection priority, and closing the picker cancels its
pending selection without cancelling native work.

### OpenCode custom API

In the AIChat platform picker, open the OpenCode gear and choose **自定义 API**.
Enter a provider name, an OpenAI Chat Completions base URL and the API key, then
fetch the provider catalog and check the models to use. For OpenRouter, use
`https://openrouter.ai/api/v1` and the full model ID including its namespace.
The first checked model is the default; after saving, select any saved model in
a new OpenCode conversation. A model ID can also be added manually when the
service exposes no catalog.

Node and Rust advertise `opencodeConfigApi: "openai-compatible-v1"` and
`opencodeModelCatalogApi: "openai-models-v1"` in `/health`. The guarded
`/agents/opencode/config` route supports GET, PATCH and DELETE. PATCH accepts
`{name, baseUrl, models, apiKey?}`; legacy clients may send a single `model`
instead of `models`. Enter a new key when changing the Base URL. The daemon
stores one local provider per OS user and returns only metadata. Saving does not
send an inference request.

`POST /agents/opencode/models` accepts `{baseUrl, apiKey?}` and performs the
provider request server-side, so the key never reaches a cross-origin browser
request. Omitting `apiKey` reuses the saved key for the same Base URL. It returns
`{version: 1, status, models: [{id, name?}], message?}` where `status` is `ok`,
`empty`, `auth`, `unreachable`, `timeout` or `error`; a missing key is a 400 with
`code: "AUTH_REQUIRED"`. Nothing is saved.

The selected list is persisted in `opencode-provider-v2.json`, while the legacy
`opencode-provider-v1.json` keeps the first model as `model`. Older daemons only
read and rewrite v1, so a downgraded daemon collapses the provider to that one
model; the newer daemon accepts v2 only when it still describes the same
provider as v1.

New AIChat clients opt into managed model discovery with
`includeManagedOpenCode=1` on the targeted backend query. Ordinary OpenCode
requests retain native discovery and defaults. The daemon supplies the provider
to the native CLI for the explicitly selected managed model. Live sessions
retain their process configuration. If a removed or changed provider is
needed after a process restart, start a new conversation with the current model.

Installation discovery, protocol connection, authentication and successful turns
are separate observations. An inventory-only response uses `probe: "executable"`
and cannot confirm a login. ACP providers without a native account query keep
`authenticated: null` / `authState: "unknown"`; a successful handshake does not
change that into a verified account. Explicit signed-out results use
`authenticated: false` / `authState: "required"`. The account name may remain
unavailable even when authentication is confirmed.

Qoder CN can accept ACP `initialize` and first require authentication during
`session/new`. The setup check therefore opens a prompt-free model session.
After an explicit rejection, repeat the check after interactive
`qoderclicn login` to refresh the available models. A Qoder CN connection always
uses the `qodercn` backend and its own CLI account.

Cursor reads native login state when its ACP process starts. If a prompt-free
model probe receives an explicit authentication rejection, reconnecting after
terminal login must read the new login state instead of retaining that rejected
process. Node retires it on refresh only when no owned sessions or calls use it.
Rust isolates Cursor metadata processes from owned session processes and retires
only the rejected metadata process; concurrent probes acquire it serially.
The failed probe still reports `available: true`, `authenticated: false` and
`authState: "required"`. Later successful model discovery keeps account identity
unknown. Neither path invokes background `authenticate`, opens a login browser,
reinstalls the CLI, interrupts owned prompts or replays a request. Existing
client request and response contracts remain unchanged.

Rust backend responses add `protocolSupported`, independently of executable
discovery. Claude's native stream-json adapter reports support; the executable
inventory still does not verify its account or model access. Full Claude status
uses the native read-only `auth status` JSON command, accepting signed-out
status at exit code 1 and keeping authentication unknown when the installed CLI
cannot report it. Models come from native initialization rather than a static
catalogue. A missing installation remains an executable-discovery error.

When an Antigravity executable is found but its protocol is
unsupported, the full backend query preserves `available: false`, `cli.path`,
`probe: "executable"` and unknown authentication, and adds `setup: "unsupported"`
with `code: "UNSUPPORTED_FEATURE"`. Executable-only inventory still reports
whether the CLI was found. A missing CLI keeps the historical missing-executable
error without those setup/error-code fields, so installation remains available.
These optional fields do not change existing ACP/Codex session contracts.

AIChat also recognizes the older Rust response that only carries the explicit
native-protocol-unavailable error. That response enters the same deterministic
local installation check instead of an automatic AI installation repair. Only
a separate successful local check that reports a missing executable permits
installation; a found executable is reused. After an installer exits, the
program checks again and can report "CLI installed; this service does not yet
support connecting it." This outcome does not verify an account, start login,
enable native chat, or replace/restart the shared MCP service. Unknown checks,
cancelled commands and uncertain installation results never authorize a repeat
installation. MCP connection, authentication and permission errors retain their
own recovery paths.

Rust Claude sessions use a native process per conversation, preserve the original
native session ID on continuation, and pass additional workspace roots through
`--add-dir`. AIChat's MCP descriptor is process-scoped and is rebound on explicit
native resume after its page capability changes. Native stream deltas and complete
blocks share transcript identities; tool approvals and AskUserQuestion use the
existing pending-response API. Unknown controls are rejected, and native permission
policy is preserved without bypass flags or global configuration changes. A
process exit, timeout or reconnect never resubmits an uncertain prompt. Native
history import remains unsupported in Rust. Image turns use native base64 image
blocks through the optional `agentImageTurnApi: "v1"` contract.

Rust Claude regression uses deterministic native children and isolated HTTP
listeners; those fixtures alone do not establish real model generation or account
access. Older Rust daemons
continue to return their unsupported-provider response; installing a CLI alone
cannot add an adapter to an already-running daemon.

| Rust Claude live check | Result |
| --- | --- |
| 2026-11-12, macOS arm64; isolated Rust 0.2.25 debug daemon; existing Claude Code 2.1.322 | Native auth status confirmed sign-in; initialization returned the native model catalogue. Two separate temporary workspaces each passed a native `probe.txt` read with one file-tool call and an exact random Chinese/emoji marker response, followed by a tool-free second-turn recall in the same native thread. All four turns completed. |
| 2026-11-12, macOS arm64; isolated Rust 0.2.26 debug daemon; same installed Claude | A new temporary workspace passed a native file-tool read of a random Unicode marker. After stopping and restarting the isolated daemon with the same profile and stable Origin, the cached transcript matched exactly; an explicit new turn recalled the marker in the same native thread. |
| 2026-11-12, actual shared listener on 8089; Rust 0.2.26 | After an external runtime update, a read-only refreshed Claude query returned HTTP 200, `available: true`, `protocolSupported: true`, `authenticated: true`, `authState: "verified"`, six native models and the existing CLI path. |

These runs did not exercise Windows, the native desktop UI or live AIChat page
tools. This task did not restart or replace the shared daemon; its initial Rust
0.2.21/four-client state and later Rust 0.2.26 state are separate observations.
Earlier dated Node acceptance
records below remain historical results for their stated versions and systems.

Picker inventory errors must identify a connection, access or unsupported-service
problem instead of presenting every CLI as missing. An older peer without the
optional inventory capability remains usable through targeted backend queries.
After a completed native login, providers that cannot report account identity
need a bounded "connected; confirm the account in the native terminal" outcome,
not endless automated account checks or a claim that an account switch succeeded.
Opening a picker must not start all providers or install missing CLIs.

Each daemon owns one persistent ACP/Codex CLI process per backend. Status requests
reuse successful account and model capabilities rather than rerunning discovery.
ACP draft model/effort catalogues are bounded, shared by native cwd/model, and
coalesce concurrent requests across new drafts. Only metadata is shared: actual
native conversation sessions retain independent owner and history state. A new
conversation still needs its own native session, not another CLI process.
Cached metadata is invalidated on process exit, provider account/model events or
explicit `refresh=1`. Refresh does not close the CLI or interrupt owned sessions.
Failures are not retained as successful capability caches. Opening the picker is
a cache read; pressing Reconnect explicitly revalidates. The daemon disappearing
or restarting requires a genuine cold launch again.

Native WorkBuddy verification (`out/agent-cli-verify/workbuddy-models.json`) found
17 models, with Hy4 preview as default and `high` / `enabled` thought options.
One initialize took 4.8 s, native session discovery 0.4 s; subsequent same-draft
and new-draft catalogue reads took 2 ms while retaining the same PID. These are
local observations, not a claim that the third-party cold launch is instantaneous.

ACP `configOptions` model and `thought_level` selectors (including grouped options)
are normalized to model IDs, native display names, `supportedReasoningEfforts` and
`defaultReasoningEffort`. Selecting a model refreshes native configuration because
effort options can depend on that model. Turns set the model first, then use the
native effort config ID via `session/set_config_option`. Full response/notification
configuration is retained. Active or archived sessions are not reconfigured by a
status query. Legacy `models.availableModels` remains supported. No effort values
are invented when a CLI/model does not advertise a selector; the browser disables
it. See [ACP configuration](https://agentclientprotocol.com/protocol/v1/session-config-options).

NDJSON uses bounded backpressure handling. `ServerResponse.write(false)` means
the frame was accepted into Node's buffer: pause writes until `drain`, coalesce
new full snapshots into one latest pending frame, and suspend heartbeat writes
while blocked. A reader that does not drain for 30 seconds is disconnected; close
removes its subscription and timers without stopping its Codex turn. The browser
reconciles with a normal session GET on stream failure/EOF or a 45-second silence,
then reconnects, so older runtime stream failures do not require clicking Stop.

Codex reasoning `summaryTextDelta` and `textDelta` events update the corresponding
summary/content part while the turn is running. Snapshots retain those native
fields and expose a bounded `text` projection for existing AIChat clients, using
nonempty summary parts before raw content parts. Known text deltas can arrive
before `item/started`; a later empty item shell must not erase text already
received. Completed native reasoning items use the same projection, so legacy
clients do not need a new protocol version. Incremental display depends on the
upstream CLI emitting partial messages: a provider that only sends complete
items still updates on completion. Reconnecting reads the current snapshot and
never replays the prompt to obtain missing deltas.

All three adapters share automatic CLI discovery (see below). `KEEPWORK_CODEX_PATH`
can explicitly select a native executable or JavaScript entry. Processes are hidden and shell-free.
Existing Codex configuration supplies authentication and managed requirements.
AIChat supplies `mode: craft|ask|plan` at creation and on every turn; omitted mode
retains the session choice (legacy sessions default to Craft). `/health` advertises
`agentModeApi: "v1"`. Craft requests Full Access with `approvalPolicy: "never"`
and automatically accepts normalized permission requests. Ask uses read-only
Codex sandbox plus `on-request`, and keeps native approvals interactive for all
providers. Plan uses read-only/never, permits classified read/search requests,
and rejects mutations and execution-plan approvals. Questions stay interactive.
The internal `thread/mode/set` adapter operation negotiates Codex collaboration
presets, Claude `set_permission_mode`, or ACP `session/set_mode` / mode config
options before submitting a prompt. Native errors never replay a prompt or bypass
policy. Missing native planning uses AIChat planning instructions; background
workspace writes are blocked in Plan. Returning to Craft resets native planning.
Mode is persisted and used for resume. App Server still validates managed restrictions.
Selected roots define working directory/reference mapping under Full Access.
Installation and updates remain user-controlled. Protocol sources:
[Codex App Server](https://learn.chatgpt.com/docs/app-server),
[ACP session modes](https://agentclientprotocol.com/protocol/v1/session-modes),
[Claude permissions](https://code.claude.com/docs/en/agent-sdk/permissions).
Offline mode coverage: `node --test scripts/agent-modes.test.cjs`.

Codex additionally supports optional independent approval. Health advertises
`agentApprovalApi: "codex-v1"` and its targeted backend status includes
`approvalModes: ["default", "on-request", "untrusted", "never", "read-only"]`.
Session creation and turns accept `approvalMode`; unsupported backend/mode
combinations and unknown values fail explicitly. Omitted creation retains legacy mode behavior. Omitted
turns retain the saved session policy; `default` deliberately resets it. Resume
uses the saved policy. A running turn never changes policy or replays on a menu
change. Existing clients and sessions with no explicit policy retain their prior
behavior.

In Craft, `on-request` and `untrusted` select workspace-write with the native
approval policy, the session roots as writable roots, and restricted network
access. `never` selects full access, while `read-only` selects read-only/never.
Codex classifies commands itself: on-request does not promise a prompt for every
edit or workspace command. Every explicit selection in Ask/Plan uses read-only/never;
write, permission-escalation and unclassified approval requests are denied,
including writes through the bound AIChat tool bridge. Explicit policies bypass
legacy Craft and programmatic auto-approval. Actual questions and required user
decisions remain interactive. Managed native policy errors never trigger a
silent policy downgrade or replay. Client selections remain local to the account
and conversation and must be negotiated again against the current peer before
submission; absent capability leaves ordinary/default conversations available.
Explicit client selections use `/agents/approval-sessions` and
`/agents/sessions/:id/approval-turns` (or `approval-image-turns`). These require
`approvalMode` and use the same ownership, authentication, context, image limits
and receipt validation as the original endpoints. This also protects a peer
downgrade after the health check: an older handler rejects the route, never
silently ignores the policy. Unsupported routes are definite rejections with no
legacy fallback or automatic retry. Original routes still accept the optional
field for compatible integrations.

Other supported backends advertise
`approvalModes` together with `approvalScope` in
their backend status. Negotiate these fields for the selected backend; the
existing `agentApprovalApi: "codex-v1"` alone does not establish support for
another backend. `default` retains the legacy behavior above. Explicit `app`
disables legacy Craft/programmatic auto-accept, and explicit `never` keeps
automatic approval subject to the selected conversation mode and native policy.
These modes do not provide Codex's workspace sandbox, network restrictions or
native command classification. Ask/Plan and operating-system restrictions
continue to apply; approval never grants access beyond an existing capability.

WorkBuddy/CodeBuddy, DeepSeek Harness, Qoder CN, Qwen Code, Kimi CLI, Cursor, Copilot,
Claude Code and OpenCode use `approvalScope: "tool"` and advertise
`["default", "app", "never", "ask", "edit", "auto", "readonly"]`.
The four new choices match Keepwork tool approval: `ask` automatically accepts
known reads and asks about edits, commands and unknown operations; `edit` also
automatically accepts known file edits; `auto` accepts ordinary permissions;
`readonly` rejects all commands, writes and unknown operations. Classification
uses ACP protocol kinds or fixed Claude tool identifiers, never a shell string,
tool title or model description. Required native questions and decisions remain
interactive, and no automatic response expands a once-only grant into persistent
permission. `app` and `never` retain their historical semantics for older clients.

With `app`, `ask`, `edit` or `readonly`, the adapter
selects an advertised mode that permits native confirmation rather than a
bypass/YOLO mode. Native tool permission requests become owned pending requests
in AIChat and pause until the user responds. Native questions remain interactive.
The CLI determines which operations request permission: this is not a promise
that every internal read, edit or command produces a prompt.

The original AIChat page applies the captured turn policy to browser tools.
Daemon-executed workspace file changes and Node native bridge tools that need
consent emit an owned `aichat_approve_tool` event with the server's `approvalMode`
and classified `approvalKind`. The page returns only `{approved:true}` inside a
normal MCP text result; the daemon retains and executes the original arguments.
Cancellation, timeout, revocation, page/context replacement or a changed policy
invalidates consent before execution. A missing/offline original page denies
the operation. `readonly` also filters and rejects writes at the daemon bridge
boundary, including background `workspace_file` mutations.

Trae Agent and Antigravity CLI use `approvalScope: "turn"` because their current
headless protocols cannot return interactive tool permission responses. Their
advertised modes remain `["default", "app", "never"]`; they do not advertise
the four per-tool policies or imply that whole-turn consent enforces read-only
execution. Their
App menu and approval prompt must say that authorization covers the entire
turn. With `app`, the prompt is held before submission to the CLI; acceptance
allows that turn and its native tools to run, while rejection or interruption
does not submit it. This is execution approval, not per-tool interception.
Native permission denials remain denials; approval does not bypass them.

Non-Codex explicit selections use the same dedicated approval routes. Omission
on a later turn preserves the saved selection; `default` deliberately resets it.
A policy cannot change during a running or waiting turn. Responses are bound to
the owner, session and pending request; an answered request cannot execute twice.
Disconnect, restart or an uncertain response never automatically submits or
replays an approved turn. When a peer lacks the selected mode or scope, the UI
disables that choice and reports the unsupported action without interrupting
ordinary/default conversations. A rejected dedicated route never falls back to
an ordinary turn with weaker semantics. Existing clients that omit these fields
keep their historical behavior.

Transient provider retry errors clear when item output resumes; pending requests
keep their waiting state even during retry. Raw command results and exit codes
remain available to the UI for inspection.

Workspace context contains roots and resolved file references, with no injected
encoding instructions, including resumed turns. Keepwork's own PowerShell terminals
initialize UTF-8 console/pipeline I/O and default `Get-Content`/`Select-String` reads
to UTF-8 at runtime. Explicit encoding arguments still win; write defaults and user
profiles are unchanged. The cmd spawn fallback retains cmd syntax and selects code
page 65001; stdout/stderr decoding preserves characters split across pipe chunks.
These defaults do not propagate into a separately launched PowerShell process.

Native agent CLI tools own their shell processes; Keepwork does not intercept them
or claim to repair their file decoding. Provider JSON streams already use incremental
UTF-8 decoding, and historical mojibake is passed through unchanged. Regression:
`agent-sessions.test.cjs` (prompt and provider transport), `terminal-encoding.test.cjs`
(real PowerShell reads/pipeline, cmd and split output). `agent-codex-smoke.cjs` remains
an explicit real-provider Unicode acceptance check.

`~/.keepwork-mcp/agent-sessions-v1.json` stores ownership hashes, IDs, roots, metadata
and bounded request-ID history with atomic writes. Transcripts remain with Codex;
live snapshots are bounded in memory. Recovery never reruns prompts. Ambiguous
acceptance keeps that session busy until reconciled. Different sessions may run
concurrently on overlapping canonical paths or the same Git worktree. An accepted
new turn returns `warnings: [{code: "workspace_overlap", sessions: [{id, title}]}]`
when another session is active there; identities are limited to the requesting
owner (at most ten), and other owners produce a generic warning with no identities.
AIChat displays the warning for five seconds without blocking. Warnings are not
saved or replayed; one active turn per session and provider permission policy remain.
Local file tags resolve
against the saved primary/root-name mapping and reject missing files, global aliases
and escapes outside selected roots. Interrupted removal waits for provider completion
before archiving; an unconfirmed stop leaves that session present and busy.

Run `npm run check:shared` and `node --test scripts/agent-sessions.test.cjs`.
The opt-in `node scripts/agent-codex-smoke.cjs` executes one real authenticated turn
in two temporary repositories and archives the resulting thread. AIChat owns browser
and optional desktop integration tests. With Live Server and `TEST_BASE_URL` set,
`AICHAT_REAL_UI_SMOKE=1` also reconnects the real session through both UIs using an
isolated test HTTP service. It does not replace the production daemon.

## Additional CLI adapters and verification

Supported IDs are defined in `src/core/agentCliBackends.ts`: `codex`, `workbuddy`,
`copilot`, `claude`, `cursor`, `trae`, `qwen`, `qodercn`, `gemini`, `kimi`, `codebuddy`, `opencode`, `deepseek`. Omitted backend defaults to Codex,
including old registry rows. A session keeps its backend fixed. Native thread IDs,
notifications, requests and process exits are scoped to that backend; overlap
warnings still span all backends. No executable, arguments or RPC are accepted
from the browser.

WorkBuddy uses the CodeBuddy CLI ACP engine (`codebuddy --acp`), as documented by
[Tencent](https://www.codebuddy.cn/docs/cli/acp), not desktop UI automation.
Configure `KEEPWORK_WORKBUDDY_PATH` for a compatible native/JS entry. Copilot uses
`copilot --acp --stdio --no-auto-update` following
[GitHub's ACP reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/acp-server);
configure `KEEPWORK_COPILOT_PATH` when necessary. npm Windows shims resolve to
package JS entries, keeping shell syntax out of the execution path.

ACP availability confirms protocol version 1. It does not prove authentication:
`authenticated: null` / `authState: unknown` remain until the real provider executes.
`POST /agents/login` with any backend except Codex returns a terminal command and
message; only Codex returns a browser authorization URL. Native login/config stay
user owned. ACP tool permission requests are normalized and automatically accepted under Full access;
unknown delegated client methods fail explicitly. Client file/terminal capabilities
are not advertised. Per-turn effort is unsupported. Model options are learned from
native sessions. Codex retains its existing Full Access policy; ACP uses native
permissions and does not automatically approve requests.

The ACP adapters cache bounded normalized transcripts locally under
`agent-sessions-v1.json.<backend>/` (0600 files), separate from the
ownership registry. Native sessions are never deleted. Archive and title are host
metadata. Resume requires advertised `loadSession`; missing support is an explicit
error rather than a fresh session or prompt replay.

The packaged MCP resource `keepwork://skills/agent-cli-verify/SKILL.md` and the
VS Code chat skill expose the repeatable acceptance workflow. Run
`node --test scripts/agent-sessions.test.cjs scripts/agent-backends.test.cjs` for
fixtures and `node scripts/agent-cli-smoke.cjs` for real source-runtime acceptance.
The latter starts an isolated loopback server and calls the same HTTP endpoints.
The packaged skill's `scripts/verify.cjs --url http://127.0.0.1:8089` tests an
installed daemon. Reports under `out/agent-cli-verify/` distinguish passed, failed,
unavailable and not_tested; missing backends never count as passed. A probe-only
or targeted run cannot establish all-provider acceptance.

Probe checks distinguish executable discovery, native account-status queries,
Antigravity model-catalog queries, and confirmed ACP/Codex protocol handshakes.
None establishes a completed real turn. Targeted `--backend <id>` verification
requests only that backend's status; full verification retains every advertised
and expected backend. Missing optional protocol metadata is reported conservatively.

Report `checkDefinitions` and `limitations` are additive. The existing
`snapshot-reconnect` and `history-resume` check IDs remain for report-consumer
compatibility, but mean repeated snapshot GETs and archive/unarchive history
reads respectively. They do not test a network disconnect, daemon restart, or a
new turn after restoration. `request-id-idempotency` checks the returned turn ID;
it does not independently count native side effects. Older reports without these
definitions do not establish stronger guarantees. Browser, authentication-denial,
owner-isolation and production CORS/PNA tests remain separate coverage.

## Native connector verification (2026-11-11)

The first per-backend run used the **Node source runtime**, isolated services and
temporary workspaces on macOS arm64. It did
not install missing providers, change logins, or restart the user's daemon.
"Passed" below means real native tools worked in two roots, including Unicode,
two turns, identical turn IDs for repeated requests, repeated snapshot reads and
archive/unarchive history reads. This did not test a daemon restart or a new turn
after restoration. It is evidence for the listed local CLI versions and accounts, not all operating systems
or provider releases.

| Backend | CLI version | Local result | Remaining action |
| --- | --- | --- | --- |
| Codex | 0.167.0 | Passed real execution | Reverify after adapter/provider changes |
| WorkBuddy | CodeBuddy 2.183.0 | Passed real execution | Reverify after adapter/provider changes |
| CodeBuddy | 2.183.0 | Passed its own backend smoke | Reverify after adapter/provider changes |
| Kimi | 2.5.2 | Passed real execution | Reverify after adapter/provider changes |
| OpenCode | 2.2.5 | Passed real execution | Reverify after adapter/provider changes |
| DeepSeek Harness | 0.1.5-rc.2 | Real turn failed: provider rejected API credentials | Correct credentials through native setup, then rerun |
| Antigravity (`gemini`) | 1.5.5 | Real turn failed: provider API unavailable in this region | Resolve provider availability, then rerun |
| Claude Code | 2.1.89 | Native account status explicitly signed out; real turn not attempted | Complete native login, then rerun |
| Cursor | Not found | Unrelated Grok `agent` was incorrectly selected before the fix; now skipped | Install/configure the actual Cursor CLI, then rerun |
| Copilot | Not found | Unavailable | Install/configure its CLI, then rerun |
| Trae | Not found | Unavailable | Install/configure its CLI, then rerun |
| Qwen Code | Not found | Unavailable | Install/configure its CLI, then rerun |

Real execution was run separately with
`node scripts/agent-cli-smoke.cjs --backend <id> --report <file>`.
Reports from this diagnostic are in `/tmp/keepwork-cli-real-<id>-qa.json`;
`/tmp/keepwork-agent-cli-probe-qa-final.json` covers every registered backend.
Those local reports are not release artifacts and may be removed by OS cleanup.
Raw provider failures, account identities and credentials are not copied here.
All-provider acceptance is **incomplete**. Windows and a published browser/daemon
pair were not exercised in this run; deterministic regressions are separate
evidence and do not turn unavailable or untested rows into passes.

### Full-registry rerun and the active desktop service

A second, full-registry Node-source run on the same macOS arm64 machine ran from
14:15 to 14:37 UTC on 2026-11-11. Its report is
`out/agent-cli-verify/automation-rerun-20261111/native-smoke.json`.
It recorded five passes: Codex, WorkBuddy, CodeBuddy, Kimi and Antigravity.
OpenCode timed out in this run despite passing the earlier targeted run.
Antigravity completed both real turns despite the earlier provider-region error.
These differing observations do not establish a permanent platform failure or
universal availability; preserve both runs when diagnosing provider/model and
environment variability.

DeepSeek again failed because the provider rejected its API credentials. Claude
was attempted by this full run and failed; the separate native-account check
reported signed out. Copilot, Cursor, Trae and Qwen remained unavailable because
their CLIs were not found. All-provider acceptance therefore remained incomplete.
This report predates the probe-label corrections described above: its `handshake`
labels for native account/model queries are not evidence of execution-protocol
initialization. Only completed real turns establish execution in this report.

The user's active desktop service was a different process: Rust MCP `0.2.11`,
hosted by desktop `0.2.44` on port 8089. Its health response omitted
`agentSessionApi`, and `GET /agents/backends?backend=workbuddy` returned 404.
At that time Rust had no native agent-session implementation, so the isolated Node
passes do not make CLI connectors work through that active Rust service.
Reinstalling WorkBuddy cannot add the missing HTTP interface.

Rust MCP 0.2.18 provides the native ACP/Codex slice and page-reconnection tool-bridge restoration described above. An existing
0.2.16-or-earlier listener must actually be replaced by the prepared Rust runtime
before those capabilities appear; rebuilding source or changing a manifest does
not upgrade a running process. These historical Node live passes do not validate
the new Rust adapter against real providers.

After the user confirmed continuation, the desktop was switched to the prepared
Node runtime `0.1.52`. This exposed a packaging defect: staged `runtime.json`
omitted `commit`; JavaScript validation recovered it from `app/package.json` in
memory, while the Rust host required it in the manifest on disk. The generated
manifest was repaired using the verified commit from that same staged package.
Port 8089 then resumed service and advertised `agentSessionApi: "v1"`.

Verification against that actual listener passed for both WorkBuddy and Codex,
including two real turns and the file/history checks defined above. Reports are
`out/agent-cli-verify/automation-rerun-20261111/actual-8089-workbuddy.json` and
`actual-8089-codex.json` in the same directory. A managed real browser also opened
the desktop's source server on port 57660, selected WorkBuddy, loaded its model
options, sent a request for `KEEPWORK_REAL_UI_OK` and received that actual reply.
This browser check used neither SDK nor MCP mocks; a screenshot captured the
result. It exercised the same source and port-8089 service as the desktop, but did
not drive the native Tauri window itself.

The permanent stage/bundle/package metadata fix passed 30 Node tests and 12 Rust
tests, including cross-host manifest validation. Final source versions are
MCP/extension `0.1.53` and Rust desktop `0.2.45`. The running service stays on the
verified `0.1.52` artifact to avoid another interruption; these source version
bumps do not mean the running process was upgraded. Other providers retain the
individual limitations recorded above. Unsupported-service settings now offer
MCP connection settings and AI diagnosis, without treating a missing server
interface as a reason to reinstall or log into a CLI.

## Automatic CLI discovery

`src/core/agentCliProcess.ts` resolves all registered backends without executing shell
profiles or installer scripts. Explicit `KEEPWORK_CODEX_PATH`,
`KEEPWORK_WORKBUDDY_PATH`, `KEEPWORK_COPILOT_PATH` settings take priority. An invalid
explicit path fails clearly instead of silently selecting another installation.
Then Keepwork searches PATH, common CLI/package locations and desktop bundles.
Cursor's generic `agent` alias must resolve to its official `cursor-agent` entry;
an unrelated executable named `agent` (for example another vendor's CLI) is not
evidence that Cursor is installed. An explicit `KEEPWORK_CURSOR_PATH` remains an
operator-selected override.
Paths with spaces are passed as arguments, never concatenated into a shell command.

- Windows: user npm prefix, `.local/bin`, Scoop shims, WinGet Links,
  `%LOCALAPPDATA%/codebuddy/bin`, configured npm prefix, and known desktop locations
  under Program Files, LocalAppData and LocalAppData/Programs. Codex versioned
  desktop binaries use the newest file. npm `.cmd` launchers resolve to Node entries,
  including extensionless `bin/codebuddy` files.
  Cursor also uses `%LOCALAPPDATA%/cursor-agent`. Open-source Trae Agent uses
  `trae-cli` from PATH or common user executable locations such as `.local/bin`.
  `KEEPWORK_TRAE_PATH` can select a nonstandard installation. Proprietary
  `traecli` / `traex` and `TRAECLI_INSTALL_DIR` are not Trae Agent discovery evidence.
- macOS: `.local/bin`, npm prefixes, Volta, NVM Node versions, `/opt/homebrew/bin`,
  `/usr/local/bin`, `/usr/bin`, `/Applications` and `~/Applications`. Known Codex /
  ChatGPT resource binaries and WorkBuddy / CodeBuddy unpacked CLI entries are checked.
  GUI applications with a minimal inherited PATH can still discover these locations.

Desktop-bundled WorkBuddy is a fallback after standalone CLI installations. A
bundle can support ACP but lack interactive login modules; use the official
[CodeBuddy CLI installation](https://www.codebuddy.cn/docs/cli/installation) in that
case. Discovery does not read credentials, log in, install, or change PATH.
A successful handshake does not establish authentication or real tool execution.
ACP startup failures report the selected CLI path, exit code or signal, and
whether initialization completed, with the registered native launch/login commands
for diagnosis. Raw stderr is not included because provider output may contain
credentials. A failed startup never causes an automatic prompt replay.

Copilot CLI and Cursor reuse their daemon-lifetime ACP process and model cache.
WorkBuddy and CodeBuddy share a prompt-free discovery process and cached models,
but each owned session starts its own CLI process with the selected primary folder
as its OS working directory. These providers capture environment context at startup;
passing only ACP `session/new.cwd` leaves the daemon's directory in that context.
Session continuation reuses its process; reconnect restores the saved workspace as
the launch directory. Capability refresh does not restart active session processes.
Regression tests cover concurrent workspaces, relative file reads, continuation,
restart and shared discovery in `scripts/agent-backends.test.cjs`.
Regression `KWMCP-BUDDY-CWD-001` failed before the fix for both Buddy backend IDs:
the child read its startup directory instead of either selected root. On Windows
(2026-10-08), a real WorkBuddy context-only diagnostic also reproduced the inherited
repository path before the fix and returned the selected temporary root afterward.
This diagnostic did not exercise native file mutation or all-provider acceptance.
Model-dependent thought options come from native configuration, and disappear when unsupported.
The VS Code Copilot MCP provider is a separate editor integration; registering
Keepwork tools there does not export the editor's language models to AIChat.

`GET /agents/backends` includes optional `cli: {path, source}` for the selected
entry (`configured`, `PATH`, `common`, `npm`, or `desktop`). Verification reports
preserve it. A failed connection does not cache a missing executable forever;
reconnection searches again after installation. An already running provider stays
on its selected process until it disconnects. Nonstandard locations use the explicit
path settings; updated daemon environment settings require restarting its host.

Run `node --test scripts/agent-cli-discovery.test.cjs` for deterministic Windows and
macOS directory fixtures. macOS fixture coverage is not a real macOS acceptance.

Cursor's official Windows installer can supply `.cmd` / `.ps1` wrappers instead
of a top-level EXE. Discovery resolves complete dated packages under
`%LOCALAPPDATA%/cursor-agent/versions` and launches their bundled `node.exe` with
`index.js acp`, without evaluating the wrappers. The installation procedure is
packaged in `skills/agent-cli-verify/references/install.md`, also exposed through
`keepwork://skills/agent-cli-verify/references/install.md`.

## Provider launch contracts

### Reusable provider maintenance

Development maintenance Skills live in `.github/skills/agent-cli-maintenance/references/providers/<id>.md`, with `.github/skills/agent-cli-maintenance/SKILL.md` as the shared entry. They are not product catalogue entries or editor chat Skill contributions. The canonical manifest is `.github/skills/agent-cli-maintenance/config/providers.json`; generated runtime copies live under `skills/agent-cli-verify/references/`. Runtime installation references live in `references/providers/<id>.md`, exposed through MCP resources and explicitly synchronized to AIChat by `scripts/sync-agent-cli-skills.cjs`.

Run `node .github/skills/agent-cli-maintenance/scripts/maintain.cjs --online --url http://127.0.0.1:8089`
to collect public-document digests, npm stable metadata and targeted native
capability results. `--previous` detects drift; `--acceptance` accepts recent
same-platform/architecture real smoke evidence; `--strict` rejects incomplete
all-provider verification. Reports keep missing, failed, unauthenticated and
untested results, and never automatically install, update, infer or publish.
The initial workflow has no automatic schedule. Validate with
`node --test scripts/agent-cli-maintenance.test.cjs scripts/creation-skill-build.test.mjs`
and the existing agent protocol/session suites before product release.

The central registry owns provider names, aliases, native launch arguments, npm
packages and terminal login/install instructions. All providers use the same
owned HTTP session, submission, event, permission and archive APIs. WorkBuddy and
CodeBuddy use the same engine but have separate backend identities and host caches.

| Backend | Native CLI entry | Protocol source |
| --- | --- | --- |
| claude | `claude --print --input-format stream-json --output-format stream-json --verbose --permission-prompt-tool stdio` | [Official headless guide](https://code.claude.com/docs/en/headless), [official SDK transport](https://github.com/anthropics/claude-agent-sdk-python/blob/main/src/claude_agent_sdk/_internal/transport/subprocess_cli.py) |
| cursor | `agent acp` (also discovers `cursor-agent`) | [Cursor ACP](https://cursor.com/docs/cli/acp) |
| trae | `trae-cli run --file <task> --working-dir <root> --trajectory-file <result> --console-type simple` | [Open-source Trae Agent CLI](https://github.com/bytedance/trae-agent/blob/main/trae_agent/cli.py) |
| qodercn | `qoderclicn --acp` | [Qoder CN ACP](https://docs.qoder.cn/cli/acp) |
| qwen | `qwen --acp` | [Official CLI source](https://github.com/QwenLM/qwen-code/blob/main/packages/cli/src/config/config.ts) |
| gemini | `agy --input-format stream-json --output-format stream-json` (stable backend key; legacy Gemini histories stay readable) | [Antigravity installation](https://antigravity.google/docs/cli/install/) |
| kimi | `kimi acp` | [Kimi commands](https://www.kimi.com/code/docs/en/kimi-code-cli/reference/kimi-command.html) |
| codebuddy | `codebuddy --acp` | [CodeBuddy ACP](https://www.codebuddy.cn/docs/cli/acp) |
| opencode | `opencode acp` | [OpenCode ACP](https://opencode.ai/v2/docs/cli/acp/) |
| deepseek | `dsh --profile acp` | [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness) |

### Open-source Trae Agent

The `trae` backend selects [ByteDance Trae Agent](https://github.com/bytedance/trae-agent),
whose Python package exports `trae-cli`. It does not select the TRAE IDE or the
enterprise TraeCode `traecli` / `traex` products. Upstream requires Python 3.12
or newer; its source setup is `git clone`, then `uv sync --all-extras`. The
catalog also provides an isolated `uv tool install --python 3.12
git+https://github.com/bytedance/trae-agent.git` recipe, derived from the package
entry point and [uv tool documentation](https://docs.astral.sh/uv/guides/tools/).
These recipes are documented source/package contracts, not native Windows/macOS
installation acceptance. Git and uv must be installed separately when needed.

Configure the chosen model provider through upstream `trae_config.yaml` or an
absolute `TRAE_CONFIG_FILE`. Credentials and model selection remain provider
owned; Keepwork does not read or return the configuration, run `show-config`,
or accept model-service keys from the browser. `trae-cli --help` is help, not a
login or a credential check. Authentication remains unknown until supported
native evidence establishes it. No TRAE enterprise login is required by this
open-source package.

Trae reports additive backend fields `aichatContext: false`,
`executionMode: "one-shot"` and `supportedModes: ["craft"]`. A new AIChat client
uses those explicit fields for plain local-folder Craft tasks and shows the
limitation before submission. Missing fields retain older peer behavior; the
client does not infer protocol semantics from product versions. Every explicit
turn creates an independent native run. Previous prompts, results and native
tool state are not replayed into the next task. AIChat's owner-scoped transcript
and request receipts remain readable and reconnect does not repeat a task.
Existing sessions requiring the former scoped AIChat tool contract cannot
silently downgrade into independent runs.

Trae's upstream CLI has no ACP, native catalog/load/resume, per-tool approval
callback, enforced Ask/Plan mode, image-turn or reasoning-effort contract. Those
requests fail before launch with a bounded feature error. AIChat webpage tools,
cloud-only workspaces and scoped MCP server binding are unavailable for Trae;
other harnesses and ordinary operations retain their existing behavior. Older
AIChat clients that request scoped tools receive an explicit feature error,
without an automatic plain-task retry. Native task success must be established
from the completed trajectory, not merely a zero process exit. Interrupted,
invalid or missing trajectory results do not become successful executions.

### Claude native stream-json

Claude uses one child per native session, `--session-id` for new sessions and
`--resume` on recovery. Selected reference roots are forwarded with `--add-dir`.
Model control, text/thought streams, complete messages, tool results, permission
callbacks, AskUserQuestion and interruption are normalized. Complete blocks replace
stream deltas instead of duplicating them. Native permission policy is preserved:
no permission-bypass flags are added. Unknown controls fail explicitly. Startup
errors, invalid output, process crashes and timeouts do not cause prompt replay.
`cli-executable` in a probe report is only a version check; protocol verification
occurs at native session creation. An executable check alone leaves authentication
unknown; the separate read-only native auth-status query may confirm it.

### Claude provider configuration

The Node and Rust daemons support the same Claude provider configuration API for
named profiles with a base URL, a write-only credential, a default model and optional
Sonnet, Opus and Haiku model mappings. Choose either bearer-token authentication
(`ANTHROPIC_AUTH_TOKEN`) or API-key authentication (`ANTHROPIC_API_KEY`), according
to the provider's Anthropic-compatible endpoint. This feature configures the
native Claude process; it does not translate other providers' API protocols.

Profiles and the active selection persist locally for this daemon user and are
shared by its Harness clients. **使用本机默认配置** restores the normal native CLI
configuration. Activating or editing a profile affects only Claude processes
started afterwards. Existing processes retain their original configuration;
resuming a conversation after its process exits uses the current selection.
An explicit session model takes precedence over the profile's default model.
Leaving the profile model empty selects Claude's `default` model setting, rather
than inheriting a model ID from a previous provider's native settings. Configured
model IDs appear in discovery as choices; this does not verify provider support.
Delete an active profile only after selecting another profile or native
configuration. Switching never interrupts work or replays a prompt.

The configuration API uses the existing allowed-Origin, `X-Agent-Owner` and
optional bearer-authentication checks. Local profiles are saved in
`~/.keepwork-mcp/claude-profiles-v1.json` with mode `0600`; credentials are stored
there in plain text. Credentials are accepted only on writes; list and mutation
responses expose `hasSecret`, never the credential value. Launches use a private
temporary `--settings` file, removed when its process exits, so native settings
cannot overwrite the selected endpoint or credential. Unrelated native settings
remain loaded, and managed policy keeps its native precedence. Native mode adds
no provider override. The daemon does not edit the user's Claude settings, login
or permission files. Saving a profile does not establish successful authentication
or inference; native account checks remain the authority for account status.

| Endpoint | Request / result |
| --- | --- |
| `GET /agents/claude/config` | Contract `version: 1`, saved profile metadata and active selection; no credential values |
| `POST /agents/claude/config/profiles` | `{name, baseUrl, authType: "apiKey" \| "authToken", secret, model?, sonnetModel?, opusModel?, haikuModel?}` creates a profile |
| `PATCH /agents/claude/config/profiles/:id` | Edit the same fields; an omitted `secret` preserves its saved value |
| `DELETE /agents/claude/config/profiles/:id` | Delete an inactive profile |
| `POST /agents/claude/config/activate` | `{profileId: "<ID>"}` activates a profile; `{profileId: null}` selects native configuration |

This is an additive Node and Rust Harness feature. `/health` advertises
`claudeConfigApi: "profiles-v1"`; clients confirm the contract through a successful
`GET /agents/claude/config` response with supported `version: 1`. An older runtime
without the capability or route keeps ordinary Claude chat and account
operations available. Do not infer support from product versions. Model caches
must be invalidated when the active configuration changes, and model data from
processes started under an older configuration must not enter the current catalog.

Reference contracts: [CC Switch configuration](https://github.com/farion1231/cc-switch-website/blob/main/public/docs/en/5-faq/5.1-config-files.md)
and [Claude gateway credentials and settings precedence](https://code.claude.com/docs/en/llm-gateway-connect).

Cursor question and plan extension calls become interactive cards. Answers map
labels to native option IDs; invalid answers remain pending. A plan is not approved
without the user's response. Ambiguous extension session routing is rejected.
ACP model configOptions use `session/set_config_option`; older model lists keep
using `session/set_model`. Missing native `loadSession` support is still an error.

The packaged verification backend catalogue is checked against the runtime registry.
All-provider runs include every expected provider plus any newly advertised IDs;
older daemons cannot silently omit the new backends. Targeted runs remain targeted.
The registry currently contains 12 backend IDs; WorkBuddy and CodeBuddy share one
native engine. Protocol and browser fixtures do not establish native availability.
Real acceptance requires the corresponding native CLI, compatible version and
provider login on each tested system. Directory fixtures are not real macOS or
Windows acceptance.


## Scoped AIChat context and MCP

Health advertises `agentContextApi: "v1"`. The frontend registers
`POST /agents/contexts/:conversationId` with `{pageId,generation,revision,instructions,tools}`,
then sends credentials and sanitized workspace providers to the separate `/credentials`
endpoint. Credentials stay in runtime memory. `/events` is a conversation-specific SSE
channel; `/result` checks owner, page generation and outstanding call ID. Existing global
AIChat presence remains available for legacy clients and is never used to guess this target.

`aichatToolBridge.ts` owns bindings and the ephemeral loopback capability endpoint.
`aichatToolProxy.ts` supplies a bundled, dependency-free stdio proxy source, launched by
Node (Electron sets `ELECTRON_RUN_AS_NODE=1`). No generated proxy file or user-global CLI
configuration is needed. The proxy exposes `aichat_list_tools` and `aichat_call_tool`.
`aichatNativeTools.ts` obtains normal Keepwork MCP tools through a distinct MCP connection;
web forwarding excludes those tools. MCP schemas are validated by the SDK JSON Schema
validator. Refresh, timeout, cancellation and disconnect never replay dispatched mutations.

Configured sessions add a versioned instruction block at each turn. Native provider
instructions and tool settings remain in effect; user-visible snapshots strip AIChat's
block. New cloud-Primary sessions get their own temporary local working directory; business
files remain cloud files. Old unconfigured CLI sessions remain readable and require a new
chat to opt into the MCP bridge. Copilot ACP versions that ignore session-level MCP settings
get a dedicated process with `--additional-mcp-config`; all other ACP adapters pass the
native `mcpServers` descriptors. Model probes are never adopted as configured task sessions.

`aichatWorkspaceFiles.ts` supplies `workspace_file` while pages are closed: explicit aliases,
PersonalPageStore-compatible text storage, read-only website/research providers, and durable
Git drafts. It rejects path escapes and tracks observed contents/overlay revisions. Browser
migration uses import/verify/ack; commits clear only matching versions. Login revocation or
runtime restart invalidates in-memory grants, without deleting drafts. Live Paracraft remains
web-only. Cloud binary conversion and CDN directory enumeration are not provided.

Verification: `node --test scripts/aichat-tool-bridge.test.cjs scripts/agent-backends.test.cjs`.
Real isolated tool checks: `node scripts/aichat-cli-context-smoke.cjs <backend...>`; this
explicit command uses real model quota. Only its named, read-only fixture tools may be
approved automatically. Other permissions/login require the user. Reports go to `.test-runtime/`.
2026-10-07: WorkBuddy and CodeBuddy passed two turns plus reconnect (three real tool calls
each). Copilot's scoped tool calls worked, but the second answer timed out; full acceptance
is incomplete. Codex model connection retried/timed out, Cursor required login, Gemini ACP
initialization timed out, and Claude/Trae/Qwen/Kimi/OpenCode were not installed. Protocol
fixtures passed for all 11; those results do not substitute for native platform acceptance.

### Gemini authentication on Windows (2026-10-14)

Gemini ACP launches and owned interactive terminals inherit the current user's enabled
Windows static HTTP/HTTPS proxy when no explicit `HTTP_PROXY`, `HTTPS_PROXY` or
`ALL_PROXY` variable exists (case-insensitive). Explicit variables, including empty
values, win. The parent environment and Windows settings are not modified. PAC-only
and SOCKS-only configurations are not converted. Existing `NO_PROXY` wins; otherwise
loopback hosts and explicit Windows bypass entries are included. Windows `<local>`
has no exact portable environment equivalent and is not expanded to every short hostname.

Regression `GEMINI-AUTH-PROXY-001`: `node --test scripts/cli-proxy-environment.test.cjs`
checks parsing, override precedence, disabled settings and the actual ACP/PTY spawn
environments. In isolated copies, removing either environment handoff independently
fails the launch test (controlled mutations, not historical-revision verification).

On this Windows machine with Gemini CLI 0.64.0, the running daemon reported a direct
Google OAuth token-exchange timeout. The source adapter with proxy inheritance reached
the service, which then rejected the client with “This client is no longer supported
for Gemini Code Assist for individuals” and directed the account to
`https://antigravity.google`. This is an upstream account/service blocker, not successful
authentication or generation. No credentials were read, copied or replaced; no account
or provider was switched. Runtime tests do not override this live failure. Source changes
must be included in the next Keepwork MCP runtime update to affect an already-running daemon.

### Antigravity replacement (2026-10-14)

The `gemini` registry entry now discovers `agy`, advertises protocol `antigravity`,
and instantiates `AntigravityHarness`. Installers and runtime references are generated
from the reviewed official native PowerShell/bash recipes. Windows discovery includes
`%LOCALAPPDATA%/agy/bin`; `KEEPWORK_ANTIGRAVITY_PATH` overrides discovery. A stale
`KEEPWORK_GEMINI_PATH` cannot select the retired binary. The proxy fallback above
applies to agy launches and login terminals.

The adapter retains a process per conversation, parses `init`/`step_update`/`result`,
resumes only the returned native `conversation_id`, uses native model discovery and
preserves local history without replay. Old Gemini ACP records remain readable but
reject new turns with a new-chat instruction. Scoped MCP configuration is written
only in a host-owned launch folder, with user roots supplied through `--add-dir`;
capabilities stay in child environment memory. Native headless tool denials (including
`SUCCESS` plus `denied_actions`) fail the turn. No blanket permission grants or
global configuration changes are made. Ask/Plan use `--mode plan`.

Regressions: `node --test scripts/antigravity-harness.test.cjs` covers discovery,
streaming, multi-turn process reuse, exact native resume, local history migration,
scoped MCP, Unicode, denial, crash and interruption. A controlled mutation removing
the denial check fails the completed-vs-failed assertion. Real Windows agy 1.3.4
model discovery and three conversational turns (two plus restart/resume) passed;
`out/antigravity/native-turns.json` records one unchanged native conversation ID.
The real MCP probe discovered the bridge but native permission policy denied its call;
MCP-tool execution is not accepted. The generic read/write smoke also failed, including
temporary-folder cleanup; it must not be reported as passing. macOS was not run.

### Configuration-only guide discovery

Normal HTTP and stdio MCP sessions omit `agent-cli-verify` and all installation/provider references from resource discovery. `ServerRuntime.includeSetupGuides` explicitly opts a configuration or developer-catalog context into the existing resource URIs and read handlers. The dashboard uses this opt-in for inspection, without advertising setup resources to connected agents. Second Brain setup continues to load its selected provider configuration on demand.

### Account display metadata (2026-10-20)

Targeted backend status returns an optional `account` display object, whitelisted by
`agentAccount.ts` to email, username, name and API-key type. Native credential objects
are never forwarded. Codex uses its existing `account/read`; Claude attempts the
read-only `auth status` JSON command with a five-second bound, preserving executable
and unknown-auth fallback on unsupported versions. A valid signed-out JSON result
(exit code 1) clears identity. Refresh invalidates the existing capability cache.
Identity is not added to session snapshots or persisted history. Other adapters
currently provide no identity; clients must label it unavailable, not infer it from
connection success or the Keepwork user. No credential-file or keyring scraping.

Validation: `node --test scripts/agent-account.test.cjs` covers every backend's
response whitelist/refresh and Claude signed-in, signed-out and older-CLI behavior.
Claude command source: https://code.claude.com/docs/en/cli-reference .

### Persistent Codex command approval

`POST /agents/personas/:id/respond` and the session respond route accept `decision: { acceptWithExecpolicyAmendment: { execpolicy_amendment: string[] } }` only for a live, owned Codex `item/commandExecution/requestApproval` that offered exactly that token array in `availableDecisions`. Empty, malformed, extra-field, changed-prefix, other-provider and other-operation objects are rejected without consuming the pending request. Native owner-tool approvals remain single-use only.

Session snapshots add server-generated `decisionCapabilities.execpolicyAmendment` to each pending request; persona snapshots preserve it. This is an additive capability for new clients, not a native request field. Clients without it must keep persistent actions disabled. Once accepted, Codex receives its native decision unchanged and owns persistence and future policy matching; the daemon does not edit rules files or bypass native policy. Session grants and single approvals remain distinct. Verified against locally generated Codex CLI 0.162.1 app-server JSON schema on 2026-10-20.

Tests: `scripts/agent-approval.test.cjs`, `scripts/agent-sessions.test.cjs`, `scripts/personas.test.cjs`; cross-repository UI/HTTP/stdio regression in AIChat `tests/e2e/persona_persistent_approval.test.mjs` starts `scripts/fixtures/persona-approval-server.cjs`. The fixture uses a separate fake Codex process and temporary simulated rules, never real credentials or native policy files. Actual installed Codex persistence has not been exercised.

### Persona-scoped automatic CLI approval

Persona `respond` additionally accepts `acceptForConversation` and `acceptAlwaysForPersona` when the current owned request has server-generated `decisionCapabilities.autoApproval`. Persona views advertise `personaApprovalScopes: ["session", "always"]` only for these requests. The choices are service policy, not native decision strings: AgentSessions sends ordinary `accept` (or turn-scoped permissions) for eligible requests across subsequent native tasks. Never persist these strings as CLI rules.

Conversation grants live only in memory, expire on context clear/service restart, and persistent `cliApprovalGrant` lives only in the local persona record. Both bind owner/persona/root/backend, are never accepted via upsert, and can be revoked with `POST /agents/personas/:id/approval-revoke`. Persona snapshots expose `cliApproval.scope` for the persistent UI indicator. Questions, mandatory `requiresUserDecision`, unknown methods and explicitly unoffered accepts are excluded; worker `run_terminal` confirmation and terminal deny-list remain unchanged. AgentSessions automatic approval state itself is transient, removed on archive and reapplied by Personas only when the local scoped grant matches.

Regression: AIChat `AICHAT-PERSONA-AUTO-APPROVAL-001` uses real persona UI/HTTP/session/stdio and restarts isolated backend instances; backend tests verify owner/root/backend isolation and mandatory question exclusions.


## Dashboard CLI 账号页（2026-10-21）

Dashboard 的“CLI 账号”分类页按注册表展示全部后端，支持全部、已安装、已登录、未登录、待确认筛选。
首次只发现安装路径，不自动启动全部 CLI；“检测账号”和“检测全部账号”调用现有原生状态查询，显示可确认的用户名、名称或邮箱。
未提供身份字段时明确标注，不能将 CLI 可执行文件存在当作已登录；不读取凭据文件。Antigravity 当前没有已核实的独立用户名查询命令。

`GET /agents/accounts` 返回发现结果和经过登记的登录／登出操作步骤，不执行命令。
Dashboard 复用按来源隔离的 `/terminal/sessions`：登录或登出打开可见 xterm，使用解析得到的本机可执行文件；需要 `/logout` 等原生交互时，等 CLI 菜单出现后点击下一步。
Qoder CN 使用独立的 `qoderclicn`。macOS 常见路径为 `~/.local/bin/qoderclicn`，Windows 使用官方脚本注册的用户路径 `%USERPROFILE%\.qoder-cn\bin\qoderclicn\qoderclicn.exe`。可在 MCP 进程中设置 `KEEPWORK_QODERCN_PATH` 指定路径。
使用 `qoderclicn login` 完成 [Qoder CN 授权](https://docs.qoder.cn/cli/acp)，再检查 ACP 会话和模型。登出需在交互界面输入 [`/logout`](https://docs.qoder.cn/cli/commands)。
如果登录后模型列表为空，运行 `qoderclicn --list-models` 核对可用模型。在 CLI 里使用 [`/usage`](https://docs.qoder.cn/cli/usage) 查看套餐与额度，确认后再重试连接。
旧国际站 `qoder` 和千问办公 `qwenwork` 会话保留只读历史。使用 Qoder CN 请新建会话。

Qwen Code 通过 `/auth` 管理账号，不提供未经核实的独立登出命令。用户完成授权后点击“完成并检测账号”；命令成功发送不等于登录／登出成功。
终端输入失败不自动重发；关闭只结束本页账号终端，不停止其他任务或共享 MCP。关闭浏览器后未清理的终端沿用服务现有闲置回收机制。

浏览器同源 GET 不携带 Origin 时，仅在 Fetch Metadata 为 same-origin、Referer 为当前监听端口的 localhost/127.0.0.1 Dashboard 且 Host 一致时补齐来源。
外部 Origin、不同端口和不同 Referer 均不能获得该兼容路径；原有 token 校验不变。终端组件按需加载，CSP 仅增加 Keepwork CDN 已使用的三个固定 xterm 资源。

验证：`scripts/agent-account-actions.test.cjs` 覆盖全部后端步骤及平台路径引用；`scripts/dashboard-cli.test.cjs` 覆盖浏览器筛选、身份转义、交互、故障不重发和窄屏布局；`scripts/dashboard.test.cjs` 覆盖实际 HTTP 账号入口鉴权及 PTY 归属。模拟账号验证不代表真实平台登录验收。

本次源码验证：共享 TypeScript / 仓库布局检查通过；相关 MCP 回归 125 项通过（macOS 临时目录使用 `/private/tmp`，避免系统 `/var` 别名导致既有路径断言差异）；最终 Dashboard / 操作目录 6 项通过。AIChat 相关浏览器 5 项通过，Node 24 项通过、Windows 专用 1 项跳过。未发布或重启在用服务，未执行真实账号登出。

CLI 账号页使用紧凑卡片与顶部状态计数，已确认在线优先。绿色“在线”仅表示原生检测已登录、可用且无模型／连接错误，不代表有后台任务运行；待确认／未登录为琥珀色，异常为红色，未安装为灰色，检测中为蓝色。颜色始终配文字，未知状态不会显示为在线；详情默认折叠。


## Native Codex history in AIChat

`GET /agents/native-codex?cursor=` exposes paged metadata from `thread/list`
(across model providers; CLI, VS Code, exec and app-server sources; unarchived).
`GET /agents/native-codex/{threadId}` attaches the selected history to an owned
session and reads `thread/read` without resume. The returned session ID uses the
existing turns/interrupt/respond endpoints; the first explicit send resumes the
original thread in Ask mode. The default route uses the daemon's configured
Codex home.

When `/health` advertises `agentNativeAccountApi: "codex-profiles-v1"`, AIChat
can also query each named account via `/agents/account-native-codex`. Each
account has its own pagination cursor. The daemon resolves the profile in the
requesting owner's roster, including registered GrokX homes. Matching thread IDs
in different profiles have distinct wrapper IDs. Refresh and explicit continuation
use the original profile via `/agents/account-sessions/:id`. Older daemons
provide only the default native catalog, while saved AIChat conversations retain
their existing account bindings.

Known sessions belonging to another owner are excluded/rejected. Catalog access
uses the existing Origin, owner and optional pairing-token checks. AIChat cloud
access additionally uses its same-account relay. On macOS, an open native Codex
session can report `externalBusy` when an unfinished turn and a live Codex writer
are both found in that account's verified rollout. AIChat uses this for the typing
indicator during a turn started outside AIChat, including in GrokX. Native
activity is best effort across processes. The originating process retains
terminal control, and existing request IDs prevent duplicate daemon turn submissions.

## Other native CLI histories

Generic endpoints: `GET /agents/native-sessions/{backend}?cursor=` and
`GET /agents/native-sessions/{backend}/{threadId}`. Codex aliases remain supported.

| Backend | Discovery and continuation |
| --- | --- |
| WorkBuddy / CodeBuddy | Read `$CODEBUDDY_CONFIG_DIR/projects` (default `~/.codebuddy/projects`) JSONL; existing ACP load/prompt with original ID/cwd. Shared namespace prevents duplicate owner attachments. |
| Claude Code | Read `$CLAUDE_CONFIG_DIR/projects` (default `~/.claude/projects`) JSONL; native `--resume` through the stream-json adapter. |
| Copilot / Cursor / Qoder CN / Qwen Code / Kimi / OpenCode | Installed ACP v1 must advertise `sessionCapabilities.list` and `loadSession`; list metadata, replay via load, prompt same ID. Unsupported versions fail explicitly. |
| Trae Agent (trae key) | No native session catalog/load/resume contract. Existing AIChat transcripts remain readable; every explicit turn launches an independent task. |
| Antigravity (gemini key) | Native discovery not implemented: installed CLI exposes conversation resume but no verified metadata catalog including cwd. Existing AIChat sessions remain supported. |

Disk projection is bounded to 1,000 recent valid records per provider and the last
2 MB of text history, excluding nested subagent files and configuration/credentials.
Original transcripts are never written by discovery. Opening ACP history loads the
session to replay it but sends no prompt; Codex/Buddy/Claude reads do not resume.
Existing receipts, ownership, approvals and working-directory checks remain
authoritative. This does not steer an unrelated running terminal.

Protocol references checked 2026-10-29: [ACP session list](https://agentclientprotocol.com/protocol/v1/session-list),
[ACP load](https://agentclientprotocol.com/protocol/v1/session-setup),
[CodeBuddy ACP](https://www.codebuddy.cn/docs/cli/acp), and
[Claude persistence](https://code.claude.com/docs/en/agent-sdk/sessions).
Installed WorkBuddy lacks session/list; project transcript format was verified
against the installed CLI and read-only local history. Other ACP engines and Claude
are fixture-tested here, not claimed as live installed acceptance.


### Native Codex workspace discovery

Native session snapshots optionally include `nativeWorkspace: {version: 1, roots,
complete, error?}`. Discovery reads the bounded first JSONL metadata record at the
Codex-owned `thread.path`, confined by realpath to `CODEX_HOME/sessions` or
`CODEX_HOME/archived_sessions`, and requires an exact `session_meta.payload.id` match.
Only `runtime_workspace_roots` is used; credentials, instructions and message text
are not interpreted. The cwd remains first. Missing paths/legacy metadata return
`complete: false` with the primary root; invalid explicit roots return a feature-specific
error. Directory existence is checked by the normal client folder binding flow,
so missing extras are not silently discarded. Legacy `roots`, routes, send payloads
and source-session permissions stay unchanged. Opening/refreshing never resumes a
thread. AIChat uses this additive metadata to create a Craft chat with a workspace
group; older clients continue consuming the existing snapshot fields.

Validation: `node --test scripts/codex-workspace.test.cjs scripts/agent-sessions.test.cjs`.
