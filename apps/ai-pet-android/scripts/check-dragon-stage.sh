#!/bin/sh
# Exercise the motion controller on the host, offline, with a manually driven animator.
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
main="$root/cloud/src/main"
src="$main/java/com/keepwork/mobile"
test="$root/scripts/dragon-assets"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
# Only Android imports are omitted. Their test doubles live in the same package.
sed '/^import android\./d' "$src/PetMotionController.java" > "$out/PetMotionController.java"
"$jdk/bin/javac" --release 8 -encoding UTF-8 -Xlint:all,-auxiliaryclass -Werror -d "$out" \
    "$src/PetState.java" "$out/PetMotionController.java" "$test/DragonStageTest.java"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.DragonStageTest
