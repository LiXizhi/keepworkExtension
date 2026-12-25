#!/bin/bash
# Dedicated unsigned UI checks on a fresh, simulator-only destination.
set -euo pipefail
export DEVELOPER_DIR="${DEVELOPER_DIR:-/Applications/Xcode.app/Contents/Developer}"
export PATH="$DEVELOPER_DIR/usr/bin:$PATH"
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
args=(-jobs 3 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO)
for method in "$@"; do
  if ! [[ $method =~ ^test[A-Za-z0-9_]+$ ]] || ! grep -Eq "func $method\\(" UITests/V5OfflineUITests.swift; then
    echo "Unknown offline UI test: $method" >&2
    exit 2
  fi
  args+=("-only-testing:AIPetV5UITests/V5OfflineUITests/$method")
done
out=${AIPET_UI_DERIVED_DATA:-"$root/.cache/V5-UI"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
device=""
changed=0
mapping() {
  xcrun simctl runtime match list -j | python3 -c 'import json,sys
entry=json.load(sys.stdin)[sys.argv[1]]
print(entry.get("chosenRuntimeBuild","-"))' "$sdk"
}
cleanup() {
  local result=$? failed=0 current
  set +e
  if [[ -n "$device" ]]; then
    xcrun simctl shutdown "$device" >/dev/null 2>&1
    xcrun simctl delete "$device" || failed=1
  fi
  if [[ $changed == 1 ]]; then
    current=$(mapping) || failed=1
    if [[ "$current" == "$runtime_build" ]]; then
      if xcrun simctl runtime match set "$sdk" --default --sdkBuild "$sdk_build" && [[ "$(mapping)" == "$original" ]]; then
        echo "Restored SDK match to $original"
      else
        echo "Unable to restore SDK match to $original." >&2
        failed=1
      fi
    elif [[ "$current" != "$original" ]]; then
      echo "SDK match changed during tests. Left the new setting untouched." >&2
    fi
  fi
  if [[ $failed == 1 && $result == 0 ]]; then result=1; fi
  exit "$result"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
# Some Xcode patch releases use a newer SDK build than the installed simulator.
# Only opt into a temporary match for a single available patch of the same OS.
xcrun simctl runtime match list -j > "$out/sdk.json"
xcrun simctl list runtimes -j > "$out/runtimes.json"
selection=$(python3 - "$out" "$(xcrun --sdk iphoneos --show-sdk-build-version)" <<'PY'
import json,sys,pathlib
folder=pathlib.Path(sys.argv[1])
sdk_build=sys.argv[2]
sdk,match=next((k,m) for k,m in json.loads((folder/'sdk.json').read_text()).items()
               if k.startswith("iphoneos") and m["sdkBuild"]==sdk_build)
version=sdk[len("iphoneos"):]
runtimes=[r for r in json.loads((folder/'runtimes.json').read_text())["runtimes"]
          if r.get("isAvailable") and ".iOS-" in r["identifier"] and
          r["version"].split(".")[:2]==version.split(".")[:2]]
chosen=match["chosenRuntimeBuild"]
preferred=[r for r in runtimes if r["buildversion"]==chosen]
if not preferred and (len(runtimes)!=1 or chosen!=match["defaultBuild"] or
                      any("override" in k.lower() and v for k,v in match.items())):
    sys.exit("No unambiguous installed runtime for this SDK. Existing preferences were left unchanged.")
runtime=(preferred or runtimes)[0]
print(sdk,sdk_build,chosen,runtime["identifier"],runtime["buildversion"])
PY
)
read -r sdk sdk_build original runtime runtime_build <<< "$selection"
if [[ "$original" != "$runtime_build" ]]; then
  if [[ "${AIPET_TEMP_SDK_MATCH:-0}" != 1 || "$(mapping)" != "$original" ]]; then
    echo "SDK expects $original, installed runtime is $runtime_build. Review the mapping and set AIPET_TEMP_SDK_MATCH=1 for a temporary match." >&2
    exit 2
  fi
  changed=1
  xcrun simctl runtime match set "$sdk" "$runtime_build" --sdkBuild "$sdk_build"
  if [[ "$(mapping)" != "$runtime_build" ]]; then
    echo "Temporary SDK match was not applied. No simulator created." >&2
    exit 2
  fi
  echo "Temporary SDK match $sdk_build -> $runtime_build"
fi
created=$(xcrun simctl create 'V5 Offline UI' "${AIPET_UI_TYPE:-com.apple.CoreSimulator.SimDeviceType.iPhone-17}" "$runtime")
[[ "$created" =~ ^[0-9A-Fa-f-]{36}$ ]] || exit 2
device=$created
echo "Using a disposable ${runtime##*.} simulator"
xcodebuild test -project AIPetDevelopment.xcodeproj -scheme AIPetV5UITests \
  -configuration Debug -sdk iphonesimulator -destination "platform=iOS Simulator,id=$device" \
  -derivedDataPath "$out" -parallel-testing-enabled NO -maximum-concurrent-test-simulator-destinations 1 \
  "${args[@]}"
