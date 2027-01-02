#!/bin/bash
# Build MizarCore.xcframework and the Swift bindings.
# Live Activity extensions must not link the result.
#
#   scripts/build-apple.sh [out]        full five-slice release build (committed)
#   scripts/build-apple.sh --dev [out]  fast local build: Apple Silicon host +
#                                       iOS simulator only, debug profile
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

dev=0
if [ "${1:-}" = "--dev" ]; then
    dev=1
    shift
fi
if [ "$dev" = "1" ]; then
    out="${1:-"$root/artifacts/apple-dev"}"
    default_target_label="apple-dev"
    profile="dev"
    profile_dir="debug"
    release_arg=""
    triples=(aarch64-apple-darwin aarch64-apple-ios-sim)
else
    out="${1:-"$root/artifacts/apple"}"
    default_target_label="apple"
    profile="release"
    profile_dir="release"
    release_arg="--release"
    triples=(aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-apple-darwin x86_64-apple-darwin)
fi

if [ -z "$out" ] || [[ "$out" == -* ]]; then
    echo "build-apple: invalid output path: $out" >&2
    exit 1
fi
mkdir -p "$out"
out="$(cd "$out" && pwd -P)"
case "$out" in
    /|/tmp|/private/tmp|/var/tmp|/private/var/tmp|"$HOME"|"$root")
        echo "build-apple: refusing unsafe output directory: $out" >&2
        exit 1
        ;;
esac

temp_target=""
if [ -z "${CARGO_TARGET_DIR:-}" ]; then
    temp_target="$(mktemp -d "${TMPDIR:-/tmp}/mizar-${default_target_label}.XXXXXX")"
    target_dir="$temp_target"
    cleanup_target() {
        if [ -n "$temp_target" ] && [ -d "$temp_target" ]; then
            rm -rf "$temp_target"
        fi
    }
    trap cleanup_target EXIT
else
    target_dir="$CARGO_TARGET_DIR"
fi

cargo build -p mizar-ffi $release_arg --target-dir "$target_dir"
cargo build -p mizar-ffi --features bindgen --bin uniffi-bindgen $release_arg --target-dir "$target_dir"

bindings="$out/bindings"
headers="$out/headers"
rm -rf "$bindings" "$headers" "$out/MizarCore.xcframework"
mkdir -p "$bindings" "$headers"

"$target_dir/$profile_dir/uniffi-bindgen" generate \
    --library \
    --language swift \
    --out-dir "$bindings" \
    --no-format \
    "$target_dir/$profile_dir/libmizar_ffi.dylib"

cp "$bindings/"*.h "$headers/"
modulemap="$(find "$bindings" -name '*.modulemap' -print -quit)"
cp "$modulemap" "$headers/module.modulemap"

for triple in "${triples[@]}"; do
    cargo build -p mizar-ffi $release_arg --target "$triple" --target-dir "$target_dir"
done

if [ "$dev" = "1" ]; then
    xcodebuild -create-xcframework \
        -library "$target_dir/aarch64-apple-ios-sim/debug/libmizar_ffi.a" -headers "$headers" \
        -library "$target_dir/aarch64-apple-darwin/debug/libmizar_ffi.a" -headers "$headers" \
        -output "$out/MizarCore.xcframework"
else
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
fi

{
    printf 'source %s\n' "$(source_stamp)"
    printf 'commit %s\n' "$(git rev-parse HEAD)"
} >"$out/stamp.txt"

echo "wrote $out/MizarCore.xcframework ($profile: ${triples[*]})"
echo "wrote $bindings"
echo "wrote $out/stamp.txt"
