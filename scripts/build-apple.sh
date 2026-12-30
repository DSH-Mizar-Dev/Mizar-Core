#!/bin/bash
# Build MizarCore.xcframework and the Swift bindings.
# Live Activity extensions must not link the result.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="${1:-"$root/artifacts/apple"}"
target_dir="${CARGO_TARGET_DIR:-/tmp/mizar-apple}"
cd "$root"

cargo build -p mizar-ffi --release --target-dir "$target_dir"
cargo build -p mizar-ffi --features bindgen --bin uniffi-bindgen --release --target-dir "$target_dir"

bindings="$out/bindings"
headers="$out/headers"
rm -rf "$bindings" "$headers" "$out/MizarCore.xcframework"
mkdir -p "$bindings" "$headers"

"$target_dir/release/uniffi-bindgen" generate \
    --library \
    --language swift \
    --out-dir "$bindings" \
    --no-format \
    "$target_dir/release/libmizar_ffi.dylib"

cp "$bindings/"*.h "$headers/"
modulemap="$(find "$bindings" -name '*.modulemap' -print -quit)"
cp "$modulemap" "$headers/module.modulemap"

for triple in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios; do
    cargo build -p mizar-ffi --release --target "$triple" --target-dir "$target_dir"
done

mkdir -p "$out/sim"
lipo -create \
    "$target_dir/aarch64-apple-ios-sim/release/libmizar_ffi.a" \
    "$target_dir/x86_64-apple-ios/release/libmizar_ffi.a" \
    -output "$out/sim/libmizar_ffi.a"

xcodebuild -create-xcframework \
    -library "$target_dir/aarch64-apple-ios/release/libmizar_ffi.a" -headers "$headers" \
    -library "$out/sim/libmizar_ffi.a" -headers "$headers" \
    -output "$out/MizarCore.xcframework"

echo "wrote $out/MizarCore.xcframework"
echo "wrote $bindings"
