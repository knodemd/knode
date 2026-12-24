#!/bin/sh
# Builds what the Swift package is made of: KnodeFFI.xcframework, the Rust library for Mac, iPhone
# and the iPhone simulator, and Sources/Knode/Knode.swift, its Swift side, written by UniFFI.
#
# Usage: ./build.sh [--mac-only]
set -eu

here="$(cd "$(dirname "$0")" && pwd -P)"
root="$(cd "$here/../.." && pwd -P)"
export MACOSX_DEPLOYMENT_TARGET=13.0 IPHONEOS_DEPLOYMENT_TARGET=16.0
mac="aarch64-apple-darwin x86_64-apple-darwin"
phone="aarch64-apple-ios aarch64-apple-ios-sim"
[ "${1:-}" = --mac-only ] && phone=""

cd "$root/core"
target_dir="${CARGO_TARGET_DIR:-$root/core/target}"
for target in $mac $phone; do
    if command -v rustup >/dev/null 2>&1; then
        rustup target add "$target"
    fi
    cargo rustc --locked --release --package knode-bindings --lib --features swift \
        --crate-type staticlib --target "$target"
done

work="$target_dir/swift-package"
rm -rf "$work"
mkdir -p "$work/mac" "$work/include/KnodeFFI" "$work/swift" "$here/Sources/Knode"
lipo -create "$target_dir/aarch64-apple-darwin/release/libknode_bindings.a" \
    "$target_dir/x86_64-apple-darwin/release/libknode_bindings.a" \
    -output "$work/mac/libknode_bindings.a"
cargo run --locked --quiet --package knode-bindings --features bindgen --bin knode-bindgen -- \
    generate --library "$target_dir/aarch64-apple-darwin/release/libknode_bindings.a" \
    --language swift --out-dir "$work/swift"
cp "$work/swift/KnodeFFI.h" "$work/include/KnodeFFI/"
cp "$work/swift/KnodeFFI.modulemap" "$work/include/KnodeFFI/module.modulemap"
cp "$work/swift/Knode.swift" "$here/Sources/Knode/"

set -- -library "$work/mac/libknode_bindings.a" -headers "$work/include"
for target in $phone; do
    set -- "$@" -library "$target_dir/$target/release/libknode_bindings.a" -headers "$work/include"
done
rm -rf "$here/KnodeFFI.xcframework"
xcodebuild -create-xcframework "$@" -output "$here/KnodeFFI.xcframework" >/dev/null
cp "$root/LICENSE" "$root/NOTICE" "$here/"
echo "Built $here/KnodeFFI.xcframework"
