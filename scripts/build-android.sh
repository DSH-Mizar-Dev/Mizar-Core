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
if [ -z "$out" ] || [[ "$out" == -* ]]; then
    echo "build-android: invalid output path: $out" >&2
    exit 1
fi
mkdir -p "$out"
out="$(cd "$out" && pwd -P)"
case "$out" in
    /|/tmp|/private/tmp|/var/tmp|/private/var/tmp|"$HOME"|"$root")
        echo "build-android: refusing unsafe output directory: $out" >&2
        exit 1
        ;;
esac

temp_target=""
if [ -z "${CARGO_TARGET_DIR:-}" ]; then
    temp_target="$(mktemp -d "${TMPDIR:-/tmp}/mizar-android.XXXXXX")"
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
ndk="${ANDROID_NDK_HOME:-$HOME/Library/Android/sdk/ndk/29.0.14206865}"
if [ ! -d "$ndk" ]; then
    echo "build-android: NDK not found at $ndk" >&2
    exit 1
fi
readelf="$(find "$ndk/toolchains/llvm/prebuilt" \( -type f -o -type l \) -name llvm-readelf -print -quit 2>/dev/null || true)"
if [ -z "$readelf" ] || [ ! -x "$readelf" ]; then
    echo "build-android: llvm-readelf not found under $ndk/toolchains/llvm/prebuilt" >&2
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

for so in "$out/jniLibs"/*/libmizar_ffi.so; do
    found_load=0
    while read -r align; do
        found_load=1
        if [ "$align" != "0x4000" ]; then
            echo "build-android: $(basename "$(dirname "$so")") LOAD aligned $align" >&2
            exit 1
        fi
    done < <("$readelf" -lW "$so" | awk '$1 == "LOAD" { print $NF }')
    if [ "$found_load" = "0" ]; then
        echo "build-android: $(basename "$(dirname "$so")") has no PT_LOAD segment" >&2
        exit 1
    fi
done

{
    printf 'source %s\n' "$(source_stamp)"
    printf 'commit %s\n' "$(git rev-parse HEAD)"
} >"$out/stamp.txt"
echo "wrote $out/jniLibs"
echo "wrote $out/bindings/kotlin"
echo "wrote $out/stamp.txt"
