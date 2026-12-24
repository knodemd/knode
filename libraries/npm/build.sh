#!/bin/sh
# Builds knode.wasm, the Rust library of this package, and copies what the package needs beside it.
#
# Usage: WASI_SDK_PATH=/path/to/wasi-sdk ./build.sh
#
# SQLite is C, so it needs the C compiler and library of wasi-sdk:
# https://github.com/WebAssembly/wasi-sdk/releases
set -eu

here="$(cd "$(dirname "$0")" && pwd -P)"
root="$(cd "$here/../.." && pwd -P)"
if [ ! -x "${WASI_SDK_PATH:-}/bin/clang" ]; then
    echo "error: set WASI_SDK_PATH to a wasi-sdk folder" >&2
    exit 1
fi
if command -v rustup >/dev/null 2>&1; then
    rustup target add wasm32-wasip1
fi

sysroot="$WASI_SDK_PATH/share/wasi-sysroot"
export CC_wasm32_wasip1="$WASI_SDK_PATH/bin/clang"
export AR_wasm32_wasip1="$WASI_SDK_PATH/bin/llvm-ar"
export CFLAGS_wasm32_wasip1="--sysroot=$sysroot"
# There is no folder for temporary files: SQLite keeps them in memory.
export LIBSQLITE3_FLAGS="-DSQLITE_TEMP_STORE=3"
libraries="-L native=$sysroot/lib/wasm32-wasip1"
for library in mman getpid signal process-clocks; do
    libraries="$libraries -l static=wasi-emulated-$library"
done
export CARGO_TARGET_WASM32_WASIP1_RUSTFLAGS="$libraries -C strip=symbols"

cd "$root/core"
cargo rustc --locked --release --package knode-bindings --lib --crate-type cdylib \
    --target wasm32-wasip1
target="${CARGO_TARGET_DIR:-$root/core/target}"
cp "$target/wasm32-wasip1/release/knode_bindings.wasm" "$here/knode.wasm"
cp "$root/LICENSE" "$root/NOTICE" "$here/"
echo "$here/knode.wasm: $(wc -c < "$here/knode.wasm") bytes"
