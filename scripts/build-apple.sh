#!/bin/bash
# Build MizarCore.xcframework and the Swift bindings.
# Live Activity extensions must not link the result.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

source_stamp() {
    git ls-files -z -- '*.rs' 'Cargo.toml' 'Cargo.lock' \
        | sort -z \
        | xargs -0 shasum -a 256 \
        | shasum -a 256 \
        | awk '{print $1}'
}

if [ "${1:-}" = "--stamp" ]; then
    source_stamp
    exit 0
fi

out="${1:-"$root/artifacts/apple"}"
target_dir="${CARGO_TARGET_DIR:-/tmp/mizar-apple}"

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

for triple in aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-apple-darwin x86_64-apple-darwin; do
    cargo build -p mizar-ffi --release --target "$triple" --target-dir "$target_dir"
done

mkdir -p "$out/sim" "$out/macos"
lipo -create \
    "$target_dir/aarch64-apple-ios-sim/release/libmizar_ffi.a" \
    "$target_dir/x86_64-apple-ios/release/libmizar_ffi.a" \
    -output "$out/sim/libmizar_ffi.a"
lipo -create \
    "$target_dir/aarch64-apple-darwin/release/libmizar_ffi.a" \
    "$target_dir/x86_64-apple-darwin/release/libmizar_ffi.a" \
    -output "$out/macos/libmizar_ffi.a"

xcodebuild -create-xcframework \
    -library "$target_dir/aarch64-apple-ios/release/libmizar_ffi.a" -headers "$headers" \
    -library "$out/sim/libmizar_ffi.a" -headers "$headers" \
    -library "$out/macos/libmizar_ffi.a" -headers "$headers" \
    -output "$out/MizarCore.xcframework"

{
    printf 'source %s\n' "$(source_stamp)"
    printf 'commit %s\n' "$(git rev-parse HEAD)"
} >"$out/stamp.txt"

echo "wrote $out/MizarCore.xcframework"
echo "wrote $bindings"
echo "wrote $out/stamp.txt"
