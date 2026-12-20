#!/bin/sh
# sh scripts/v5-mobile/baseline.sh REPO_ROOT SCRATCH
set -eu
repo=$(cd "$1" && pwd)
mkdir -p "$2"
scratch=$(cd "$2" && pwd)
export TMPDIR="$scratch/" PYTHONDONTWRITEBYTECODE=1
export CLANG_MODULE_CACHE_PATH="$scratch/clang-modules"
export SWIFTPM_MODULECACHE_OVERRIDE="$scratch/swift-modules"
failed=0
run() {
    printf '\n$ %s\n' "$*"
    if "$@"; then echo 'exit 0'; else echo "exit $?"; failed=1; fi
}
cd "$repo"
run node scripts/check-brand-config.cjs
run node --test scripts/brand-config.test.cjs
run node --test scripts/v5-mobile/web-login.test.cjs
run bash apps/ai-pet-ios/scripts/check-workspace-save.sh
run node --test contracts/ai-pet/test/*.test.cjs
cd "$repo/apps/ai-pet-android"
export JAVA_HOME="${JAVA_HOME:-$PWD/.toolchains/jdk-17.0.21+9/Contents/Home}"
run "$JAVA_HOME/bin/javac" -version
for suite in session-progress overlay-bounds voice-arbiter voice-transport voice-uplink companion-timeline relay-client companion-text; do
    run sh "scripts/check-$suite.sh"
done
run python3 scripts/check-voice-latency.py --self-test
run sh scripts/check-v5-overlay.sh
# AIPetCoreChecks is built by native.py with local swiftc and isolated output.
exit "$failed"
