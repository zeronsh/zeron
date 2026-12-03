#!/bin/bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="${1:-$ROOT/target/android-core}"
mkdir -p "$OUT/kotlin" "$OUT/jniLibs"
cd "$ROOT"

LIB=""
if command -v cargo-ndk >/dev/null && [[ -n "${ANDROID_NDK_HOME:-}" ]]; then
  ABIS=()
  for abi in ${ZERON_ANDROID_ABIS:-arm64-v8a x86_64}; do ABIS+=(-t "$abi"); done
  PROFILE="${ZERON_ANDROID_PROFILE:-mobile}"
  LUAU=()
  if [[ "$PROFILE" == "mobile-dist" ]]; then LUAU=(LUAU_CXXFLAGS=-DNDEBUG); fi
  env ${LUAU[@]+"${LUAU[@]}"} cargo ndk "${ABIS[@]}" --link-libcxx-shared -o "$OUT/jniLibs" \
    build --locked -p zeron-mobile --lib --profile "$PROFILE"
  echo "jniLibs: $OUT/jniLibs"
  if [[ "$PROFILE" == "mobile-dist" ]]; then
    for abi in ${ZERON_ANDROID_ABIS:-arm64-v8a x86_64}; do
      so="$OUT/jniLibs/$abi/libzeron_mobile.so"
      [[ -f "$so" ]] || { echo "error: no $so after the build" >&2; exit 1; }
      if LC_ALL=C grep -aqE 'VM[\\/]src[\\/]l[a-z]+\.cpp' "$so"; then
        echo "error: $so was built with Luau's asserts: build it with LUAU_CXXFLAGS=-DNDEBUG" >&2
        exit 1
      fi
    done
  fi
  first="$(set -- ${ZERON_ANDROID_ABIS:-arm64-v8a x86_64}; echo "$1")"
  LIB="$OUT/jniLibs/$first/libzeron_mobile.so"
else
  echo "note: cargo-ndk / ANDROID_NDK_HOME not found — skipped the .so build"
  cargo build --locked -p zeron-mobile --lib --profile mobile
  LIB="$ROOT/target/mobile/libzeron_mobile.$([[ "$(uname)" == Darwin ]] && echo dylib || echo so)"
fi

cargo build --locked -p zeron-mobile-bindgen --profile mobile
"$ROOT/target/mobile/uniffi-bindgen" generate --library "$LIB" --language kotlin \
  --no-format --out-dir "$OUT/kotlin"
echo "kotlin bindings: $OUT/kotlin"
