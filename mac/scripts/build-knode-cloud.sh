#!/bin/sh
# Builds knode-cloud, the program the devices of a person meet at on this Mac, for the app to carry
# beside knode: one binary for Apple silicon and Intel.
#
# Usage: build-knode-cloud.sh [output file]   (default: mac/build/KnodeCloud/knode-cloud)
#
# Its source is another repository, knodemd/cloud: KNODE_CLOUD_DIR, or `cloud` next to this one.
# Without it the build goes on with a warning, and the app says that the program is missing when
# someone connects a device. Set KNODE_CLOUD_DIR=none to leave it out on purpose. With
# KNODE_CLOUD_REQUIRED=1, for releases, its absence is an error.
#
# Xcode runs it on every build, since it cannot follow the files of another repository; cargo does
# nothing when none changed. <output file>.stamp says what was built, or `none`.
set -eu

mac_dir="$(cd "$(dirname "$0")/.." && pwd -P)"
output="${1:-$mac_dir/build/KnodeCloud/knode-cloud}"
stamp="$output.stamp"
mkdir -p "$(dirname "$output")"

# Written only when it changes, so Xcode copies and signs the program again only then.
say() {
    [ -f "$stamp" ] && [ "$(cat "$stamp")" = "$1" ] || echo "$1" > "$stamp"
}

without() {
    if [ "${KNODE_CLOUD_REQUIRED:-}" = 1 ]; then
        echo "error: $1" >&2
        exit 1
    fi
    echo "warning: $1 This build of Knode goes without knode-cloud, so it cannot be where devices meet."
    rm -f "$output"
    say none
    exit 0
}

source="${KNODE_CLOUD_DIR:-$mac_dir/../../cloud}"
[ "$source" != none ] || without "KNODE_CLOUD_DIR is none."
grep -qs '^name = "knode-cloud"' "$source/Cargo.toml" || without "There is no source of knode-cloud at $source."
source="$(cd "$source" && pwd -P)"

# Xcode runs scripts without the login shell's PATH.
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo not found. Install Rust from https://rustup.rs" >&2
    exit 1
fi

cd "$source"
# A build folder of its own, apart from that repository's.
export CARGO_TARGET_DIR="$mac_dir/build/cargo-cloud"
export MACOSX_DEPLOYMENT_TARGET=26.0
targets="aarch64-apple-darwin x86_64-apple-darwin"

if command -v rustup >/dev/null 2>&1; then
    installed="$(rustup target list --installed)"
    for target in $targets; do
        echo "$installed" | grep -qx "$target" || rustup target add "$target"
    done
fi

binaries=""
for target in $targets; do
    cargo build --locked --release --bin knode-cloud --target "$target"
    binaries="$binaries $CARGO_TARGET_DIR/$target/release/knode-cloud"
done

# shellcheck disable=SC2086
lipo -create $binaries -output "$output.tmp"
mv -f "$output.tmp" "$output"
say "$(shasum -a 256 "$output" | cut -d ' ' -f 1)"

echo "Built $output"
