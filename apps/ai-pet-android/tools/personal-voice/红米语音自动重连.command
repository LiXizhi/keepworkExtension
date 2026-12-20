#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
export PATH="/opt/homebrew/bin:$HOME/Library/Android/sdk/platform-tools:$PATH"
serials=$(adb devices -l | awk '/ device .*usb:.*model:XIG03 / {print $1}')
if [[ -z "$serials" || "$serials" == *$'\n'* ]]; then
    echo "请通过 USB 连接一台已授权的红米 XIG03，解锁后再试。"
    exit 1
fi
exec ./relayctl usb --serial "$serials" --watch --start-relay
