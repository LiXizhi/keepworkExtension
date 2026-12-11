#!/bin/bash
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
crate="$SRCROOT/../aichat-rust/src-tauri"
work="$TARGET_TEMP_DIR/mobile-core"
mkdir -p "$work"
libs=()
for arch in $ARCHS; do
    case "$PLATFORM_NAME/$arch" in
        iphoneos/arm64) triple=aarch64-apple-ios ;;
        iphonesimulator/arm64) triple=aarch64-apple-ios-sim ;;
        iphonesimulator/x86_64) triple=x86_64-apple-ios ;;
        *) echo "Unsupported mobile target $PLATFORM_NAME/$arch" >&2; exit 1 ;;
    esac
    cargo build --lib --locked --release --manifest-path "$crate/Cargo.toml" --target-dir "$work/cargo" --target "$triple"
    libs+=("$work/cargo/$triple/release/libaichat_rust_lib.a")
done
xcrun lipo -create "${libs[@]}" -output "$work/libaichat_rust_lib.a"
