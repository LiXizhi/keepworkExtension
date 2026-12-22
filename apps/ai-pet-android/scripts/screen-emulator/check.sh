#!/bin/bash
# Usage: check.sh OUTPUT_DIRECTORY prepare|boot|build|run|overlay|archive|verify|close [SCENE ...]
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
app=$(cd "$here/../.." && pwd)
out=${1:?Provide a dedicated output directory}
action=${2:?Choose prepare, boot, build, run, overlay, archive, verify or close}
shift 2
mkdir -p "$out"
out=$(cd "$out" && pwd)
repo=$(cd "$app/../.." && pwd)
[[ "$out" == */emulator && "$out" != "$repo"/* ]] || exit 2
export BAIFAN_TEST_OUT="$out"
python=${BAIFAN_PYTHON:-"$app/tools/personal-voice/.venv/bin/python"}
export HOME="$out/tmp" TMPDIR="$out/tmp"
export ANDROID_USER_HOME="$out/tmp/android-user" ANDROID_AVD_HOME="$out/runtime"
export GRADLE_USER_HOME="$out/tmp/gradle-home"
export ANDROID_HOME="$app/.toolchains/android-sdk" ANDROID_SDK_ROOT="$app/.toolchains/android-sdk"
export JAVA_HOME="$app/.toolchains/jdk-17.0.21+9/Contents/Home"
export PATH="$JAVA_HOME/bin:$ANDROID_HOME/build-tools/35.0.0:$PATH"
export JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$out/tmp -Duser.home=$out/tmp -XX:-UsePerfData"
export CARGO_NET_OFFLINE=true ANDROID_SDK_MANAGER_DISABLE_SDK_MANAGER=true
unset SSLKEYLOGFILE SSL_CERT_FILE SSL_CERT_DIR ANDROID_SERIAL ANDROID_ADB_SERVER_PORT ADB_SERVER_SOCKET
mkdir -p "$HOME"
cd "$here"
case "$action" in
  prepare)
    "$python" -E -s -B -c 'import aiohttp'
    if [[ ! -d "$GRADLE_USER_HOME" ]]; then
      cp -cR "$app/.toolchains/gradle-home" "$GRADLE_USER_HOME"
    fi
    ;;
  boot) exec "$python" -E -s -B avd.py boot ;;
  close) exec "$python" -E -s -B close.py ;;
  build)
    "$python" -E -s -B prepare.py
    bash cards/build.sh
    cd "$app"
    .toolchains/gradle-8.11.1/bin/gradle -I "$here/isolate.gradle" --project-cache-dir "$out/tmp/project-cache" \
      -Pandroid=true -PbaifanTarget=regular :cloud:assembleDebug --offline --max-workers=2 --no-daemon \
      -Dorg.gradle.jvmargs=-Xmx1536m -x :cloud:compileRust -x :cloud:prepareGallery -x :cloud:prepareBridge \
      > "$out/build.log" 2>&1
    cp "$out/build/cloud/outputs/apk/debug/cloud-debug.apk" "$out/offline.apk"
    tail -3 "$out/build.log"
    "$python" -E -s -B "$here/verify.py" apk
    ;;
  run)
    [[ $# -gt 0 ]] || set -- latency normal variants changes interrupt stop privacy
    for scene in "$@"; do
      "$python" -E -s -B offline.py "$scene"
      "$python" -E -s -B verify.py "$scene"
    done
    ;;
  overlay) exec "$python" -E -s -B offline.py overlay ;;
  archive) exec "$python" -E -s -B archive.py ;;
  verify) exec "$python" -E -s -B verify.py ;;
  *) exit 2 ;;
esac
