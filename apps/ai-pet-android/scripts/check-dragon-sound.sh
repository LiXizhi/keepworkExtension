#!/bin/sh
# Run the production playback policy on a manual main looper, offline.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
src="$root/cloud/src/main/java/com/keepwork/mobile"
test="$root/scripts/dragon-assets"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
# Keep the player implementation intact and resolve Android types to the local test doubles.
for name in DragonLive DragonSound DragonPlayback; do
    sed '/^import android\./d' "$src/$name.java" > "$out/$name.java"
done
"$jdk/bin/javac" --release 8 -encoding UTF-8 -Xlint:all,-auxiliaryclass -Werror -d "$out" \
    "$out/DragonSound.java" "$out/DragonLive.java" "$src/VoiceArbiter.java" "$src/DragonCuePolicy.java" \
    "$src/PetState.java" "$src/MotionPack.java" "$src/DragonMotion.java" "$src/ConversationTimeline.java" "$out/DragonPlayback.java" \
    "$test/DragonSoundTest.java" "$test/DragonLiveTest.java" "$test/DragonPlaybackTest.java"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.DragonSoundTest
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.DragonLiveTest "$root/cloud/src/main/assets/dragon-catalog.tsv"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.DragonPlaybackTest "$root/cloud/src/main/assets" "$test/pack.tsv"
