# Paracraft CLI hub + external WASM NPL code wiki

The experimental `world_files` client action forwards identity-pinned file
requests through the same native HTTP/poll dispatcher. It does not expose
`http_request` or arbitrary roots. AIChat uses it for a transient
conversation-local `//.paraworld/` root. Engine confinement and expected-content
checks are authoritative. Poll forwarding is tested; full live native/WASM
file-workspace acceptance is pending engine ordinary-file support.

The Keepwork MCP daemon on `http://127.0.0.1:8089` is more than MCP tools. It is also the **loopback hub** for desktop Paracraft and an optional **external HTTP front** for a web-paracraft (WASM) NPL code wiki.

Engine side (identity, `http_request`, `site_url`): `c:/lxzsrc/ParaEngine/paraworld` → `docs/aries/paracraft-cli.md`.  
AIChat UI: `tools/Paracraft/ParacraftTool.html` + `docs/local-mcp.md`.

Bind **127.0.0.1 only**. Never expose `:8089` on the LAN.

## Desktop clients

Desktop Paracraft registers on start (`POST /paracraft/register`). While this daemon is up it also scans `127.0.0.1:8099-8115` and pings `/ajax/paracraft_cli?action=health`.

- If `nplPort` pings, the hub returns `useNpl: true` and dispatches to that NPL HTTP port (no long-poll).
- Otherwise the client long-polls `POST /paracraft/:id/jobs/poll` (and heartbeats) until the hub goes down.
- `GET /paracraft/clients` lists **desktop** clients only. WASM (`platform=wasm`) is omitted so AIChat does not duplicate the web iframe as a desktop tile.

Public actions include `health`, `world_status`, `get_scene_info`, `query_scene`, `read_scene_object`, `command_catalog`, `run_command`, `screenshot`, `camera_capture`, `open_world`, `exit`, `bring_to_front`. Do not put `http_request` on this allowlist or on the timeline.

Use `paracraft_cli({action:"skill",params:{path:"references/commands.md"}})` for common slash-command workflows and `action:"command_catalog"` with the selected `clientId` for read-only discovery. With an older engine, read its bundled `paracraft-cmds.md` instead. A listed command may still require a specific game mode or host permission.

MCP tools `paracraft_clients`, `paracraft_get_scene_info`, `paracraft_query_scene`
and `paracraft_read_scene_object` expose progressive read-only scene inspection.
Pass an explicit `clientId`; scene arguments/results forward unchanged over
native HTTP or poll jobs. A chunk read returns at most 200 bottom-to-top
`/setblock` lines and an opaque continuation cursor. Missing chunks are unknown.
Cursor expiry and object-reference validation belong to the engine.
Focused transport check: `node --test scripts/paracraft-scene.test.cjs`.

`POST /paracraft/:id/camera_capture` takes `eye` and `lookat` world-coordinate
vectors. The desktop engine returns a one-shot 400x300 JPEG and camera metadata.
It bypasses ordinary screenshot caching and never populates the player thumbnail
cache, on either direct NPL or poll-job transport. It has no cached fallback.
The engine rejects unsupported platforms; this is not a scene-revision fence.

## Debugging desktop ParacraftCLI

Reuse the **Keepwork MCP: Dev Server (8089)** task defined in
`apps/vscode-extension/.vscode/tasks.json`. It runs `npm run dev:server` from the
VS Code app directory, watches/rebuilds shared sources and restarts the daemon
after successful builds. From this repository root, the equivalent is:

```powershell
npm run dev:server --prefix apps/vscode-extension
```

Do not run the unprefixed app script from the root, launch a duplicate daemon,
or package/publish the extension merely to test. If the task exits, inspect its
output and cwd. Always verify the live service separately:

```powershell
Invoke-RestMethod http://127.0.0.1:8089/health -TimeoutSec 5
Invoke-RestMethod http://127.0.0.1:8089/paracraft/clients -TimeoutSec 5 | ConvertTo-Json -Depth 5
```

Require `name: keepwork-mcp`. Start desktop Paracraft with `debug="main"`, open the
intended world, and check its `clientId`, world identity, `worldEntered`, `nplPort`
and `useNpl`. An empty client list is distinct from an unavailable hub. Preserve
optional authentication and never print the pairing token.

Use the reported native port for
`http://127.0.0.1:<nplPort>/ajax/paracraft_cli?action=health` and
`http://127.0.0.1:<nplPort>/console` (NPL Code Wiki **Run as code (F5)**).
The native console is not at `:8089/console`. It is a developer execution surface,
not justification to weaken `/dostring` or expose raw NPL as a public CLI action.

For browser-driven launch, open
`http://127.0.0.1:3000/maisi/maisi/webgames/tools/AIChat/tools/Paracraft/ParacraftTool.html?pid=530`
using the actual frontend origin and desired project ID. Use the tool's desktop
launch controls: it reuses a matching client or clicks the registered Paracraft
URL protocol link and waits for MCP registration. Do not substitute a bare engine
launch or shell protocol invocation for this route-based debugging workflow.
Route-based reuse of project 530 was verified; fresh-launch verification is still
pending. See the engine guide below for the complete procedure and success checks.
Pin the client/world during tests; use an approved disposable writable world for
changes, not a read-only reference project. Keep terminal-tool confirmation unchanged.

For command-line project-530 debugging, the ParaWorld checkout also supplies
`bin/paracraft-cli-530.bat`. Use that helper instead of inventing an executable
launch command. **When 8099 is occupied it force-stops all `ParaEngineClient`
processes, not only project 530**; obtain approval before risking other worlds.
It does not start MCP. The canonical engine guide below documents invocation,
preflight precautions and post-launch verification under "Command-line launcher
for project 530". This is an approved alternative to the browser-driven route.

Transport success is not edit/capture completion. Inspect native callback results,
logs, and image contents. Ordinary screenshots can use cached results or fallback;
do not infer fresh frames solely from `fresh: true`. Independent camera validation
must compare player state and inspect the saved image before destroying the capture.

Detailed native capture API, console workflow, mock test command, and validation
limits are in the sibling ParaWorld checkout:
`c:/lxzsrc/ParaEngine/ParaWorld/docs/aries/paracraft-cli.md`, section
"Debugging desktop CLI with AIChat". Its Game `AGENTS.md` also contains agent-facing
instructions. Embedded WASM wiki debugging is separate and does not require MCP.

## WASM NPL code wiki

Web-paracraft (typically `:8088`) cannot bind a TCP port. Its embedded wiki does not require this daemon: a same-origin ServiceWorker/page RPC calls `paracraft-cli/http_request` directly in the owning WASM tab. This daemon is used only when an external browser or AIChat needs a standalone loopback URL. The WASM instance remains the origin of every response body (ParaIO + NPL `.page` / `ajax/console` / `ajax/debugger`).

Saved NPL server root (`WebServer:site_url()` inside WASM):

`http://127.0.0.1:<port>/webserver/<instance>/`

Wiki paths on that root: `console`, `debugger`, `ajax/debugger`, `ajax/console`, `/wp-includes/…`.

### External gateway handshake

1. WASM `GET /health`. Require `name === "keepwork-mcp"` and `webserverBase` (loopback origin, not a hardcoded 8089 if `keepwork.mcp.port` changed).
2. `POST /paracraft/register` with `platform: "wasm"`. The hub **assigns** `webparacraft1`, `webparacraft2`, … (reclaims the client’s previous slug if still free). Response includes `webserverInstance` and `webserverRoot` (trailing slash). WASM must save both; it must not invent a date/hex slug. Duplicate live desktop instance names are still rejected. Hub mapping is in-memory: F11 / `/webserver` always re-registers. WASM retries register after a hub restart.
3. WASM stores that string as `WebServer.site_host_url` for external access. The embedded popup translates the path to its own same-origin `__npl_webserver__` route instead of loading this HTTP URL.
4. WASM: browser `fetch()` long-polls jobs (JS `KeepworkHub`, not NPL `GetUrl`). After wiki jobs, NPL handles files on the game thread; network stays off that thread. Idle `waitMs` may stay up to 10s.

If `/health` fails, the external gateway is unavailable, but the embedded wiki remains available.

### Proxy

| Piece | Behavior |
|-------|----------|
| `ALL /webserver/:instance/*` | Strip prefix, enqueue `http_request` `{ method, path, headers, bodyBase64 }`, wait, write status/headers/body |
| Cookie `Keepwork-WebServer=<instance>` | Set on the first `/webserver/:instance/…` response. Routes root-absolute `/wp-includes`, `/ajax`, `*.page` that omit the prefix (wiki HTML uses `/wp-includes/js/NPL.js`) |
| Coalesce ~10ms | Parallel CSS/JS become one `flushJobs()` poll payload |
| `POST /paracraft/:id/jobs/results` | `{ results: [{ jobId, result }] }` — one HTTP call for many file bodies |
| Timeout | `http_request` slightly above the 15s CLI timeout (page compile); body cap 16MB; binary as base64 |

Wiki bytes come from WASM, not `GET /fs/file`.

## Code

| Path | Role |
|------|------|
| `src/core/paracraftClients.ts` | Register, job queue, coalesce, `listClients` (hide wasm), `webserverRoot` |
| `src/core/webserverProxy.ts` | `/webserver/:instance/*` + cookie fallback |
| `src/mcp/http.ts` | `GET /health` `webserverBase`; route wiki after `/paracraft/*` |

## Try external access

1. Restart Keepwork MCP so `/health` includes `webserverBase` (`npm run compile:only --prefix apps/vscode-extension` then restart the daemon / F5 the extension).
2. Open web-paracraft; its embedded wiki works independently of Keepwork MCP.
3. Run `/webserver -external` in the iframe to publish it to Keepwork.
4. Open `http://127.0.0.1:8089/webserver/webparacraft1/console` (or the ParacraftTool **Code Wiki** button). `GET /health` lists live `webservers`.
## Camera timeline

`GET /paracraft/:id/timeline` includes `cameraShots`, a newest-first list of up to
six independent `camera_capture` results with the same image fields as `screenshots`.
Both direct NPL and polled job results populate this separate in-memory history.
Camera captures never populate `lastScreenshot` or `screenshots`; project changes
clear both image histories. ParacraftTool uses screenshots for its main preview
and camera shots (including AI pet views) for its upper-right strip.

The single MCP gateway also supports desktop startup without a `clientId`:
`{action:"launch", params:{projectId:530, waitSeconds:15}}`. The hub first reuses
a desktop whose project matches and whose world has entered. Otherwise it opens
the installed Windows `paracraft://cmd/loadworld 530 debug="main"` protocol handler.
It never switches unrelated clients. A pending result contains `launchId`; poll
`{action:"launch_status", params:{launchId:"...",waitSeconds:0}}` until `ready`
returns `clientId`, then fetch world capabilities. Pending launches are shared
across HTTP/stdio and chats; registration deadline is 60 seconds. Saving or editing
the opened project remains a separate operation.
## World-local creation memory

### Client startup and local worlds

`launch` now permits omitted projectId: `{action:"launch",params:{waitSeconds:15}}`
starts through `paracraft://protocol="paracraft" debug="main"`, or reuses a
registered idle desktop without a pending project. It supplies no account token.
The response has target=client and is ready on client registration, even before
world entry. Supplying projectId retains project startup and target=project, which
requires the matching project to enter. Both modes share hub-owned pending launches;
poll launch_status by launchId. Existing entered worlds are not switched by startup.

Use `run_command` params `{world:{operation:"status"}}`, then create/open/save
with the structured world arguments from the engine's world-management.md.
`manage_world` is a frontend workflow name, not a CLI action. Local lifecycle
does not require sign-in; preserve current account/native permission checks.
Named worlds resolve under the client's configured default save root; retain
returned worldPath. Follow the packaged skill's client-startup.md, local-worlds.md
and login.md subguides for exact calls, asynchronous entry and optional `/signin`.

The gateway forwards native `world_docs` and `analyze_world`; action schemas remain
lazy through `paracraft_cli({action:"help",params:{action:"world_docs"}})`.
world_docs requires expectedIdentity and init/update; updates supply files with
path, managed-section content and full expectedContent from world_files reads.
It writes AGENTS.md or direct docs/*.md children and never saves native world blocks.
analyze_world requires expectedIdentity, optional kind/bounds/cursor/view, and returns
saved/live objects plus world_object refs for existing read_scene_object details.
Engine capability flags are worldDocuments, worldAnalysis, movieSequences and
cameraKeyframes. See [Skill workflow and validation](paracraft-creation-skill.md#world-memory-and-native-films).
