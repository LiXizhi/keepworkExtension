#!/usr/bin/env bash
# One-click Mac bootstrap for keepwork-mcp (127.0.0.1:8089) + mobile-relay (127.0.0.1:8091) + Tailscale Serve HTTPS (8443).
set -euo pipefail

REPO_ROOT="$(CDPATH= cd -- "$(dirname "$0")/../../.." && pwd)"
MCP_HOME="${KEEPWORK_MCP_HOME:-$HOME/.keepwork-mcp}"
RELAY_CFG="${KEEPWORK_MOBILE_RELAY_CONFIG:-$MCP_HOME/mobile-relay.json}"
LOG_DIR="$MCP_HOME/logs"
mkdir -p "$LOG_DIR"

if [ ! -f "$RELAY_CFG" ]; then
  echo "[up] Initializing $RELAY_CFG (with --lan-tls enabled)..."
  WS_ARGS=(--workspace "keepwork:$REPO_ROOT" --lan-tls)
  if [ -d "$HOME/Projects/Feiyu" ]; then
    WS_ARGS+=(--workspace "feiyu:$HOME/Projects/Feiyu")
  fi
  node "$REPO_ROOT/apps/mobile-relay/src/cli.cjs" init "${WS_ARGS[@]}"
fi

if curl -sf --max-time 2 http://127.0.0.1:8089/health >/dev/null 2>&1; then
  echo "[up] keepwork-mcp already running on 127.0.0.1:8089"
else
  echo "[up] Starting keepwork-mcp on 127.0.0.1:8089..."
  nohup node "$REPO_ROOT/apps/vscode-extension/dist/cli.js" --port 8089 --root "$REPO_ROOT" \
    </dev/null >"$LOG_DIR/keepwork-mcp.log" 2>&1 &
  sleep 2
fi

if lsof -nP -iTCP:8091 -sTCP:LISTEN >/dev/null 2>&1; then
  echo "[up] mobile-relay already running on 127.0.0.1:8091"
else
  echo "[up] Starting mobile-relay (loopback 8091 + LAN TLS 8444 + Bonjour mDNS)..."
  nohup node "$REPO_ROOT/apps/mobile-relay/src/cli.cjs" start --lan-tls \
    </dev/null >"$LOG_DIR/mobile-relay.log" 2>&1 &
  sleep 1
fi

TS_BIN=""
if command -v tailscale >/dev/null 2>&1; then
  TS_BIN="tailscale"
elif [ -x "/Applications/Tailscale.app/Contents/MacOS/Tailscale" ]; then
  TS_BIN="/Applications/Tailscale.app/Contents/MacOS/Tailscale"
fi

if [ -n "$TS_BIN" ]; then
  echo "[up] Configuring Tailscale Serve (tailnet-only HTTPS 8443 -> 127.0.0.1:8091)..."
  "$TS_BIN" serve --bg --https=8443 http://127.0.0.1:8091
  "$TS_BIN" serve status
else
  echo "[up] Tailscale CLI not found; relay is listening locally on http://127.0.0.1:8091"
fi

node "$REPO_ROOT/apps/mobile-relay/src/cli.cjs" status
