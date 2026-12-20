#!/bin/sh
# Standalone and offline. In a staging tree set JAVA_HOME to the app-local JDK.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
src="$root/cloud/src/main/java/com/keepwork/mobile"
test="$root/cloud/src/test/java/com/keepwork/mobile"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" --release 8 -encoding UTF-8 -Xlint:all -Werror -d "$out" \
    "$src/V5OverlayLayout.java" "$src/V5Toolbar.java" "$src/V5PetGesture.java" "$src/V5VoiceAdmission.java" \
    "$test/V5OverlayLayoutTest.java" "$test/V5InteractionTest.java" "$test/V5VoiceAdmissionTest.java"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.V5InteractionTest
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.V5OverlayLayoutTest
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.V5VoiceAdmissionTest
