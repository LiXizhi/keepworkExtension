#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
jdk="${JAVA_HOME:-$root/.toolchains/jdk-17.0.21+9/Contents/Home}"
main="$root/cloud/src/main"
src="$main/java/com/keepwork/mobile"
test="$root/cloud/src/test/java/com/keepwork/mobile"
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
python3 "$root/scripts/dragon-assets/build.py" --verify
python3 "$root/scripts/dragon-assets/build.py" --fish --verify
"$jdk/bin/javac" --release 8 -encoding UTF-8 -Xlint:all -Werror -d "$out" \
  "$src/PetState.java" "$src/MotionPack.java" "$src/DragonMotion.java" "$test/DragonMotionTest.java"
"$jdk/bin/java" -cp "$out" com.keepwork.mobile.DragonMotionTest "$main/assets"
