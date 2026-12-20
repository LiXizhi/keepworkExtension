#!/bin/bash
# Compile the temporary single-app control. No device or network access.
set -euo pipefail
umask 077
here=$(cd "$(dirname "$0")" && pwd)
app=$(cd "$here/../../.." && pwd)
tool="$app/.toolchains"
export JAVA_HOME="$tool/jdk-17.0.21+9/Contents/Home"
export PATH="$JAVA_HOME/bin:$tool/android-sdk/build-tools/35.0.0:$PATH"
platform="$tool/android-sdk/platforms/android-35/android.jar"
classes=${QA_CLASSES:-"$app/cloud/build/intermediates/javac/debug/compileDebugJavaWithJavac/classes"}
test -f "$classes/com/keepwork/mobile/PersonalVoice.class" || { echo "Need compiled cloud classes" >&2; exit 1; }
target=${1:?usage: bash build.sh --compile-only|TARGET_APK OUTPUT_DIR}
out=${2:?need output directory}
mkdir -p "$out"
out=$(cd "$out" && pwd)
if [[ "$target" != "--compile-only" ]]; then
    test -r "$target" || { echo "Missing final test APK" >&2; exit 1; }
    aapt2 dump badging "$target" | sed -n '1p' | grep -E "name='com[.]baifan[.]mobile[.]v5qa' versionCode='101' versionName='0[.]2[.]294'"
fi
tmp=$(mktemp -d "$out/build.XXXXXX")
export HOME="$tmp" TMPDIR="$tmp" JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$tmp -Duser.home=$tmp -XX:-UsePerfData"
mkdir "$tmp/classes"
javac -encoding UTF-8 -proc:none -source 8 -target 8 -classpath "$platform:$classes" -d "$tmp/classes" "$here/Cards.java" "$here/MicCheck.java"
d8 --min-api 26 --lib "$platform" --classpath "$classes" --output "$tmp" "$tmp"/classes/com/*/*/*.class
aapt2 link -I "$platform" --manifest "$here/AndroidManifest.xml" -o "$tmp/raw.apk"
(cd "$tmp" && zip -q raw.apk classes.dex && zipalign -f 4 raw.apk aligned.apk)
if [[ "$target" == "--compile-only" ]]; then
    echo "Compiled and aligned only. Rebuild after the signed target APK is available."
    exit 0
fi
apksigner sign --ks "$tool/dev-debug.keystore" --ks-pass pass:android --out "$tmp/cards.apk" "$tmp/aligned.apk"
digest() { apksigner verify --print-certs "$1" | grep 'certificate SHA-256'; }
cards_cert=$(digest "$tmp/cards.apk")
target_cert=$(digest "$target")
[ -n "$cards_cert" ] && [ "$cards_cert" = "$target_cert" ] || { echo "Signer mismatch"; exit 1; }
cp "$tmp/cards.apk" "$out/cards.apk"
(cd "$out" && shasum -a 256 cards.apk > cards.sha256)
shasum -a 256 "$target" | cut -d' ' -f1 > "$out/target.sha256"
cat "$out/cards.sha256"
