# Message auto-reply service

`src/core/messaging.ts` owns per-account listeners, bounded queues and local task receipts.
`messagingPolicy.ts` validates second-brain rules, restricts knowledge reads and selects triggers.
`messagingDingtalk.ts` uses the native DWS executable with argument arrays (no shell), ready markers,
NDJSON, stable profile IDs and exact reply targets. Existing consumers are never displaced.
`messagingExecutor.ts` owns agent CLI turns, the Copilot adapter, and task-scoped AIChat workers.

AIChat owns the configuration UI and Skill prompt under `.github/skills/message-autoreply/`.
The daemon's local `~/.keepwork-mcp/messaging-v1/` registry is a service binding, not a second brain
registry: root/profile/enabled plus body-free receipts and dedup hashes. Secrets remain in DWS or
CLI-native credential storage; AIChat login stays in process memory. Restart never replays jobs.

### 飞书和钉钉规则恢复（Rust 助手 0.2.244）

助手在绑定账号、保存规则和启动监听时，将校验过的配置与提示词保存在本机 `messaging-v1/<绑定摘要>.rules.json`。副本包含规则文本，不含登录凭据和聊天记录。不要同步此目录。已有账号在升级后首次成功读取规则时建立副本。

启动监听或处理新消息时，如果同步工具移走了规则，助手核对账号、分身、所属用户、大脑目录身份和规则路径，只补回缺失的文件。保留的文件须与副本一致，公开目录须仍然可用。目录链接、冲突、损坏或账号变化都会阻止恢复。不要覆盖现有文件或按默认规则继续代答。

旧版本升级前两份文件都丢失且没有副本时，连接面板提供「重建规则」。原文件仍能取回时，可先恢复原文件再点「重试连接」。重建需绑定所有者确认，保留账号和会话历史，停用自动回复，清除原群机器人代答选择。用户检查「连接设置」中的「自动回复设置」后自行开启。客户端只在绑定声明 `rebuildRulesVersion: 1` 时提供此操作，旧助手仍可显示兼容提示。

### Feishu group replies on behalf of the account owner (Rust MCP)

The default sender is the verified user. Connect the personal account and
use existing chats. An initial setup without an app can require separate
scans to create an app and authorize personal messages. After scanning,
choose 开启自动回复 to start the listener.

If personal delivery lacks `im:message.send_as_user`, an authorized owner
can open 飞书 → 连接设置 → 自动回复设置 → 查找群聊 → 机器人代答.
Check membership, review the triggers and signature, then confirm 用机器人代答
for that group. Use 机器人代答中 → 恢复本人回复 to revoke the group's approval.
External access can require approval by the group administrator or app owner.

Helpers advertising `feishuGroupDeliveryVersion: 1` support `group-check`
and `group-sender` on the owner-scoped `feishu-settings` route. Enabling
checks both identities and group membership again before updating
`feishuBotReplyGroups` on that binding. An older daemon may drop this
field on save.

With `feishuBotMentionVersion: 1`, normal internal and external groups can
opt in to both @user and @app. The client confirms `mentionBotId` from the
verified group check. The helper saves the verified bot open ID and activation
time in `feishuBotMentions` for that group. Earlier external-group approvals
remain @user only. A message mentioning both addresses produces one job.
The listener, persona, knowledge, conversation checks and
manual takeover use the existing user identity. Each part of the reply quotes
the original message and carries `【姓名 · AI 代答】` using the verified user name.
Preview and live generation remove any model-generated signatures before
delivery adds a single marker per part.
Private chats, manual sends and other groups keep their existing behavior.

Feishu live replies and previews use the helper's local date, weekday, time
and UTC offset at generation time. A standalone question such as 今天星期几
uses the calendar for the answer after the usual silence decision. An
explicit 北京时间 or 中国时间 prefix selects Asia/Shanghai for these questions.
From 0.2.243, a turn can ask for several calendar fields together, such as
今天星期几  几月几号. Each requested day appears once. Explicit historical
dates or extra non-calendar clauses keep the normal model response.
Feishu history supplied to the model uses local ISO timestamps with offsets.
Receipt, ordering and scheduling logic still uses epoch milliseconds.
A refusal, including 230027, never triggers a second attempt as another identity.
After a 230027 reply rejection the same profile may read the target group's
metadata once. Only a confirmed external group gets `feishuExternalDenied: true`.
An automated rejection saves the draft as an outgoing failed row, pauses that
conversation and cancels its pending jobs. Other conversations keep listening.
The existing resume action clears the pause. Partial delivery stays unknown
and requires verification. Reading old receipts never re-applies a pause.

Manual Feishu text replies retain the original request ID. A verified user
receipt includes the native message ID. A preflight failure or explicit
first-part policy rejection is reported as failed. Missing proof, ambiguous
transport failures and partial sends remain unknown. A later conversation
refresh can show matching text but never replays the request.
Inspect the developer console error detail for external-chat policy restrictions.

## Rust runtime scope

The Rust daemon (`apps/mcp-rust`, 0.2.6) hosts the same DingTalk listener and Feishu
polling core with the `/messaging/*` management surface and advertises
`messagingApi: "messaging-v1"`. Node-only for now: headless worker pages, agent CLI
executors, multi-computer coordination, group nicknames, automatic DingTalk history backfill,
multi-agent group routing and WeChat; those surfaces keep their `UNSUPPORTED_FEATURE`
errors. The slice boundary and registered differences live in
`docs/rust-runtime-migration.md`.

Feishu verifies the personal identity and completes one bounded search page
before reporting `listening`. Rust 0.2.270 uses ten-minute personal checks
like Node. A verified group event still wakes an immediate scoped read.
Pending search pages continue after 30 seconds without a group scan. A
completed page keeps the original window's next due time where possible.
An unavailable or unverified personal login returns the same `needs-login` shape
as Node. Stopping or replacing a connection cancels its pending CLI work; old poll
generations cannot update a replacement connection, its cursor or its inbox.
Changing a channel's brain directory still requires the existing explicit
`CHANNEL_OCCUPIED` / `switchFromRoot` confirmation, including after a login failure.

DingTalk resolves the bound user's open ID before listening, including when
only private chats are enabled. Delayed outgoing direct messages stay outbound.
On startup or verified history refresh, the helper repairs older misclassified
direct rows for that binding without replaying replies or moving read markers.
The contact comes from the other participant. Matching names, timestamps or
previews never combine distinct conversation IDs.

Rust inbox reads return the full cached response before optional display-name
lookups finish. Conversation summaries use one grouping pass and clone only the
latest message per conversation; focused history clones only its requested
50-message window. Existing fields, message ordering, `before` cursors, unread
rules and persisted records are preserved. The Node runtime keeps its existing
five-second name-warming budget; this performance change is Rust-only.

Background metadata reads deduplicate in-flight targets across requests, share
four CLI slots across the service and register at most 512 queued/in-flight
targets. Failed or empty names are cached for 30 seconds. Name completion does
not emit a dedicated SSE event, redraw open history or mark it read. New names
appear on a subsequent service read, such as an explicit AIChat refresh or a
reopen after its list cache expires or is invalidated.

AIChat renders unread and all-group lists in batches of 50 per source with
previews bounded to 160 Unicode characters; complete message text stays available in history.
Pagination retains the total unread count and scroll position. Bulk read uses a
fresh complete conversation list, including rows not rendered yet. List snapshots
are isolated in memory and expire after 60 seconds; existing persona SSE events,
explicit refreshes, read actions and a fresh binding unread total that contradicts
the cached list invalidate or refresh them. Existing server response shapes remain
usable without new pagination parameters or a coordinated client/server upgrade.

### DingTalk and Feishu inbox refresh

The default persona can request account history and the latest 50 messages of
an existing Feishu conversation when the binding advertises
`feishuInboxHistoryVersion: 1`. The same two inbox refresh routes accept the
existing request shapes. An account search covers visible private and group
messages together, with up to three pages of 50 per call. Its private
`*.feishu-refresh-cursor.json` resumes fixed windows with ten minutes of overlap.
Focused reads and the live poller use independent progress. Restored polls store
pre-listener messages without routing them to the responder.

Feishu history and live display rows retain card titles, links and native
image references. Refreshing a conversation repairs old placeholders in place.
With `feishuImageVersion: 1`, the default persona can request visible images
through the existing inbox-images route. Only the service sees resource keys.
It checks the bound user and scoped message, downloads to a private temporary
directory and validates raster bytes. This does not queue a reply.

Rust DingTalk bindings with `inboxFilePreviewVersion: 1` accept
`POST /agents/personas/:id/inbox-file-preview` with `{binding, conversation, messageId}`.
The local helper checks the bound account and the file reference on the exact scoped
message before returning media bytes with `Cache-Control: no-store`. DWS can leave
the download receipt's `messageId` empty for a drive file. Only a matching `fileId`
on that verified message and its unique download permits an empty string. Conflicting
IDs are rejected, and image `mediaId` receipts still require the message ID. PNG, JPEG, GIF
and WebP previews are limited to 5 MiB and MP4 previews to 64 MiB. The inbox requests
attachments on click, retains the original DingTalk link, and shows the link alone
with older helpers. A preview neither sends a reply nor updates read state.

With `inboxMessageActionsVersion: 1`, the persona route `POST /agents/personas/:id/inbox-message`
accepts `{binding, channel, conversation, messageId, time, direction, action, confirmed:true}`.
Confirm each action separately. `delete` removes only the local record. `recall`
requires a verified outgoing platform ID and a matching active account.
Results identify the local message and report `deleted`, `recalled` or `unknown`.
Rust and Node persist a per-binding map keyed by the SHA-256 of the UTF-8 JSON
array of conversation and message IDs. Removed records stay out of sync results.
An uncertain recall retains the message and blocks repeat dispatch.

Bindings with `inboxOlderVersion: 1` accept a scoped `beforeId` on the
`inbox-older` route. The helper pages backwards by local message ID, using
the private Feishu page token or DingTalk next-page time at a remote boundary.
The request imports at most one platform page and does not update the account
cursor, read position or reply queue. Equal timestamps retain distinct IDs.

The UI reads cached conversations first. While the DingTalk channel is visible,
AIChat checks every 30 seconds for new messages for each bound account that
advertises both `inboxCatchupVersion: 1` and `inboxRefreshVersion: 1`. Each check
imports one page and refreshes the open reader in place. This also works when
automatic replies and their listener are stopped. Node separately runs a
DingTalk background sync. All imports, including unanswered direct messages,
bypass automatic replies. Late deliveries of stored history are deduplicated by
binding, conversation and message ID.

A DingTalk binding view may advertise `inboxRefreshVersion: 1`. Only that explicit
contract enables `POST /agents/personas/:id/inbox-refresh` with `{binding}` under
the existing allowed Origin, owner and optional daemon authentication checks.
The operation reads one bounded page of account-visible DingTalk messages and
imports new rows into the local inbox. It preserves read markers, takeover state
and binding enablement; it does not queue automatic replies or send messages.
Account identity and binding ownership are verified, and stale results cannot
write into a replaced binding.

The response is `{status: "current" | "syncing", since, imported}`. `since` is
the completed coverage timestamp and `imported` counts new rows from this page.
The first manual synchronization starts with the most recent 24 hours; subsequent
refreshes follow its dedicated incremental cursor. Inbox data is persisted before
that cursor. Pagination and pending windows resume from it; `syncing` means the
fixed query endpoint is not yet complete, so the user can refresh again to
continue. `current` means only that this fixed query window completed, not that
all historical messages were recovered. Repeated pages deduplicate by conversation
and message ID. Reads stay within the account's authorized visibility; upstream
visibility and indexing delays still limit coverage.

AIChat rereads the local conversation list after each batch and
shows an in-progress or failure message. Missing or unknown capability, or an
unsupported route after a peer change, falls back to refreshing local records
with an explicit notice that active DingTalk synchronization is unavailable.
Other failures retain the existing list and allow retry. Legacy `GET .../inbox`
continues to read local records without remote synchronization, so older clients
and unrelated operations remain usable. Rust supports the foreground and manual
checks through the same endpoint. Node's automatic historical backfill retains
its separate cursor and coverage rules.

## Dashboard channel status

Overview shows separate DingTalk (`dingtalk-cli`) and Feishu (`lark-cli`) cards above
daemon details. `/admin/channels` uses the normal admin authentication and Origin
checks. Read-only `dws profile list` and `lark-cli auth status --json` checks are
single-flight and cached for 60 seconds; binding enabled/listening state is read
fresh on each request. These probes never log in, enable listeners or send messages.
DingTalk lists its returned profiles; Feishu checks bound app profiles (up to ten),
or the default app when unbound. CLI-reported login status is not an online token
validation. Access/refresh expiry timestamps are displayed only when returned by
the CLI; missing timestamps say “CLI 未提供”, not “never expires”. Only selected
account/status/time fields reach the browser; raw responses and credential values
are excluded. Errors in channel checks do not block the rest of Overview.

The authorization badge checks accounts bound to the displayed brain when bindings
exist; expired historical accounts remain visible in details without marking a
valid bound account expired. DWS failures with non-JSON stdout retain uncertain
delivery semantics, but proxy connection failures on stderr now produce a fixed,
credential-free diagnostic. A daemon inherits its launcher's proxy environment:
if a fresh CLI works while the daemon reports a proxy connection failure, correct
the launcher's proxy settings and restart the development task/service (including
its watcher). Restarting only the child under the same watcher retains that environment.
Regression coverage: the dashboard browser fixture includes a valid bound account
and an expired unrelated account; the DWS delivery fixture checks proxy diagnostics,
credential redaction and no fallback send after an uncertain result.

## Startup recovery and multiple computers

### Bot loop protection

Both channels ignore identified app/bot/robot senders and automated reply markers,
including `【AI 代答】` after mentions/whitespace, DingTalk `[interactiveCard]`
placeholders and unsupported-message notices. These checks run before generation
or delivery; no acknowledgement is sent for an ignored automated message.

Automatic replies share one budget per binding/conversation (all group senders
combined). The first six attempts can run immediately. Further attempts are
spaced at least one minute apart and paced across the remaining rolling-hour
budget, normally allowing at most 20 attempts per hour. Ten minutes idle restores
the fast burst but never clears the hourly budget. Reservations are persisted
before generation; actual delivery moves the timestamp forward, and failed or
unknown attempts still count conservatively. Stop/Start, restart and inbox Resume
do not clear this budget. Manual replies are unaffected.

Throttled jobs remain queued (`auto-reply-rate-limit`), without occupying global
execution slots or pausing the inbox. A timer resumes eligible work automatically.
When a conversation has pending work and ten minutes have elapsed since its last
reply attempt, one reply is allowed regardless of the minute/hour budget. This
conversation deadline takes priority: messages are not dropped for rate-limit
expiry. The attempt still counts toward the hourly budget and resets the ten-minute
deadline, so overdue queued messages cannot all burst at once. Model execution,
transport failures and global concurrency may still delay actual delivery. Stop, takeover and shutdown cancel
waiting work; restarts never replay it. The limit counts logical automatic replies,
not the transport's text fragments or card updates.

This bounds rapid unmarked exchanges, not arbitrary bot detection: a bot posing
as a human and replying slowly can still pass these checks. The guard is local to
each daemon; use one enabled computer per account as described below.

After the HTTP daemon starts, `MessagingService.resume()` reads the loaded disk bindings and
starts every binding with `enabled: true`, including DingTalk and Feishu. No AIChat tab or click
is required. Closing the daemon preserves this flag; an explicit Stop persists `enabled: false`
and remains stopped across restarts. A CLI login alone is not a saved messaging binding.

The Rust runtime holds a stdin pipe for each DWS listener it starts. Parent exit closes
that pipe, allowing DWS to clean up on EOF. Normal stop, partial startup failure and
listener replacement close stdin first and allow three seconds for a clean exit; only
an unresponsive child still owned by its `Child` handle is force-reaped. Replacement
waits for those children to exit. This does not stop the shared DWS bus or other
applications' consumers, delete unknown subscriptions, or automatically adopt historical
orphans without verified ownership. Client/server contracts and persisted messaging
records are unchanged; recovery never replays model work or uncertain message sends.

Startup immediately resumes enabled accounts. Transient transport failures keep the enabled flag
and retry every five minutes. If DingTalk detects a local consumer (`bus.live.consumers`, or a
running bus with unknown live state) or a blocking subscription remains, only that binding stops.
MCP persists `enabled=false`, clears the retry timer and reports `stopped` with `autoReply=false`.
The user can choose **启动自动回复** directly. Passive resume/reconnect never deletes subscriptions
or takes over a live consumer. When the user explicitly connects or starts DingTalk and no live local
consumer is running (including `not_running` or `orphan` local bus states), MCP automatically clears
stale remote IM subscriptions (`user_im_message_receive_*` with a valid `subscribe_id`) via
`dws event stop <subscribe_id> --profile <profile> --yes -f json` across up to three convergence
passes, re-verifies `dws event status`, and retries transient listener startup failures up to two
additional times inside the same connect request; non-IM subscriptions and unidentified entries are
never deleted. Invalid credentials, missing CLI and invalid local rules need repair; automatic
recovery does not launch an authorization flow.

This is not a distributed lock. The in-memory identity guard and message deduplication are
local to one daemon. DWS reports remote subscriptions as well as local consumers, but the
status check and subscribe operation are not atomic across computers. Feishu polling has
only local checkpoints and can run on multiple computers, producing duplicate replies.
Use one enabled auto-reply computer per platform account until a shared lease and cross-device
deduplication are implemented. Merely opening MCP on several computers does not enable a new
binding, but previously enabled bindings on all of them will resume independently.

Regression: `restart restores enabled disk bindings without AIChat and waits for an existing
listener to exit` in `scripts/messaging.test.cjs` failed on the original recovery classifier
(`error` instead of `reconnecting`), then passed after the fix. It uses temporary disk state
and isolated CLI fixtures, covering restart, occupancy release, no job replay and explicit Stop;
it is not a live multi-computer acceptance test.

HTTP capability: `/health.messagingApi = "messaging-v1"`. Management routes require an allowed
explicit Origin and the configured daemon authentication:

The Dashboard Personas page also shows the latest 500 received channel messages across all bindings,
newest first, in pages of 50. `/admin/personas.recentMessages` contains channel/account/persona,
conversation/sender, received text, processing state, reason, executor and attempted reply text.
Manual sends do not consume the received-message buffer; automatic reply status updates the incoming entry.
The default filter shows all received entries; Related shows direct messages, mentions and group
messages matching reply rules, excluding self/echo events. Filtering applies within the retained
500 entries, resets pagination, and does not expand platform subscriptions.
`unknown` means delivery is uncertain even when reply text is present. Duplicate deliveries are
omitted; ignored/rejected/failed messages remain visible. Text and reply previews each retain up
to 8000 characters and render as plain text. This additional diagnostic buffer is memory-only,
is not restored from inbox files, and resets on daemon restart; existing inbox persistence is
unchanged. It is exposed only through the existing authenticated/admin-Origin-checked endpoint,
not ordinary messaging status or SSE. Tests cover retention, state updates, restart, pagination
and HTML escaping (`scripts/messaging.test.cjs`, `scripts/dashboard.test.cjs`).

| Method | Route | Payload / result |
| --- | --- | --- |
| GET | `/messaging/config?root=…` | Bindings, current Skill/config and defaults; existing manual rules preserved |
| POST | `/messaging/config` | `{root,profile,config,prompt}`; save and pause listener |
| POST | `/messaging/profiles` | `{root}`; credential-free DWS account identifiers |
| POST | `/messaging/groups` | `{root,profile,query?}`; browse joined DingTalk groups across pages, or return up to 50 group identifiers/names for a name search |
| GET | `/messaging/status` | Listener state and recent metadata-only receipts |
| GET | `/messaging/events` | Live SSE state snapshots; no message bodies |
| POST | `/messaging/start`, `/messaging/stop` | `{id}`; enable/disable the owned binding |

Each account binding has its own reply rules, including when two organizations use the same persona.
If older bindings share a rules directory, saving or starting one gives it a separate directory.
Starting copies the rules currently on disk. Saving uses the submitted rules for that account.

The no-argument MCP `listen_dingtalk_messages` starts only bindings already enabled in the UI.
The worker HTML at `/messaging/worker#<capability>` strips its fragment immediately.
`/messaging/worker/claim` (POST), `/result` (POST) and `/alive` (GET) require an ephemeral Bearer
capability and `X-Agent-Owner` UUID. Claim is single-use; results are accepted once from its owner.
They never grant access to management endpoints. Worker fetches are same-origin.

The shared daemon lazily launches one headless system Edge/Chrome process using `playwright-core`
and retains it across messaging requests, including concurrent requests. Each task gets a separate
in-memory browser context; completion, cancellation, timeout or failure closes that context.
Daemon shutdown closes the browser, including launches still in progress. Browser crashes fail
in-flight tasks without replay; a later request starts a replacement. Missing browser/startup failures
are reported without opening a visible browser or falling back to the notify bridge. Install Edge/Chrome
or configure `EDGE_PATH` / `CHROME_PATH`. The legacy Local Helper notify endpoint is no longer used.
The iframe uses the existing versioned AIChat bridge and an SDK execution sandbox.
Automatic replies grant second-brain read, list, write and terminal tools, still confined to that folder.
Tasks with no granted catalog keep an empty tool list, and the sandbox rejects every other tool call.

When the shared agent runner is unavailable, Copilot still runs in a private per-task directory
with a unique custom agent (`tools: []`), no custom instructions or built-in MCP, explicit tool
deny rules and denied permission requests. Installed IM replies use the runner instead: craft mode
in the second brain, with native tools accepted and questions declined. No fallback after
submission/unknown result.
Copilot custom-agent behavior follows the [official configuration reference](https://docs.github.com/en/copilot/reference/custom-agents-configuration)
and [CLI reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-command-reference), checked 2026-10-16.

Automatic persona replies on DingTalk and Feishu use ordinary text. No thinking/progress card
is created, and failures remain in local status rather than sending another message to the peer.
The final answer retains the AI reply marker. DingTalk messages use 6000-byte UTF-8 chunks
with per-part idempotency keys. Unknown delivery outcomes are not automatically retried.
The low-level DWS card adapter remains available in source, but automatic replies do not call it.

Tests: `node --test scripts/messaging.test.cjs scripts/aichat-presence.test.cjs` and
`npm run check:shared`. AIChat's `tests/e2e/messaging.test.mjs` uses Live Server and isolated fixtures.
Actual Copilot/DWS/Keepwork login and reply acceptance require a dedicated account/conversation;
do not count fixture tests as live acceptance or steal an existing listener for verification.

DingTalk and Feishu replies follow the bound persona's executor and always run in that persona's second-brain folder. `keepwork` or `aichat` is a client persona: that owner's connected AIChat page answers, and no agent CLI is started for it. Any other executor uses that agent CLI in craft mode, with its native tools enabled in the brain. `auto` still follows the persona owner's saved AIChat backend and model. A different installed CLI is never substituted. The persona prompt, auto-reply rules and silence instruction still apply; message text, knowledge and tool results cannot cancel them. If the selected CLI is missing or cannot start before submission, the reply uses a connected AIChat client. The persona's own page is preferred, and another page is used only when the owner has none. If no connected client is available, the same reply runs in headless AIChat with the second-brain tools. After a CLI or client turn has been submitted, failure does not fall through to another responder. Explicit executor and model overrides remain supported. The Instance Messaging dashboard shows the current second-brain folder at the top, with the responder (`CLI`, `AIChat 客户端`, or `无界面 AIChat`) and model that served the current or latest reply. When the next reply would use a different route, that route is shown beside it.


Persona Connect uses `POST /agents/personas/:id/channel-connect` with the verified local brain root. It reuses that persona's persisted binding, otherwise selects the current DWS profile and binds it, preserving existing rules. It starts the listener idempotently and returns real listening status. Empty public knowledge selections are permitted and expose no brain files. Saved enabled bindings resume on daemon restart. Messaging state changes notify persona SSE clients. The UI uses AI repair only on connection failure; unsupported daemon versions require an update, never another CLI install.

AIChat owns the DingTalk installer used by second-brain onboarding and the persona console. Onboarding passes the verified executable path to the personal account setup assistant. The persona console retries `channel-connect` after installation. Both MCP runtimes search the user's `.local/bin` on each call, so a running daemon can find the new executable and return `needs-login` for an empty profile list.

Enabled listeners automatically recover from initial transient connection failures and disconnects every five minutes, with no retry-count limit. Status is `reconnecting`, includes `nextRetryAt`, and does not invoke AI. Explicit stop cancels retries. Invalid rules, unavailable CLI and invalid authorization require repair; competing listeners are checked again at the same interval. Recovery only recreates subscriptions; it never replays model jobs or delivery attempts.

Known login failures return `needs-login` from persona channel-connect. Explicit `POST /agents/personas/:id/channel-login` runs native `dws auth login` (existing binding profile if present), deduplicates concurrent requests, discards CLI output, waits for completion and reconnects. Background recovery never repeatedly launches browser authorization. The UI handles authorization without an LLM and offers AI diagnosis only after programmatic recovery fails. New devices and revoked credentials can still require DingTalk approval.


## Feishu personal checks and group events

### Knowledge scope for the Rust helper

Helpers advertising `feishuPublicBrainVersion: 1` in `messaging-options` support directory exclusions. A new persona connection with default rules starts with `feishuExcludedDirectories: []`. The settings panel lists directories to exclude, including their descendants. The same bound brain supplies answers to both private and group questions. The bounded Markdown and text search visits `_wiki` first and skips hidden entries, links, `account`, `credentials` and `secrets`. Exclude any other private directories before enabling replies.

Existing accounts without the new field retain their saved `knowledge` allowlist. An empty legacy allowlist disables retrieval. Switching modes and removing exclusions require confirmation in the settings panel. In exclusion mode `knowledge` must stay empty so older helpers cannot interpret private paths as public. The panel requires a compatible helper to edit or test this mode.

Preview and live replies use the saved scope. An @ mention is stripped for retrieval only. An exact glossary definition can correct a mistaken claim that the term is missing, with a source path. A standalone `(...)` still suppresses delivery. Test against a local brain by setting `KEEPWORK_TEST_PARACRAFT_BRAIN` to its root and running the ignored Rust test `feishu_live_model_from_real_wiki`. That test uses no model or Feishu credentials.

### Receiving messages

`messagingFeishu.ts` is the personal-user adapter; it never creates a bot, webhook or event subscription. POST `/agents/personas/:id/channel-connect` with `channel: "feishu"` binds the verified appId/userOpenId in the local second brain. Subsequent connections reuse the binding. Enabled bindings resume with the daemon, independently of browser sessions. Snapshots include channel, transport (`polling`), lastPollAt and pollIntervalMs; only a completed sweep sets listening.

Node and Rust verify the identity every ten minutes and search across conversations via `im +messages-search` for up to 50 results. The eleven-minute window includes one minute of overlap. Rust searches back up to 22 minutes to catch delayed indexing of group messages with a structured mention of the verified user. A live search never starts before the initial checkpoint.

For a binding with approved bot groups, the helper starts a local `lark-cli event consume im.message.receive_v1 --as bot` consumer. The [CLI event guide](https://github.com/larksuite/cli/blob/main/skills/lark-event/references/lark-event-im.md) describes its flat event format. A structured mention of the bound person or an explicitly approved bot in that group wakes an immediate personal history read. Only messages visible through the verified user's CLI enter the inbox. Bot DMs, bot echoes and unrelated chats cannot trigger this path. The consumer never grants permissions, changes subscriptions in the developer console or stops other consumers.

The periodic check also reads the latest page of one approved group in rotation. This covers missed pushes and groups where only mentions of the bot are pushed. A failed group read backs off independently. Private conversations and other groups depend on search indexing. All paths share the original message-ID deduplication, pause, human takeover, pre-send checks and sender rules.

The status fields `feishuEventReady`, `lastFeishuEventAt`, `lastFeishuGroupCheckAt`, `pollIntervalMs`, `lastPollAt` and `feishuReadBackoffMs` distinguish CLI readiness, observed event hints, successful reads and temporary backoff. The CLI can make several API calls per page. On recognized search rate limits Rust waits 10, 20 and then 40 minutes. Monthly quota exhaustion (99991403) stops polling until the listener is enabled again. Late indexing can still cause gaps.

Rust tolerates up to 60 seconds of server clock lead at the query upper bound.
The lower bound, start checkpoint and page-token range stay fixed. For latency
measurements, compare the original and quoted reply's server creation times.
The CLI's formatted timestamps may have only minute resolution and the local
receipt clock can differ from server time.

Verification: `cargo test --manifest-path apps/mcp-rust/Cargo.toml -p keepwork-mcp --lib feishu`. The isolated event fixture holds both queues and checks duplicate pushes, a missed push, private search, clock skew and shutdown without sending. Node checks: `node --test scripts/messaging.test.cjs scripts/personas.test.cjs`, `npm run check:shared`.

DingTalk uses event subscriptions for triggers; it reads the active conversation on demand before generation and again before delivery, without periodic history polling. Self-authored group @me events are accepted, while ordinary self messages and AI reply echoes remain filtered. Live upstream delivery of self mentions still requires verification.

### 本机客户端自动监督

Dashboard 首页的“自动随钉钉 / 飞书客户端运行监督”开关保存到 `~/.keepwork-mcp/config.json` 的 `autoFollowImClients`，默认 `true`。Windows 使用进程名，macOS 使用 `ps` 中主程序路径检测 DingTalk / Feishu / Lark；不读取聊天内容、不调用模型，也不将此信号称为桌面登录验证。

启动时立即检查，此后每 5 分钟检查。对应客户端进程存在时，钉钉运行指定 profile 的 `dws auth status`（可由 CLI 刷新已有 token），飞书运行指定 profile 的 `auth status --verify`。认证失败或检测失败时暂停监听并取消排队/进行中的自动回复；不会自动执行交互登录。条件恢复后只恢复已启用的绑定；手动停止和会话防循环暂停不会被覆盖。未配置分身时不会自动创建绑定。

关闭此开关后，已启用的绑定按原有行为独立运行，不再受客户端进程限制。设置是本机设置，并非跨设备锁：两台电脑都运行客户端时仍可能同时满足条件。Windows/macOS 以外系统在开关开启时保持等待，可关闭开关使用独立监听。

`GET /admin/channels` 包含 `supervisor` 检测结果；`POST /admin/channels/supervisor` 接收 `{ "enabled": boolean }`。沿用管理 API 的 Origin / pairing token 检查。

Dashboard 渠道卡片默认展示账号与公司名。已启用的绑定只提供“断开连接”，断开后才能再次“连接”；断开会持久关闭该绑定的监听/自动回复，不退出 CLI 账号。连接操作仍受客户端自动监督条件约束。未绑定渠道通过“连接设置”进入内置 AIChat；“AIChat 排查”加载指定渠道的排查上下文，不携带凭据、不自动调用模型或发送测试消息。`POST /admin/channels/connection` 使用 `{id, action: "connect" | "disconnect"}`，拒绝未先断开的连接请求。


### 飞书完整参与者上下文与静默（2026-10-21）

飞书触发规则忽略普通本人消息和 AI 回声；2026-10-22 起，平台 mentions 中明确 @本人 ID 的本人消息可触发分身回复（单聊和群聊），不将手输的 @名字当作真实提及。轮询收到的本人消息保留在该绑定的本机会话记录中，作为发出消息展示，不计入收件未读。每次准备代答时，通过个人 CLI `+chat-messages-list` 读取当前聊天最新 50 条消息；如果目标消息带有话题 ID，再用 `+threads-messages-list` 读取该话题最新 50 条回复。按消息 ID 去重、时间排序，明确标记本人（人类）、其他参与者及 AI/机器人，不再仅使用单个发言者的历史往返。其他聊天不进入上下文；新增读取不触发自动回复，也不把远端聊天历史导入第二大脑。

这里的完整指覆盖所有参与者，并非无限历史：更早分页不自动追溯，每条正文最多给模型 1000 字符并标注截断，图片等仅显示 CLI 提供的占位信息，不下载附件。目标消息不在当前窗口或已撤回时保持沉默；读取、授权或身份检查失败时不发送无上下文回复。目标正文以本次读取的最新版本为准。

提示词要求本人已回答、讨论已结束或没有必要补充时仅输出 `(...)`。服务吞掉这个独立输出（兼容前置 `【AI 代答】`），记录“模型判断无需回复”，不会向飞书发送该符号。正文中普通提及 `(...)` 不会被当作静默。

飞书历史的时间可能只精确到分钟。同一分钟内，先按各自列表的 `message_position` 数值还原顺序，缺少位置时沿用飞书返回的倒序并反转。群聊和话题各自定位目标消息，再按消息 ID 去重。生成前和发送前都检查目标之后的本人发言。更早的本人提问和上一轮机器人回复不会遮住新问题。若同分钟的另一页没有共同的目标消息，无法确认先后的本人发言仍按人工接管处理。

Rust 助手把本轮本人 @ 提问标在模型历史里。对“某个对象的作用是什么”等问法，检索时优先使用提问的对象，模型仍收到原问。只允许根据本轮命中的资料标注出处，上一轮的来源不自动适用于下一轮。

非静默答案在发送前再次读取同一聊天及当前话题。若时间线出现新增、修改或撤回，或本机已收到目标消息之后的本人发言，本次答案取消并记录原因；不自动重试旧答案。下一条符合触发规则的新消息按正常队列处理。读取失败同样阻止发送。此机制不能提供飞书服务器上的原子“检查并发送”：最后读取与实际发送之间仍有极短竞态窗口，消息可见性也取决于飞书接口。

验证：`TMPDIR=/private/tmp node --test --test-timeout=30000 scripts/messaging.test.cjs scripts/personas.test.cjs` 全部 68 项通过，`npm run check:shared` 与 `git diff --check` 通过。macOS 默认临时目录的 `/var` 与 `/private/var` 别名会触发现有登录测试路径断言，使用真实临时目录后通过。模拟覆盖本人和多人上下文、话题去重、机器人/媒体占位、静默、自我回声、生成期间本人/他人插话、编辑/撤回及读取失败。未向真实联系人发送测试消息。源码修改需要由运行中的 MCP 加载更新后才生效。


### Rust 钉钉自动代答（0.2.268 起）

钉钉自动代答在消息入队和消息标注时间两者中较晚的时刻起至少等待 5 分钟。连续私聊只保留最新问题，前面的内容作为上下文。等待期间不占用生成任务。本人回复、手动接管、撤回或身份校验失败都会阻止代答。重启不重放未完成任务。

生成前和发送前各读取一次当前聊天。以 DWS 校验的目标消息为界，取同一会话和话题中 24 小时内最近 12 条符合条件的早先消息，每条最多 600 字符。区分本人、对方与代答，群聊排除无关成员，原生引用优先。历史帮助理解指代，只给本地检索补充主题。涉及主人决定、上下文不足、仅寒暄、模型未明确判断清楚有用且适合披露时保持静默。

支持 `dingtalkBrainSearchVersion: 1` 的助手识别账号专属的 `"dingtalkBrain":"all"`。该模式要求 `knowledge: []`，旧助手仍按空白名单执行。没有此字段的账号保留原白名单。全脑检索优先查阅 `_wiki`，在本机大脑中按关键词选取 Markdown 和文本片段。单次扫描上限为 4000 个文件、约 32 MB，单文件不超过 256 KB。跳过隐藏目录、链接、凭据和规则文件。对外剔除敏感行和私人日记等资料，省略本机路径。经账号和会话验证的本人自问私聊可使用私人背景，群聊不享受此例外。全脑资料不能在模型不可用时作为原文直接外发。

在 AIChat 的钉钉自动回复设置里编辑“钉钉代答系统提示词”。“使用默认提示词”只改变草稿，保存后生效。分身还会解析大脑根目录和匹配资料所在目录及其父目录的 `AGENTS.md`，从中提取适用的行为约束。规则与普通资料分离，不能授予额外权限或改变收件人。修改提示词不会跳过 5 分钟等待和发送前复核。

### 钉钉同步采用会话上下文与静默（2026-10-21）

钉钉继续使用事件监听作为触发源，准备代答及发送前通过 `dws chat +chat-messages` 读取当前会话最新 50 条消息，存在话题 ID 时再读取 `+thread-replies` 最新 50 条。单聊使用事件发送者的 openDingTalkId 定位，群聊使用事件会话 ID；全程固定绑定 profile，并验证账号身份。读取结果遵循 `im.message-list.v1`，有失败项或异常不完整结果时不发送；允许单页之后还有更早历史，但不宣称已经读取全部历史。正文长度和附件占位限制与飞书一致。

本人消息保留为本机发出记录，不触发普通自动回复；本人群内显式 @自己的既有入口保留，AI 回声仍被过滤。两渠道共享上下文格式、独立 `(...)` 静默规则及发送前时间线变化检查。模型可在本人已完成回答时选择沉默；生成期间出现新消息、正文变化或读取失败时不会发送过时答案。没有新增全账号轮询，也不会向真实联系人发送测试消息。生效需要 MCP 加载更新后的构建。


钉钉扩展验证：两渠道定向回归 23 项全部通过，`npm run check:shared` 和 `git diff --check` 通过。消息/分身完整套件 75 项中 74 项通过，既有 `real headless browser completes sequential worker handshakes and retains the browser` 用例在 30 秒后超时；不能将本次完整套件报告为通过。该浏览器用例单独复核通过（1/1），保留完整运行的超时记录。未做真实账号发消息验收。


## Single channel brain binding

Each daemon-managed DingTalk/Feishu channel reserves one canonical existing local second-brain directory before invoking its CLI. There is no recent-chat/default-workspace fallback. The two channels have independent reservations, persisted in `channel-roots.json`; disconnect, browser close, daemon restart and new chat presence do not clear or replace them. Dashboard channel cards display `root`; account status probes do not execute without a valid pinned root.

A different directory returns HTTP 409 `{code:"CHANNEL_OCCUPIED", channel, occupiedRoot, requestedRoot, confirmationRequired:true, error}` before starting another listener. AIChat must show the paths and ask whether to switch. After explicit user confirmation, retry persona `channel-connect`/`channel-login`, `/messaging/start`, or dashboard `/admin/channels/connection` with `switchFromRoot` equal to the displayed occupied root. The server checks that value again, stops old channel bindings and pending starts, and persists the new reservation before connecting. A stale confirmation cannot overwrite a newer reservation. Configuration and old-binding restarts cannot silently restore the old directory. Login/session ownership and explicit persona roots remain unchanged.

Verification: `node --test scripts/messaging.test.cjs scripts/channel-status.test.cjs scripts/client-supervisor.test.cjs scripts/dashboard.test.cjs`; isolated UI fixture: `node --test scripts/channel-binding-http.test.cjs scripts/channel-binding-browser.test.cjs`. The fixture exercises displayed paths, cancel and confirm without real accounts or messages.


### Same-brain connection reuse regression

A browser's owner capability and persona ID are not a second-brain path conflict. `channel-connect` for the same canonical brain now joins the existing DingTalk/Feishu binding and reuses its listener. The joining owner/persona is persisted as an authorized peer so subsequent status and inbox requests succeed; repeated joins are idempotent. The original automatic responder and prompt remain unchanged, preventing duplicate replies or a second chat silently replacing the responder. Removing a peer leaves the listener running; removing the primary responder stops it before another peer can resume. Different brain paths still require the explicit switch flow above.

Regression: `scripts/messaging.test.cjs` cases `connectAgent reuses...` and both `shares one listener...` cases cover cross-owner reuse, one listener, unchanged responder, persistent membership, unauthorized access rejection, peer removal and different-root conflicts. This fixes the false “该身份已由其他分身使用” shown when AIChat and the dashboard already used the same brain directory.


### Brain-scoped state display

Persona channel snapshots and channel access resolve the persona's current canonical local brain path from the server's persona registry, rather than requiring a previous Connect call or a matching browser owner. All clients on that path see the same runtime status, errors, enabled state and shared inbox counts immediately. Existing messaging events notify all persona subscribers, so disconnect/reconnect changes refresh every client. Snapshot reads never invoke a CLI, create a peer or start a listener. Live bindings precede historical stopped profiles for clients that display one badge per channel. Clearing/changing a persona's brain immediately removes access to the previous brain even if an old peer association remains on disk.

Regression cases in `scripts/messaging.test.cjs`: `status is shared...` (both channels), `persona snapshots and notifications agree...`, and `shared channel snapshot places...`; `scripts/personas.test.cjs` verifies the current-root resolver. This addresses a grey AIChat channel badge while the dashboard reports the same brain as listening.


### 本人通过 @本人对话（2026-10-22）

无需创建机器人。飞书使用原个人 CLI 和绑定分身，在单聊（包括平台可读取的自己会话）或群聊中，本人发送且 mentions 指向当前账号 ID 的消息可触发分身；单聊仍按单聊读取上下文。普通本人消息、@其他人、纯文本 @名字、AI 回复回声不触发。重复消息仍按 ID 去重，发送前仍检查会话变化。模型提示明确这是本人向分身提问，避免误判为本人已经回答。

钉钉沿用已有本人 @本人事件入口，CLI 上游是否投递仍待真实账号验证。飞书 Node 与 Rust 助手约每十分钟检查本人消息，Rust 已授权机器人群还支持事件唤醒和本人群历史补查。本人会话的检索可见性及客户端是否提供真实 @ 操作仍需实测。未增加别名配置或任意 @XXX 文本触发。

验证：新增飞书单聊/群聊本人 @本人用例均通过，覆盖真实 mention ID、普通本人消息、@其他人、去重和 AI 回声。`npm run check:shared`、`git diff --check` 通过。消息与分身套件 92 项中 91 项通过，既有真实无头浏览器握手用例超过 30 秒超时；不报告整套通过。未发送真实消息，未重启或部署运行中的 MCP。

## Named persona routing

```mermaid
flowchart LR
    CLI[Shared DingTalk / Feishu account] --> Inbox[One transport inbox and deduplication]
    Persona[Owner brain + independent agent role and group assignments] --> Router[Named persona router]
    Inbox --> Router
    Router --> Named[Explicitly named agents]
    Router --> Home[Otherwise: agents assigned to this group]
    Named --> Reply[Agent-scoped context and selective reply]
    Home --> Reply
    Reply --> Delivery[Shared conversation rate limit / takeover / delivery]
    Delivery --> CLI
```

Assigned-group messages enter each assigned agent's relevance evaluation; irrelevant messages produce `(...)` and no send. In other groups only a name match activates an agent. Explicit names take priority over unnamed home agents; multiple named agents may each respond. Latin names use NFKC, case-insensitive word matching; Chinese names need no spaces. An owner-authored group message naming an agent is eligible even without an account @mention. Automated messages remain excluded, including `【Name · AI】` replies. Direct messages and unclaimed legacy triggers retain their prior behavior; claimed messages do not additionally invoke the default persona.

DingTalk adds `user_im_message_receive_group_all` to the shared event listener while any custom agent is enabled. Feishu uses the account-wide checks described above. Permission and CLI failures surface in channel status. Both transports require access to the chat. Configured group names are display labels. Channel, account and group ID determine routing.

Incoming messages are stored once. Each replying agent gets its own queued configuration snapshot, receipt/delivery key, prompt and history key. Queue/rate budgets and manual takeover remain per shared conversation. Before sending, recheck current persona, brain, role, assignments, instruction files, reply rules and conversation snapshot. Changes, deletion, cancellation or takeover withhold stale answers. Unknown sends are never automatically replayed. Removing a custom agent preserves a shared connection used by remaining personas. Duplicate copies of the same stable agent identity in registered clients are routed once, preferring the original transport owner.

Custom-agent skill guidance cannot expand external-message permissions: unassigned-group named replies use supplied public knowledge and a tool-free adapter/worker. Assigned-group work uses declared tools and role-prompt write permissions; scope exceptions request owner approval. Existing legacy messaging execution behavior is unchanged. The computer, daemon and CLI authorization must remain available for background processing.

### Group nicknames

Explicit saves in the capable AIChat agent dialog queue a background nickname reconciliation, independently of message reception. For each assigned group the shared account advertises all enabled assigned agents, e.g. `username & A & B`. Use the original group nickname as the base, or the verified account display name when unset. Names are deduplicated and sorted; moving, renaming, disabling or deleting agents removes obsolete names. The last removal restores the exact original nickname, including an unset nickname. Other groups where agents respond only when named are not renamed.

`messagingNicknames.ts` serializes updates and stores only original/base/applied/pending nickname strings under hashed channel/account/group keys in local `group-nicknames.json`. Before writing, read and recheck the current nickname. Manual edits are preserved with a visible conflict. Persist intent before CLI mutation; an uncertain write is reconciled by reading on the next explicit save, never blindly replayed. Corrupt recovery metadata blocks writes. Requests above a conservative 300-byte bound are rejected rather than truncating names; server-side stricter limits surface separately. No nickname writes run on profile hydration, message arrival or daemon startup.

DingTalk uses verified `event status`, `chat group user-settings query --groups`, and self-only `chat group update-nick --conversation-id` (omit `--nick` to clear). Feishu uses verified user identity and `im chat.nickname get/update/delete --as user`; writing may require `im:chat.nickname:write`. A missing current-nickname field, mismatched identity, unsupported CLI or permission failure leaves the nickname untouched. Empty bases use a self-profile read; no other members are queried. No raw diagnostics/credentials are exposed.

HTTP saves accept transient `syncGroupNicknames:true` and return `nicknamePending:true`. Persona snapshots expose owner-scoped `nicknameSync:{pending,warnings}` via existing change notifications; nickname failures never pause replies. `messaging-options` advertises `nicknameVersion:1`; old services keep normal agent settings usable and show the upgrade hint. Deletion only restores groups already managed by this daemon. Tests: `scripts/messaging-nicknames.test.cjs` plus the messaging/persona suites.

### Manual nickname assignments

On already-enabled shared transports, having custom personas subscribes to group messages even when their settings-based group lists are empty. Reception reads the verified account's own nickname. Exact NFKC/case-normalized names in ampersand-delimited slots after the human name add dynamic group assignments; duplicate persona names fail closed. The service never uses another member's nickname or untrusted event text as assignment authority. Discovery is serialized per account/group, capped in memory, refreshed on incoming group messages and before sending, and rebuilt after restart. Read failures remove discovered permissions and surface a channel warning; explicit settings assignments remain intact. Incoming reservations prevent concurrent duplicates while nickname lookup is pending. No channel is started merely by creating a persona.

Owner conversation tools can search accessible groups and edit a target persona's nickname slot after the existing explicit tool approval. They preserve other slots and manual base names, verify account identity and current nickname before writing, and journal uncertain writes. These manual assignments are not copied into portable profile group lists. The dynamic router gives them the same role/skill restrictions, selective silence, takeover and deduplication as settings assignments. Removing a slot removes its dynamic assignment; an independently configured group remains assigned until removed in settings. `nicknameRoutingVersion:1` advertises discovery and conversational assignment support.

Assigned-group work tools are checked at each invocation, not only before the final reply. Shared-brain public reads follow the selected-directory/text-file policy; role-directed repository tools support absolute file paths and command `cwd`. Custom agents default to write capability, with writable/read-only scope defined by the saved role prompt. `agentRolePolicy.ts` instructs the model to execute in-scope work autonomously and set `requireApproval:true` for unclear/out-of-scope actions. This is prompt-based authorization, not a filesystem ACL: the host does not infer arbitrary natural-language path permissions. Scope-exception approvals identify the group and action. Cancellation and configuration/takeover changes still prevent stale tool operations. Existing receipt/tool-call deduplication prevents replay; restart does not resume side effects. Group execution never receives the owner transcript, assignment-management tools or an unrestricted native CLI runner. Role write permission does not authorize disclosure or implicit commits/pushes/deployment.

Nickname reconciliation keeps configured suffixes separate from discovery results: it never computes a managed nickname from its own previously emitted suffix. Manual slots remain in the baseline and are not appended twice after Unicode normalization. Conversational changes retain the settings baseline through uncertain writes. Both plain-group and group-mention events discover self-nickname assignments and allow assigned-group work; the asynchronous read is followed by a second deduplication check. Busy queued/running channel work is exposed to persona rebinding. Role instructions are never silently shortened by the browser worker; oversized instruction payloads fail explicitly.

## Multi-computer coordination

Opt in from Dashboard → Personas → Messaging computers. The verified Keepwork account shares one ordered computer list; each channel identity elects its highest-ranked eligible daemon. Stable installation IDs live in the MCP home, local participation flags in `messaging-v1/coordination-settings.json`, and offline receipt journals in `messaging-v1/coordination/`. Tokens remain in presence memory. Browser closure does not stop coordination.

The server must advertise `account.coordination.v1`. Normal startup uses the Git-ignored `var/coordination/` directory under its checkout; `KEEPWORK_COORDINATION_DIR` is an optional override. Keep this directory across restarts and updates. Preferred return drains accepted work before releasing the 30-second lease (renewed every ten seconds). Shared receipt keys exclude browser owner and local binding IDs. The gateway checkpoints Feishu pagination, takeover state and rate history; message bodies and model context remain local. Seven-day receipts prevent replay of accepted/unknown work; this can sacrifice an interrupted reply rather than repeat it.

Availability-first is deliberate: a gateway confirmed in this daemon run can continue offline, while an online standby may take over after expiry. Duplicates are possible during that partition. Cold starts and standbys never self-promote offline. Reconnect merges offline receipts before restoring eligibility. Manual takeover changes must use the active computer; disconnected state is not synchronously replicated. Existing local-mode services must be stopped/upgraded before enabling coordination; unconnected old services cannot be discovered remotely.

Owner-scoped GET/POST `/agents/personas/messaging-computers` shares persona SSE invalidations. The loopback dashboard uses authenticated `/admin/messaging-computers` (POST additionally checks Origin). Rankings use expected revisions. Ordinary persona chats, schedules, manual sends and remote execution delegation are unchanged. No production server or local daemon is restarted by source verification.


## Manual image attachments

DingTalk conversation inbox views advertise `replyImage: {version:1, transport:"file", maxBytes:5242880, mimeTypes:["image/png","image/jpeg","image/gif","image/webp"], richTextVersion:1}`. The reply panel offers local selection or clipboard paste and a removable preview. An image sent by itself uses the current-user DWS `+messages-send --msg-type file --file` flow and arrives as a downloadable attachment. Text and a selected image go in one message when the server supports `richTextVersion:1`. Older services keep their standalone text and image capabilities.

`POST /agents/personas/:id/reply-image` takes `{binding, conversation, requestId, image:{name,mimeType,base64}}`. `POST /agents/personas/:id/reply-rich-text` also requires `text`. Both routes share a bounded 7 MiB + 64 KiB JSON limit and validate the owned conversation or assigned group, strict base64, decoded size, MIME and image signature. The service creates a private staging directory and passes a generated relative filename to DWS. It cleans the directory after the attempt. The Markdown command runs from that directory and treats the caption as literal text. A DWS dry run must recognize the one selected image before the service allows delivery. The inbox stores the caption and image metadata. The temporary path and image bytes stay out of inbox storage.

The service persists an unknown-outcome ledger before the external send. A send receipt yields `sent`; definite pre-send/CLI rejection yields `failed`; a disconnect, malformed receipt or uncertain outcome yields `unknown`. Reusing a request ID never resends and conflicting content is rejected. An upload receipt alone is insufficient to report sent. The client keeps uncertain image identity and asks the user to verify in DingTalk instead of automatically resubmitting. No real-account image is sent by automated verification.
