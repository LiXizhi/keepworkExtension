#!/bin/sh
# Run after scripts/build-cloud.sh. These tests use the app's actual compiled classes.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
sdk="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$root/.toolchains/android-sdk}}"
compiled="$root/cloud/build/intermediates/javac/debug/compileDebugJavaWithJavac/classes"
classpath="$compiled:$sdk/platforms/android-35/android.jar"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -encoding UTF-8 -classpath "$classpath" -d "$out" \
    "$root/cloud/src/test/java/com/keepwork/mobile/CompanionSessionTest.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/DragonVoiceTest.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/TaskReplySpeechTest.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/RealtimePCMStreamTest.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/PhoneScreenFramesTest.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/InlineAutoSendTest.java"
"$jdk/bin/java" -cp "$out:$classpath" com.keepwork.mobile.CompanionSessionTest
"$jdk/bin/java" -cp "$out:$classpath" com.keepwork.mobile.DragonVoiceTest
"$jdk/bin/java" -cp "$out:$classpath" com.keepwork.mobile.TaskReplySpeechTest
"$jdk/bin/java" -cp "$out:$classpath" com.keepwork.mobile.InlineAutoSendTest
"$jdk/bin/java" -cp "$out:$classpath" com.keepwork.mobile.RealtimePCMStreamTest
"$jdk/bin/java" -cp "$out:$classpath" com.keepwork.mobile.PhoneScreenFramesTest
