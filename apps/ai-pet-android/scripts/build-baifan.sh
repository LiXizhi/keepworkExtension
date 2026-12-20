#!/bin/bash
# Compile both debug packages serially in this checkout. No source staging or device access.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
out="${1:-build/baifan}"
mkdir -p "$out"
out=$(cd "$out" && pwd)
test -s .toolchains/dev-debug.keystore || { echo "Restore the paired debug signing key first." >&2; exit 1; }
export ANDROID_SDK_MANAGER_DISABLE_SDK_MANAGER=true CARGO_NET_OFFLINE=true
lock=build/baifan-pair.lock
mkdir -p build
mkdir "$lock" || { echo "Another paired build is running. Check $lock." >&2; exit 1; }
trap 'rmdir "$lock"' EXIT
inventory() {
    python3 -B - <<'PY'
import hashlib
from pathlib import Path
paths = [Path(name) for name in ("cloud/build.gradle.kts", "build.gradle.kts", "settings.gradle.kts",
                                  "../../brand.config.json", "scripts/build-cloud-rust.sh")]
paths.extend(p for p in Path("cloud/src").rglob("*") if p.is_file())
for path in sorted(paths):
    print(hashlib.sha256(path.read_bytes()).hexdigest(), path, sep="  ")
PY
}
inventory > "$out/inputs.sha256"
version=$(sed -n 's/^ *versionName = "\([^"]*\)".*/\1/p' cloud/build.gradle.kts)
code=$(sed -n 's/^ *versionCode = \([0-9]*\).*/\1/p' cloud/build.gradle.kts)
test -n "$version" && test -n "$code"
for variant in regular v5qa; do
    bash scripts/build-cloud.sh "-PbaifanTarget=$variant" :cloud:testDebugUnitTest --offline --max-workers=3 --no-daemon \
        -Dorg.gradle.jvmargs=-Xmx1536m 2>&1 | tee "$out/build-$variant.log"
    python3 -B scripts/check-cloud-jvm.py 2>&1 | tee "$out/jvm-$variant.log"
    inventory | cmp - "$out/inputs.sha256"
    cp cloud/build/reports/lint-results-debug.txt "$out/lint-$variant.txt"
    cp cloud/build/outputs/apk/debug/cloud-debug.apk "$out/Baifan-$version-$code-$variant.apk"
done
python3 -B scripts/verify-baifan.py "$out" | tee "$out/apk.log"
