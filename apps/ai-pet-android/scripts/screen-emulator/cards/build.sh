#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
out=${BAIFAN_TEST_OUT:?}
tmp=$(mktemp -d "$out/tmp/cards.XXXXXXXX")
platform="$ANDROID_HOME/platforms/android-35/android.jar"
mkdir "$tmp/classes"
javac -encoding UTF-8 -proc:none --release 8 -classpath "$platform" -d "$tmp/classes" CardsActivity.java
d8 --min-api 26 --lib "$platform" --output "$tmp" "$tmp"/classes/com/baifan/lab/cards/*.class
aapt2 link -I "$platform" --manifest AndroidManifest.xml -o "$tmp/raw.apk"
(cd "$tmp" && zip -q raw.apk classes.dex && zipalign -f 4 raw.apk aligned.apk)
apksigner sign --ks "$out/tmp/debug.keystore" --ks-pass pass:android --out "$out/cards.apk" "$tmp/aligned.apk"
