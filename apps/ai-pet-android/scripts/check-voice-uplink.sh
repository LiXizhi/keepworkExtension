#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -encoding UTF-8 -d "$out" \
    "$root/cloud/src/main/java/com/keepwork/mobile/PlaybackBuffer.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/PlaybackBufferTest.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/SpeakerBoost.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/SpeakerBoostTest.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/VoiceAudio.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/VoiceSessionLimits.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/VoiceSessionLimitsTest.java" \
    "$root/cloud/src/main/java/com/keepwork/mobile/VoiceUplink.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/VoiceUplinkTest.java"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.VoiceUplinkTest
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.VoiceSessionLimitsTest
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.SpeakerBoostTest
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.PlaybackBufferTest
