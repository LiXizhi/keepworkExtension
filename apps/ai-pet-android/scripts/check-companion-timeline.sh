#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
"$jdk/bin/javac" -encoding UTF-8 -d "$out" \
    "$root/cloud/src/main/java/com/keepwork/mobile/ConversationTimeline.java" \
    "$root/cloud/src/test/java/com/keepwork/mobile/ConversationTimelineTest.java"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.ConversationTimelineTest
