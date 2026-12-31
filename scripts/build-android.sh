#!/bin/bash
# Build the Android JNI libraries and Kotlin bindings for Mizar-Core.
# Output is committed by the Android shell; a lone checkout needs no Rust.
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

out="${1:-"$root/artifacts/android"}"
target_dir="${CARGO_TARGET_DIR:-/tmp/mizar-android}"
ndk="${ANDROID_NDK_HOME:-$HOME/Library/Android/sdk/ndk/29.0.14206865}"
if [ ! -d "$ndk" ]; then
    echo "build-android: NDK not found at $ndk" >&2
    exit 1
fi
export ANDROID_NDK_HOME="$ndk"
export RUSTFLAGS="${RUSTFLAGS:-} -C link-arg=-Wl,-z,max-page-size=16384"

rm -rf "$out/jniLibs" "$out/bindings" "$out/stamp.txt"
mkdir -p "$out/jniLibs" "$out/bindings"

cargo ndk -t arm64-v8a -t x86_64 -P 26 \
    -o "$out/jniLibs" \
    build --release -p mizar-ffi --target-dir "$target_dir"

unset RUSTFLAGS
cargo build -p mizar-ffi --features bindgen --bin uniffi-bindgen --release --target-dir "$target_dir"
"$target_dir/release/uniffi-bindgen" generate \
    --library "$out/jniLibs/arm64-v8a/libmizar_ffi.so" \
    --language kotlin \
    --out-dir "$out/bindings/kotlin" \
    --no-format

readelf="$(find "$ndk/toolchains/llvm/prebuilt" -name llvm-readelf -print -quit | head -1 | head -1)"
if [ -n "$readelf" ]; then
    for so in "$out/jniLibs"/*/libmizar_ffi.so; do
        while read -r align; do
            if [ "$align" != "0x4000" ]; then
                echo "build-android: $(basename "$(dirname "$so")") LOAD aligned $align" >&2
                exit 1
            fi
        done < <("$readelf" -lW "$so" | awk '$1 == "LOAD" { print $NF }')
    done
fi

{
    printf 'source %s\n' "$(source_stamp)"
    printf 'commit %s\n' "$(git rev-parse HEAD)"
} >"$out/stamp.txt"
echo "wrote $out/jniLibs"
echo "wrote $out/bindings/kotlin"
echo "wrote $out/stamp.txt"
