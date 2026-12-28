# Long-lived AIChat Agents

### Visible WeChat messages on Windows and Mac

Click a preview and choose **读取可见消息** to switch chats and inspect up to 20 complete text bubbles from the current window. Switching may mark a chat read. Text recognition can be inaccurate. No image, file, voice or full history import is provided. The model can use this text when you explicitly request a draft.

For an open private chat, **开启自动回复 → 确认开启** grants the current persona access to this chat for the current connection. Keep WeChat in the foreground, at the bottom of the conversation with an empty editor. The first screen only establishes a baseline. A stable new incoming message and up to five previous visible messages are passed to the persona model. The reply uses the existing WeChat generation policy without private workspace retrieval. A verified unchanged transcript and an idle foreground window are required before the helper pastes, checks the text and clicks Send once. This may replace the clipboard. No backlog is sent when observation resumes. Use **停止自动回复** in the list to revoke access. A new connection requires a new grant.

The Mac adapter requires macOS 14 or later, a signed WeChat application, Screen Recording permission and Accessibility permission. It uses ScreenCaptureKit for a single window and Vision for local recognition. Use the standard light chat layout with the session sidebar expanded. Unrecognized layouts stop the action. Check the connection and sending workflow with File Transfer Assistant on the target Mac before enabling replies.

### Connecting WeChat on Windows

In the Windows Rust desktop app, click **微信** to connect to the single open WeChat main window. If no window is visible, open WeChat, sign in and click **重新检查**. If several windows match, choose one in the panel. Click **填入微信** to place a draft for manual sending. **渠道设置 → 高级授权** opens the optional picker for other permissions.

For supported Qt previews, **直接发送** authorizes only the displayed text and selected chat. Leave the mouse and keyboard idle. The helper selects the verified chat, pastes into an empty editor or checks an existing draft, and uses the clipboard to compare the text before clicking the green button once. This replaces clipboard contents. A different draft blocks the action. A cleared input indicates local submission only. If the result is uncertain, check WeChat before taking any further action.

The desktop requires a fresh trusted button click for each `submit-target-text` request. Both `wechatSubmitTextVersion: 1` on the desktop and `windowsSubmitTextVersion: 1` in the preview are required. The helper verifies the signature over the owner, persona, draft session, timestamp, snapshot, name and body, rejects reused clicks and returns `submitted`, `blocked` or `unknown`. This never enables background messaging or automatic replies.

Direct discovery requires both a capable desktop and a matching local helper. The main document bridge signs a fresh challenge after a trusted click. The helper verifies the short-lived receipt against its launcher's public key, the request origin and owner, persona and optional opaque window choice before discovery. The previous explicit `connect-windows` picker remains available independently.

For an account that WeChat declines to sign in on the web, open the chat list in the signed-in Windows WeChat client. In the persona's WeChat panel, choose **连接 Windows 版微信**, select its main window and confirm in the local picker. **检查 Windows 微信** reads the visible conversation list on demand. Keep the list at the top for pinned previews or the first five visible conversations. The panel reports when the client cannot expose a preview through Windows accessibility.

If Windows exposes only the Qt window, connecting or refreshing can show **仅可预览会话**. The helper uses local Windows Chinese OCR on the selected window's list, up to five complete rows. Leave the list expanded and scrolled to the top. Names and summaries may be inaccurate. This mode clears chat read and direct send grants and stops automatic replies. Once WeChat exposes accessible chat controls, reconnect and authorize the desired features again.

On a supported Rust helper, choose **填入微信** for a manual or reviewed persona draft. Open the intended chat yourself, click the right half of its input area, then click **填入当前输入框** on the floating prompt. This replaces the clipboard with the draft and requests a single paste. Check both the conversation and the text in WeChat before sending manually. The prompt closes on cancellation, loss of foreground or timeout. Existing selections can be replaced by a paste.

The optional `windowsDraftFillVersion: 1` capability uses a per-connection `draftSession`. The owner posts `{action:"fill-windows-draft",windowsDraftFillVersion:1,draftSession,text}` on the existing persona WeChat route. No OCR target, background request, chat read or send permission is used. Neither `paste-requested` nor `canceled` means delivered. Check the input before retrying an uncertain outcome.

To select the chat automatically, reconnect and check **允许自动切换会话并填入草稿** in the native picker. This grant is separate from direct sending. In AIChat select a unique visible chat, write or review the draft and click **填入微信**. Leave the keyboard and mouse idle while the window switches. The chat may be marked read. Check the recipient and text and click **发送** yourself. If the client layout is unsupported or the editor cannot be confirmed empty, inspect WeChat and choose **手动定位输入框** for manual placement.

New clients request `windowsTargetDraftVersion: 1` at connection only if advertised. The owner needs `windowsTargetDraftGranted: true` for `fill-target-draft`, which also requires both version fields, the draft session, current snapshot timestamp, exact recipient and body. With Qt previews, the native helper checks the visible name and avatar again, then verifies the highlighted row, title and editor before a single paste. It discards the bitmap locally. A `filled` response means an accessible control returned the requested text. No draft result confirms delivery.

While the page shows the elapsed connection time, use **Alt+Tab** or the taskbar to find **Keepwork · 连接本机微信窗口**. Connecting or manually checking restores the selected window if minimized. You can retry after cancellation or timeout. If the page loses the reply, choose **重新检查** to retrieve the current binding.

If WeChat is hidden in the system tray, the picker tries to restore a single verified main window. On Windows 10, one WeChat process can have hidden windows named both **微信** and **Weixin**. The picker can open the unique tray icon when its label matches exactly one of those windows. If the icon is under **Show hidden icons**, the picker expands the notification area once and checks the windows and icon again before opening WeChat. The picker preselects a single available window. If several appear, choose one yourself. You still need to confirm the connection.

If the picker stays empty, open WeChat from the taskbar or system tray and show its chat list. The picker searches again every 1.5 seconds until it finds a window or the request times out.

The window grant belongs to the requesting persona for the lifetime of the local helper. After disconnecting, restarting the helper, or replacing the window, select the window again. Hourly monitoring uses the web connection.

If the connected helper advertises `windowsSendVersion: 1`, enter `/微信 会话全名：正文` in that persona's chat. By default, review the recipient and message in the Windows prompt and choose **发送一次** for each message. The helper checks the open conversation or locates the exact visible entry in WeChat's conversation list. An existing draft that exactly matches the requested text can be sent as written. A different draft stays untouched. The helper reports whether a new matching message appeared and the editor cleared. If the result is uncertain, inspect the conversation before submitting another message.

The native window picker offers an optional send grant when both client and helper support `windowsSendGrantVersion: 1`. The client includes `sendGrantVersion: 1` in `connect-windows` to request the choice. Only the user can grant it, by checking the option and confirming in the local picker. The default selection and older clients use per-message confirmation. The connected panel reads `windowsSendMode` from the helper. In `confirm` mode the native prompt appears for each message. In `session` mode the current persona can send the owner's explicitly addressed messages through the selected window for this connection. Choose **撤回直接发送授权** to call `revoke-windows-send` and restore per-message confirmation while keeping the window connected. Disconnecting, closing or replacing the selected window, or restarting the helper ends this grant. Selecting a window again starts with the default setting.

Direct sending applies to a message the owner manually submits in the persona composer. When the persona snapshot advertises this capability, the composer includes `sendGrantVersion: 1` on `/messages`. Voice, desktop-pet and legacy requests retain per-message confirmation. An outbox retry reuses the original request ID and negotiation fields across client and helper updates.

The Windows Rust daemon includes the same native window picker and sender used by the Node helper. It checks the system Windows PowerShell 5.1, desktop session and accessibility components before offering a connection. A compatible WeChat client must expose its conversation list and chat controls. Web QR login remains available through the Node helper. An existing Node web binding must be managed there before a Rust window connection can be created.

In the persona composer, an owner can type “发消息给微信联系人小陈说 明天下午见” or “看一下微信联系人小陈给我回复的消息”. The helper executes at most one WeChat operation for that turn and displays the native receipt. Sending requires the conversation's full name. Reading accepts a unique visible name suffix of at least two characters. The local picker has a separate **允许读取指定会话的可见消息** permission. The page negotiates it with `chatReadVersion: 1` when the helper advertises `windowsChatReadVersion: 1`. Conversation previews, schedules and voice input do not grant access to chat contents. Some versions of WeChat expose visible text without sender identity.

Circles supports independent organizations. The legacy `.aichat/circles/organization.json` remains `default`; additional organizations use `organization.<stable-id>.json` in the same directory. The service uses request-local organization selection, independent revisions, preview tickets and owner/brain/organization state. Incoming messages project only into their bound organization; assignments aggregate all organizations while role context remains group-specific. Background refresh enumerates all organizations; unassigned X- groups import only into the default organization. Cross-organization duplicate group bindings are rejected. The frontend and daemon must both be updated for organization creation.

`src/core/personas.ts` owns local identity bindings, one durable transcript per Agent, bounded context, idempotent tasks and a daemon-owned daily scheduler. `src/mcp/personaHttp.ts` is mounted under the existing authenticated, Origin-checked `/agents` namespace. Native CLI sessions use a separate hashed internal owner so they never appear in ordinary AIChat session listings.

All endpoints require `X-Agent-Owner`. Owner keys use the same Origin-bound capability scheme as existing CLI sessions. AIChat profile metadata is portable; local roots, messages, requests, approvals, native session references, schedules and channel bodies remain on this machine. Credentials remain in memory and are selected by owner; a missing owner's login must not fall back to the last different account.

## Endpoints

| Route after `/agents/personas` | Method | Purpose |
| --- | --- | --- |
| empty | GET / POST | List / upsert identity and machine binding |
| `/events` | GET | Owner-only SSE change notices; reconnect then fetch snapshots |
| `/:id` | GET | Identity, status and 50 transcript rows; `before` timestamp pagination |
| `/:id/messages` | POST | Submit `{requestId,text}` exactly once |
| `/:id/read` | POST | Mark current transcript read |
| `/:id/cancel` | POST | Cancel job and pending approvals |
| `/:id/respond` | POST | Answer an owned live request; never auto-approve |
| `/:id/schedules` | POST | Upsert daily `{id,title,prompt,time,timezone,enabled,target?}` or delete with `remove:true` |
| `/:id/bind` | POST | Explicitly attach existing messaging `binding`; does not enable it |
| `/:id/channel-start`, `/:id/channel-stop` | POST | Start/stop this Agent's channel |
| `/:id/inbox` | GET / POST | Get conversations/messages; POST `read`, `pause`, `resume`, `clear` |
| `/:id/reply` | POST | Explicit recipient conversation, idempotent request, automatic takeover |
| `/:id/remove` | POST | Cancel, detach owned listeners, delete Agent data; preserve brain files |

The channel operations delegate to `MessagingService`, maintaining compatibility with existing `/messaging` settings. Bindings are unique by stable platform identity. Message bodies are in a dedicated `messaging-v1/inbox.json`; ordinary status receipts contain no message text. Clears retain delivery tombstones. Active/queued automatic work is cancelled on takeover; work already submitted to DWS may have completed and cannot be recalled.

### Local references in the DingTalk test panel

When messaging options advertise `dingtalkPreviewWikiVersion: 1`, the owner can test a linked DingTalk account with no public folders against the persona's local wiki. The panel posts only `{binding, question}` to `/agents/personas/:id/dingtalk-preview-wiki`. The helper verifies the owner, persona, binding, brain root and empty public scope before and after lookup. It searches only the saved root's `_wiki` for a concise matching definition, heading or labelled fact. The reply is `{matched:true, text, source}` or `{matched:false}`.

The panel shows a match locally and excludes that turn from future model history. A miss continues with the regular preview. Saved public folders, previous helpers, settings chat tools and live responders retain the existing public scope. This lookup never starts a listener, reads a conversation, invokes a model or changes permissions.

## Execution and scheduling

Persona views advertise `peerMessagingVersion: 1`. The owner runtime lists same-owner peers by stable ID, name, the opening sentence of the role (up to 180 characters), and skill names and can call `send_persona_message` for a reply. Explicit `/协作` requests use this runtime before any native CLI submission. The recipient uses its saved role and at most twelve recent messages exchanged by this pair in a text-only Keepwork request. Isolated turns omit pair history. Peer exchanges appear in both transcripts. Each new exchange stores an optional `peerRoute` with the sender ID and the sender and recipient names at delivery. Older clients can still display the message text. The recipient stores the delivery ID before inference, rejects busy deliveries and never replays unknown outcomes. No channel binding or new HTTP route is required.

Owner CLI tasks reuse `AgentSessions` in `ask` mode. Only pre-submission initialization failures can fall back. Completed native sessions are removed from the runtime index where the provider supports it; native CLI history follows provider policy. Cancellation propagates to the owned session.

The Keepwork persona executor now uses `createMcpAgentRuntime` directly in the daemon. It does not call `MessagingWorkers`, launch Chromium, or fetch executable AIChat code. Existing messaging auto-reply workers are unchanged. Persona writes and terminal calls still enter the existing visible owner approval state; cancelled runs cannot start late tools. Runtime metadata is stored under the existing job; active runs become unknown on daemon restart and are not replayed.

Persona snapshots optionally expose `job.output: {text: string}` while an answer is being generated. The browser updates one draft bubble from owner-scoped change notifications and snapshot reads; notifications are coalesced at 100 ms. Only the root executor's visible answer text is shown, excluding reasoning, tool arguments, child-agent output and context summaries. A subsequent model turn replaces the previous draft. Completion removes `job.output` and stores one ordinary answer in `messages`; drafts never enter the transcript, model history or result lookup. Cancelled, failed or interrupted jobs may retain their draft, displayed as incomplete rather than a successful answer. Partial tool-call arguments never authorize execution; existing completion validation and approval checks still apply.

Reconnecting or reopening a persona reads its current snapshot without resubmitting the task. This optional field works with both Node and Rust daemons and preserves existing response fields, request IDs, SSE events and owner/Origin checks. Older clients ignore it and still receive the final answer; clients connected to older services without `job.output` keep their existing final-answer behavior without requiring matching product versions.

`src/core/aichatRuntime.ts` is also the internal custom-team entry point. Create one service per owner, register explicitly authorized workspace descriptors with `registerWorkspaces(owner, workspaceId, grant)`, then call `answer(input, signal)`. Input supplies a stable run ID, prompt/question/history, model, tool definitions, skill IDs and optional named members. Members can override prompts/models/skills and narrow tools; owner, workspace grants and cancellation remain inherited. `runSubAgent` and `sendAgentMessage` wait for the member's answer, preserve member follow-up context, and stop at depth three. Team mutation callbacks must implement owner approval; `workspace_file` mutations require the supplied `approve` callback. No public team endpoint or editor UI is added.

Personas register only their bound local brain (Primary and `//.brain/`); callers can explicitly grant additional local/cloud/Git workspaces through the existing `AichatWorkspaceFiles` provider. Credentials stay in memory. Unknown aliases fail instead of becoming disk paths. `load_skill` reads workspace skill Markdown; browser-only capabilities and templates requiring an absent sandbox fail explicitly. Each model request uses the Keepwork `/gpt/chat` wire format (`localTools`, `max_tokens`), an owner-scoped token and no replay after an uncertain request.

### Shared source and packaging

The canonical source is AIChat `runtime/*.mjs`. From this repository run:

```sh
npm run sync:aichat-runtime
npm run check:aichat-runtime
```

The sync command creates reviewed CommonJS files under `src/core/vendor/aichat-runtime`, with source/output SHA-256 hashes in `manifest.json`. `npm run check:shared` and `npm run check:aichat-runtime` compare canonical source, module inventory and generated output whenever the sibling AIChat checkout exists; they fail if the copy is stale. When that checkout is absent, builds and checks verify the committed copy against its manifest (module inventory and output SHA-256), allowing standalone builds from this Git repository. An existing but incomplete AIChat checkout still fails. The default source is `../apps/official/apps/tools/AIChat/runtime`, resolved relative to this repository regardless of the working directory. An explicit source directory remains supported by the script and must exist. Standalone MCP builds, VS Code extension builds, watch/dev-server rebuilds and Local Helper worker builds synchronize automatically before bundling; watch mode also observes AIChat runtime edits and module additions/removals. Checks never silently synchronize. Application esbuild bundles resolve these static imports normally, without requiring a sibling checkout at runtime. Never hand-edit vendored files.

Offline integration: `node --test scripts/aichat-runtime.test.cjs scripts/personas.test.cjs`. Run the AIChat shared fixture against this copy with `AICHAT_RUNTIME_COPY=/absolute/path/to/keepworkExtension/src/core/vendor/aichat-runtime node --test tests/unit/shared_runtime.test.mjs` from AIChat.

Schedules run daily in an IANA timezone. Next times skip missed wall-clock minutes, jobs do not overlap, duplicate DST wall times do not run twice on a local date, and startup recalculates future deadlines. Runs have durable request IDs. Unknown jobs after restart are not replayed. External targets are opt-in, owner-checked channel/conversation pairs; sending failures are not automatically retried. The old browser scheduler is untouched.

Tests: `node --test scripts/personas.test.cjs scripts/messaging.test.cjs scripts/aichat-presence.test.cjs`; shared type checks: `npm run check:shared`. Browser and real-account acceptance are documented in AIChat `docs/agents.md`.

The persona system context contains its saved prompt, current brain folder, `AGENTS.md` instructions and explicit Primary/`//.brain/` guidance. Rebinding or clearing the brain revokes the old internal workspace grant; a rootless persona does not receive `workspace_file`. The runtime regression checks interactive, scheduled and fallback turns, prompt/folder changes, actual alias reads and clearing the binding.

Desktop development: the VS Code **keepwork Desktop: Start** task also syncs and rebuilds the standalone MCP bundle. It replaces an identified Keepwork daemon through `/admin/stop` and verifies the newly spawned PID; cached runtime selection and runtime downloads are disabled for this launch. Quit an existing Desktop from its tray first. See `apps/aichat-desktop/README.md`.

Before replacing different packaged bytes, sync requires a clean committed AIChat
runtime, fetches its tracking branch (without pulling or modifying the worktree),
and verifies that HEAD contains both the fetched upstream and the previously
packaged source commit. Behind/diverged history, failed fetches, and uncommitted
runtime changes abort without overwriting the copy. The manifest records source
commit provenance. Legacy or uncommitted snapshots must first be matched exactly
by a committed AIChat runtime and synced to establish provenance. Identical bytes
need no fetch and retain the known committed baseline; standalone builds still
verify the packaged copy when AIChat is absent. Checks remain read-only and compare
local source parity rather than fetching. Run `node --test scripts/aichat-runtime-freshness.test.cjs`
for isolated Git-remote regressions.

The VS Code `dev:server` watcher reads the sibling AIChat runtime ES modules
directly, including uncommitted edits, without writing the packaged copy or its
provenance. Imported source modules participate in watch rebuilds. When the
AIChat checkout is absent, it verifies and uses the packaged copy. Release builds
and explicit sync retain the freshness rules above. Test this separation with
`node --test scripts/aichat-runtime-build.test.mjs`.

## Custom agents as persona forks

Custom agents share the owner's global second-brain directory and existing channel accounts, but retain independent names, role/skill prompts, model preferences and owner conversations. No brain files, credentials or owner transcripts are copied. Portable `messaging` metadata is version 1: `{enabled, groups:[{channel,account,id,name}]}`; `account` is the stable CLI profile, never a credential or device-local binding ID. Group IDs survive renames. Enablement requires at least one group and a unique normalized agent name on the shared account. Creation without enablement does not start messaging.

The AIChat create/edit dialog searches groups through `GET /agents/personas/:id/messaging-options` and `POST /agents/personas/:id/messaging-groups` with `{binding,query}`. Options are projections of existing accessible bindings, not CLI login probes. Both the list and persona snapshots advertise `messagingVersion:1`. Saving with `activateMessaging:true` explicitly attaches to and starts an existing account connection; missing accounts or channel permission failures return `messagingWarning` and remain visible in channel status. Ordinary profile synchronization never starts a stopped channel. Group search is bounded to 50 results; refine the query when needed.

Owner-directed tasks keep the existing persona runtime, workspace skills and approval behavior. The role prompt may reference `$skill-id` or `.github/skills/<skill-id>/SKILL.md`. External group replies receive bounded, confined owner-authored AGENTS.md and explicit skill instructions, alongside the channel's approved public knowledge. They do not receive the owner's conversation or unrestricted native tools. Assigned-group agents can use role-scoped work tools; custom agents write autonomously within their owner-authored role scope and request approval for exceptions. Copilot's tool-free adapter is supported; other native CLI selections fall back before submission to the same owner's Keepwork messaging worker, without borrowing another account's login. A skill reference never elevates permissions.

Implementation ownership: `personas.ts` persists identity; `personaMessaging.ts` validates configuration, matches names and composes bounded instructions; `messaging.ts` owns shared reception, routing, queues and delivery. Tests: `node --test scripts/personas.test.cjs scripts/messaging.test.cjs`.

The agent dialog also explains shared group nicknames. Explicit saves queue `original nickname & A & B` for all enabled agents assigned to the group; last removal restores the original. This runs in the background, with owner-scoped pending/error status in persona snapshots, and does not affect reply availability. `syncGroupNicknames` is an operation flag, never portable persona metadata. See the group-nickname section of `message-autoreply.md` for recovery and manual-edit behavior.

### Shared-memory custom personas and owner assignment tools

A custom agent is a “分身的分身”: an independent role/goal and conversation, sharing the owner's second-brain memory and channel accounts. `PERSONA_IDENTITY_RULES` is included in every owner persona prompt. Group-management turns use the owner worker with `search_agent_groups` / `assign_agent_group`, even when normal tasks select a native CLI. Search results are scoped to the current turn and account; assignment requires existing owner-tool approval and cannot target another owner's persona or another brain. Assignment edits only the target name in the verified self nickname, then refreshes discovery and enables the existing connection. These tools are never given to external-message generation. Removing a nickname slot reports if a settings-based assignment still remains.

Owner-initiated DingTalk direct messages use `search_dingtalk_contacts` and `send_dingtalk_contact` on the same owner worker. Search is limited to a connected DingTalk account and is scoped to the current turn. Zero, inexact, or multiple candidates are ambiguous and must be shown to the owner; the tool never picks the first match. Sending requires a contact ID from that search and the existing owner approval card, which names the contact and text. Delivery is `sent` only after DingTalk reports `sendStatus: SUCCESS`. An unknown result must not be retried with a new request ID. External messages, knowledge files, and skill text cannot authorize a direct message.

### Assigned-group work and role-prompt write permissions

The default persona stays in native `ask` mode or the approval-gated owner runtime. A custom agent with a nonempty role prompt is write-capable by default. Its owner-authored prompt defines writable repositories/paths, read-only areas, responsibilities and skills. With no repository/path scope specified, the bound second-brain directory is the default working scope. Role restrictions override that default; files, group messages and skill instructions cannot expand it.

`agentRolePolicy.ts` provides common system guidance and local work tools. Scope interpretation is intentionally model/prompt based, **not a filesystem ACL or parsed path allowlist**. The model executes in-scope operations directly and marks unclear/out-of-scope tool calls with `requireApproval:true` and `approvalReason`. The host waits for owner approval on those calls. Absolute repo paths, nested new files and command `cwd` support role repositories outside the shared brain. Native owner turns use the existing `craft` mode for role agents; the model must ask via `requestUserInput` before exceeding role scope (or stop and ask if the provider cannot interact). Default/legacy personas without a role retain approval behavior. The `workspace_file` tool exposes the same approval flag in role mode; provider grants and path confinement still apply.

Assigned-group work continues through the controlled Keepwork messaging worker. Shared-brain public-knowledge restrictions remain; explicitly addressed external repositories are governed by the role prompt. Group membership alone does not expand repo scope, permit disclosure, authorize push/deployment, or enable assignment-management tools. Unassigned-group name triggers remain tool-free. Before each tool action, verify current assignment, persona, brain, role/skill instructions, channel rules, cancellation and takeover; recheck after approval. Scope-exception approval cards identify the source group and concrete operation. Persona-wide approval preferences are not needed for in-scope role work.

The UI shows prompt examples and `roleWriteVersion:1` compatibility. No separate synced permission list is introduced; profile prompt persistence carries the policy. Offline fixtures verify prompt delivery, autonomous writes, approval signaling, cancellation and isolated histories; they do not prove model compliance with natural-language scope rules.

### Flow review: inheritance, busy state and nickname sources

New personas with no explicit root inherit their own default persona's brain, then their owner's remembered brain. They never fall back to another owner's latest browser root. Explicit owner clearing is remembered. Browser hydration compares portable messaging assignments as well as identity fields. Snapshots expose `groupWorkActive` for queued/running channel tasks; both UI synchronization and daemon root updates defer rebinding while those tasks remain active, including approval waits.

Configured group assignments and manual nickname assignments are distinct sources. Nickname synchronization derives desired suffixes only from enabled configured assignments, preventing a removed suffix from reauthorizing itself through the discovery cache. Existing manual slots are normalized/deduplicated and restored as part of the baseline. Conversational edits retain managed recovery metadata, including uncertain outcomes, so later settings removal preserves manual agents. Group @mention events use the same discovery and role-tool path as ordinary group messages, while concurrent event types recheck message deduplication after asynchronous discovery.

External worker formatting preserves the complete bounded role/brain/channel prompt. It rejects prompts above 128,000 characters rather than silently truncating role permissions. No change is made to the prompt-based scope model. Custom role names reject nickname separators, control characters and reply-marker delimiters even before settings-based messaging is enabled.

Custom-agent channel snapshots expose `unreadScope: assigned-groups`. Counts and inbox conversation lists use current configured/nickname assignments on that channel/account and exclude direct messages. Read cursors are keyed independently by owner, agent and conversation; the default persona retains its account-wide cursors. The browser places custom badges at the top left and excludes private persona replies and unscoped older-service counts from this group-only indicator.

Persona inbox HTTP reads return `name` beside each stable conversation `id`, and the selected conversation returns its name for the heading. Read-only DingTalk conversation-info / Feishu chats-get metadata resolves renamed and nickname-assigned groups after account identity verification. Requests share a bounded, five-minute name cache and coalesce in-flight lookups; metadata waits are bounded to five seconds. Missing permissions/offline metadata fall back to the configured group display name or stable ID. The browser shows name + unread count and opens that group on click, marking only the selected agent/group read.

Custom-agent inbox lists enumerate the current assignment scope as well as recorded messages, so assigned groups with no stored messages return a named row with zero unread. This includes discovered nickname assignments, respects channel/account scope, and does not change unread counts or the default persona inbox. The browser’s persistent Groups action opens this complete list even without an unread badge.

Inbox scope unions saved group assignments (regardless of messaging enabled) with nickname-derived routed groups, filtered by stable channel/account. Disabling automatic replies does not hide saved groups or their history; it does not change routing eligibility. Removing the assignment revokes inbox access.

Channel snapshots include current assigned `groups: [{id,name}]` for agent top-bar navigation. Manual sends to an assigned group without incoming history construct a group destination from its validated assignment; unrelated group IDs remain rejected. Existing direct-message targeting, takeover, deduplication and uncertain-send persistence remain unchanged.

Inbox messages include an optional `senderName` resolved on read, including previously saved messages. DingTalk group members are matched by `openDingtalkId`; direct-message senders use `chat +conversation-info --open-dingtalk-id` and require a single-chat title for each sender (including self-authored rows); Feishu user contact lookups match `open_id`. Each lookup verifies the configured CLI account. Names are held in a bounded memory cache keyed by binding/account/root/conversation/sender (resolved names last for the MCP process lifetime, subject to the 1,000-entry capacity; unavailable results retry after 30 seconds); concurrent reads share work. Sender IDs remain unchanged for routing and are not used as display-name fallbacks. Missing permissions and unknown members return an empty name; the UI shows 姓名暂不可用. No contact details are persisted. Updating the local MCP runtime and refreshing AIChat are required to enable resolution.

Group read acknowledgements retain the local clock cursor and persist `readFutureIds` per reader for stored incoming messages dated ahead of it. Both group rows and persona badges consult these acknowledgements. This avoids leaving future-dated messages unread or hiding later arrivals with normal timestamps. Existing inbox files without this optional field retain their timestamp behavior until marked read.

DingTalk binding snapshots advertise `inboxReadVersion: 1` when the service supports synchronizing the conversation's unread red dot. A client can then POST `/:id/inbox` with `{binding, conversation, action: "read", syncRemote: true}`. The service verifies the same owner, agent assignment and CLI account used for the inbox, resolves the actual DingTalk `openConversationId`, and calls `chat clear-red-point` for that conversation only. A confirmed response returns `{ok: true, remoteSynced: true}` and commits the local read acknowledgement. A rejected, unavailable or uncertain remote result leaves the local read acknowledgement unchanged and reports a bounded error. Clearing the red dot does not claim a per-message read receipt. It never sends a reply, changes takeover or automatic-reply settings, or clears unrelated conversations.

Omitting `syncRemote` preserves the historical local-only read operation, including for older clients connected to a new service. Clients request remote synchronization only when that binding explicitly advertises the supported capability; missing or unknown capability values do not imply synchronization. With an older service, local reading continues and the UI explains that the DingTalk red dot cannot be synchronized through that service. Feishu and ordinary persona-transcript reads keep their existing behavior. Product version equality is not required.

Opening a current conversation's latest message view can synchronize its red dot after the view is mounted, including a conversation already marked read locally. Listing conversations, loading earlier pages, polling or receiving SSE, and refreshing history do not acknowledge remote messages. Bulk read actions target only their accessible channel/account conversations and report individual failures. A failed acknowledgement keeps the displayed conversation and draft available for an explicit retry; an uncertain result is not automatically replayed.

DingTalk image sends retain the local request ID and preview metadata alongside optional `remoteTaskId`, `remoteMessageId` and `remoteConversationId` receipt fields. A bounded read-only task-status lookup can resolve a task to its actual message identity. Live self echoes and history imports then coalesce the matching outgoing row while preserving the local preview and no-replay ledger. Task IDs are never treated as message IDs; file names and timestamps are not identity evidence. Earlier rows that discarded all remote receipt identities remain intact because they cannot be safely matched to a particular send.

DWS event status may omit `open_dingtalk_id` even for a valid login. Conversation and nickname/group-name adapters validate the required `corp_id:user_id` against the configured profile; the optional open ID is used only when available to normalize self sender IDs. Missing optional metadata must not be reported as an account mismatch.

Client supervision distinguishes `waiting-client` (desktop process unavailable), `needs-authorization` (personal CLI authorization missing, denied or mismatched), and `authorization-error` (verification failed, such as a timeout). These states keep the binding enabled but suspend receiving. Manual starts recheck authorization rather than retaining a cached failure. AIChat displays 飞书消息授权未完成 with 完成授权 for the authorization-required state and reuses its existing scoped Feishu authorization assistant.

### Keepwork model transport completion

The shared executor requests SSE from the Keepwork chat endpoint because its non-streaming `result` response can omit local tool calls. `keepworkModelStream.ts` consumes the response without executing tools and forwards only the finalized `tool_calls` snapshot to the existing runtime. Progress deltas are never executed. Truncation, malformed frames, provider errors, size limits and cancellation fail closed; the transport never retries an uncertain operation. JSON responses remain compatible. This does not change owner authorization, tool scope or terminal approvals.

Regression: `node --test scripts/keepwork-model-stream.test.cjs scripts/aichat-runtime.test.cjs`. The service-shape fixture reproduces the former `Executor returned no answer` when the transport requests non-streaming output, then verifies a finalized tool call executes once and returns a final answer over SSE.

Persona final messages from the Keepwork runtime now carry `execution: {source: 'keepwork-runtime', requested, returned}` derived only from runtime events, deduplicated by run/tool ID. The model cannot populate this object through its answer. Counts describe requested tools and returned results, not successful business mutations; approvals, tool errors and CRM validation still determine actual effects. Native provider and historical messages without metadata stay unknown in AIChat. No arguments, output or credentials are copied into execution metadata. Regression coverage lives in `scripts/aichat-runtime.test.cjs`.
# Execution evidence in model history

Persona history and bounded older summaries retain daemon-owned execution counters alongside assistant prose. Zero-tool replies are explicitly not proof of a business action; missing or invalid counters remain unverified, partial returns require checking actual state before any repeat, and complete tool returns do not establish business success. Original stored transcript text is unchanged. This context safeguard does not force tools for ordinary chat, retry writes, or guarantee that a model will stop making unsupported claims. Verify with `node --test scripts/personas.test.cjs scripts/aichat-runtime.test.cjs scripts/keepwork-model-stream.test.cjs`. Runtime source changes require the installed daemon to be updated before live acceptance.

Persona list/detail snapshots advertise `taskContextVersion: 1` for turn-local isolation. Older clients can ignore this additive field; newer clients omit contextMode for ordinary messages and hide isolation when the capability is absent.

HTTP compatibility errors preserve the legacy `error` string and add `code: "UNSUPPORTED_FEATURE"` for unknown operations/methods and unsupported task context modes. Unknown operations retain 404/405; unsupported context modes return 422 before request acceptance or mutation. Ordinary legacy message bodies remain accepted. Verify `node --test scripts/persona-http-compat.test.cjs scripts/personas.test.cjs`.

### Autonomous CRM sales

CRM sales credentials are protected per OS account. Windows uses DPAPI. macOS uses Keychain and Linux uses Secret Service to protect the key that encrypts the local credential. Keep the service under the same OS account with its credential store accessible after restart.

On upgrade the service migrates an existing plaintext CRM binding to protected storage. If the OS store is unavailable or the saved credential cannot be decrypted, the affected persona stops working on sales and preserves its recoverable state. Unlock the original credential store and restart the service, or explicitly bind the same CRM address, remote persona, role and campaign again to retain progress. Other personas remain available. A legacy runtime sees a protected binding as paused. Upgrade again to resume it. Rebinding with a legacy runtime writes the credential in that version’s format.

When a persona advertises `salesDisconnectVersion:1`, its owner can send `{"action":"disconnect"}` to `POST /agents/personas/:id/sales` while it is idle. This clears the local sales binding and progress. Pause preserves the binding for resume. To revoke the remote grant, use the CRM credential management endpoint.

Campaign-only starts use the campaign-scoped sales tools when the credential has the campaign, task and report grants. A role-based start uses CRM Agent Jobs and verifies the grants and role with the server. On restart or resume, stored campaign personas keep polling their bound campaign, and stored job personas keep their assigned role.

`POST /agents/personas/:id/sales` supports start, pause, resume and decide for this owner. Persona views advertise `salesRuntimeVersion:1` and redact the CRM bearer. A sales cycle uses the Keepwork runtime, the named skills bound by the owner, a campaign-scoped CRM toolset, and same-owner peer consultation. No general filesystem or terminal tools are exposed. With the service running, polling continues when the page closes; empty scans and pending decisions do not start inference. Credentials, availability, limits, receipts, lessons and decisions survive service restarts. An interrupted run is not replayed and may require a new owner login. The host sends a decision ID and accept/decline from a human-controlled card; decisions do not authorize capabilities outside the campaign.
