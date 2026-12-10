#!/bin/sh
set -eu
root=$(CDPATH= cd -- "$(dirname "$0")/.." && pwd)
ndk=${ANDROID_NDK_HOME:-"$ANDROID_HOME/ndk/27.2.12479018"}
out="$1/arm64-v8a"
set -- "$ndk"/toolchains/llvm/prebuilt/*/bin
bin=$1
cc="$bin/aarch64-linux-android26-clang"
test -x "$cc" || { echo "Install Android NDK 27.2.12479018 or set ANDROID_NDK_HOME" >&2; exit 1; }
mkdir -p "$out"
build="$root/cloud/build/rust"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$cc"
export CC_aarch64_linux_android="$cc"
export AR_aarch64_linux_android="$bin/llvm-ar"
cargo build --locked --release --lib --manifest-path "$root/../aichat-rust/src-tauri/Cargo.toml" --target aarch64-linux-android --target-dir "$build"
"$cc" -fPIC -shared -Oz -Wl,-z,max-page-size=16384 -Wl,--gc-sections -Wl,--exclude-libs,ALL -Wl,--no-undefined -Wl,-soname,libkeepwork_mobile.so \
  "$root/cloud/src/main/c/bridge.c" "$build/aarch64-linux-android/release/libaichat_rust_lib.a" -ldl -llog -lm -o "$out/libkeepwork_mobile.so"
"$bin/llvm-strip" --strip-unneeded "$out/libkeepwork_mobile.so"
