#!/bin/sh
# Build the player for browsers into target/web, for `gearbox web serve`.
#
# Threads need Rust's own library built for them, which only the nightly compiler does:
#   rustup toolchain install nightly-2026-11-03 --component rust-src --target wasm32-unknown-unknown
#   cargo install wasm-bindgen-cli --version 0.2.129
set -eu
cd "$(dirname "$0")/../../.."

MOST_MEMORY=4294967296
exports='__wasm_init_tls __tls_size __tls_align __tls_base __heap_base'
flags='-C target-feature=+atomics,+bulk-memory,+simd128 -C link-arg=--shared-memory -C link-arg=--import-memory'
flags="$flags -C link-arg=--max-memory=$MOST_MEMORY"
for name in $exports; do flags="$flags -C link-arg=--export=$name"; done

# The windows of plugins are drawn by a library in C++, which needs clang and declarations of C's functions.
export CC_wasm32_unknown_unknown=clang CXX_wasm32_unknown_unknown=clang++ AR_wasm32_unknown_unknown=llvm-ar
export CFLAGS_wasm32_unknown_unknown="-matomics -mbulk-memory"
export CXXFLAGS_wasm32_unknown_unknown="$CFLAGS_wasm32_unknown_unknown -isystem $PWD/packages/browser-c/include \
    -fno-threadsafe-statics -fno-c++-static-destructors -DIMGUI_DISABLE_FILE_FUNCTIONS"
# There is no library of C++ to link, and none is needed.
export CXXSTDLIB_wasm32_unknown_unknown=

RUSTFLAGS="$flags" cargo +nightly-2026-11-03 build --release -Z build-std=std,panic_abort \
    --target wasm32-unknown-unknown --target-dir "${CARGO_TARGET_DIR:-target}" -p gearbox-player
wasm-bindgen --target web --no-typescript --out-dir target/web \
    "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/gearbox-player.wasm"
cp apps/player/web/index.html apps/player/web/*.js target/web/
