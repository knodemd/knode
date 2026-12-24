#!/bin/sh
# Builds the Knode core for iPhone and iPad: KnodeCore.xcframework (the Rust static library for
# devices and for the simulator on Apple silicon) and KnodeCore.swift (its Swift bindings, generated
# with UniFFI). It is knode-ffi without its `desktop` feature (no agents, no capture, no folders) and
# with `meaning`: the app searches by meaning itself.
#
# Usage: build-xcframework.sh [output folder]   (default: ios/build/KnodeCore)
#
# Xcode runs it before building the KnodeCore target; it also runs on its own. Everything it writes
# is generated, so the output folder is never committed. cargo decides what is out of date: a run
# with nothing to do takes a second and leaves the files untouched.
set -eu

# Xcode exports the iOS SDK and puts its own compilers first in the PATH, which breaks what cargo
# compiles for the Mac on the way (build scripts, macros): start again with a clean environment.
if [ -z "${KNODE_CLEAN_ENV:-}" ]; then
    exec env -i KNODE_CLEAN_ENV=1 HOME="$HOME" USER="${USER:-}" TMPDIR="${TMPDIR:-/tmp}" \
        PATH="${CARGO_HOME:-$HOME/.cargo}/bin:/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/opt/homebrew/opt/rustup/bin:/usr/local/bin" \
        ${CARGO_HOME:+CARGO_HOME="$CARGO_HOME"} ${RUSTUP_HOME:+RUSTUP_HOME="$RUSTUP_HOME"} \
        ${DEVELOPER_DIR:+DEVELOPER_DIR="$DEVELOPER_DIR"} ${CARGO_BUILD_JOBS:+CARGO_BUILD_JOBS="$CARGO_BUILD_JOBS"} \
        "$0" "$@"
fi

ios_dir="$(cd "$(dirname "$0")/.." && pwd -P)"
core_dir="$(cd "$ios_dir/../core" && pwd -P)"
out_dir="${1:-$ios_dir/build/KnodeCore}"

if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo not found. Install Rust from https://rustup.rs" >&2
    exit 1
fi

# A build folder of its own, so the settings Xcode exports never invalidate core/target.
export CARGO_TARGET_DIR="$ios_dir/build/cargo"
export IPHONEOS_DEPLOYMENT_TARGET=26.0
device=aarch64-apple-ios
simulator=aarch64-apple-ios-sim

if command -v rustup >/dev/null 2>&1; then
    installed="$(rustup target list --installed)"
    for target in $device $simulator; do
        if ! echo "$installed" | grep -qx "$target"; then
            echo "Adding the Rust target $target"
            rustup target add "$target"
        fi
    done
fi

cd "$core_dir"
for target in $device $simulator; do
    cargo build --locked --release --package knode-ffi --lib --no-default-features --features meaning --target "$target"
done

device_lib="$CARGO_TARGET_DIR/$device/release/libknode_ffi.a"
simulator_lib="$CARGO_TARGET_DIR/$simulator/release/libknode_ffi.a"
framework="$out_dir/KnodeCore.xcframework"
if [ -f "$out_dir/KnodeCore.swift" ] \
    && cmp -s "$device_lib" "$framework/ios-arm64/libknode_ffi.a" \
    && cmp -s "$simulator_lib" "$framework/ios-arm64-simulator/libknode_ffi.a"; then
    echo "KnodeCore is up to date"
    exit 0
fi

work="$CARGO_TARGET_DIR/xcframework"
rm -rf "$work"
mkdir -p "$work/include/KnodeCoreFFI" "$work/swift"

# The bindings are read from the library itself, so they name only what the iPhone build has. The
# generator runs on the Mac.
cargo run --locked --quiet --package knode-ffi --no-default-features --features bindgen --bin uniffi-bindgen -- \
    generate --library "$device_lib" --language swift --out-dir "$work/swift"

# In a folder of its own, so its module map never meets another framework's.
cp "$work/swift/KnodeCoreFFI.h" "$work/include/KnodeCoreFFI/"
cp "$work/swift/KnodeCoreFFI.modulemap" "$work/include/KnodeCoreFFI/module.modulemap"

rm -rf "$framework"
mkdir -p "$out_dir"
xcodebuild -create-xcframework \
    -library "$device_lib" -headers "$work/include" \
    -library "$simulator_lib" -headers "$work/include" \
    -output "$framework" >/dev/null
cp "$work/swift/KnodeCore.swift" "$out_dir/KnodeCore.swift"

echo "Built $framework and KnodeCore.swift"
