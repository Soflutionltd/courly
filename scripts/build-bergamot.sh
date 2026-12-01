#!/usr/bin/env bash
# Build courly-bergamot, the translator Courly ships beside its executable
# (crates/app/bergamot/courly-bergamot.cpp), for one macOS architecture.
#
# Usage: scripts/build-bergamot.sh <arm64|x86_64> <output file>
#
# The engine is Bergamot (browsermt/bergamot-translator, MPL 2.0), fetched
# once at a pinned commit under target/bergamot/. Three lines of its
# vendored code no longer build with a current Apple toolchain; they are
# changed in place, the same way each time:
#   - zlib's zutil.h took any Mac for a Classic Mac without fdopen; current
#     zlib tests MACOS alone, as done here;
#   - SentencePiece casts -1 into an enum in a constexpr, which Clang now
#     rejects; a const is the same value;
#   - Marian turns every warning into an error, so a newer compiler's new
#     warnings in third-party code stop the build; they are left warnings.
set -euo pipefail

cd "$(dirname "$0")/.."

ARCH="${1:?usage: scripts/build-bergamot.sh <arm64|x86_64> <output file>}"
OUTPUT="${2:?usage: scripts/build-bergamot.sh <arm64|x86_64> <output file>}"
COMMIT="9271618ebbdc5d21ac4dc4df9e72beb7ce644774"
ROOT="target/bergamot"
SOURCE="${ROOT}/src"
BUILD="${ROOT}/build-${ARCH}"

die() {
  echo "error: $*" >&2
  exit 1
}

case "$ARCH" in
  arm64 | x86_64) ;;
  *) die "unknown architecture $ARCH" ;;
esac
command -v cmake >/dev/null || die "cmake is missing: brew install cmake"

if [[ "$(git -C "$SOURCE" rev-parse HEAD 2>/dev/null || true)" != "$COMMIT" ]]; then
  rm -rf "$SOURCE"
  mkdir -p "$ROOT"
  git clone -q https://github.com/browsermt/bergamot-translator.git "$SOURCE"
  git -C "$SOURCE" checkout -q "$COMMIT"
  git -C "$SOURCE" submodule update -q --init --recursive --depth 1
fi

MARIAN="${SOURCE}/3rd_party/marian-dev"
perl -pi -e 's/^#if defined\(MACOS\) \|\| defined\(TARGET_OS_MAC\)$/#if defined(MACOS)/' \
  "${MARIAN}/src/3rd_party/zlib/zutil.h"
perl -pi -e 's/constexpr unicode_script::ScriptType kAnyType =/const unicode_script::ScriptType kAnyType =/' \
  "${MARIAN}/src/3rd_party/sentencepiece/src/trainer_interface.cc"
perl -pi -e 's/list\(APPEND ALL_WARNINGS -Wall; -Werror; -Wextra;/list(APPEND ALL_WARNINGS -Wall; -Wextra;/' \
  "${MARIAN}/CMakeLists.txt"

# The helper is one more program of Bergamot's own app folder.
HELPER_SOURCE="$(pwd)/crates/app/bergamot/courly-bergamot.cpp"
grep -q courly-bergamot "${SOURCE}/app/CMakeLists.txt" || cat >>"${SOURCE}/app/CMakeLists.txt" <<'CMAKE'
add_executable(courly-bergamot ${COURLY_HELPER_SOURCE})
target_link_libraries(courly-bergamot PRIVATE bergamot-translator)
CMAKE

# Marian's architecture check knows x86_64 by name but not arm64, which
# is this Mac's own: the native build is asked for no architecture.
ARCH_FLAGS=()
[[ "$ARCH" == "$(uname -m)" ]] || ARCH_FLAGS=(-DCMAKE_OSX_ARCHITECTURES="$ARCH")
# Marian compiles for the CPU it is built on unless told otherwise: the
# helper must run on every Mac of its architecture, the first Apple
# silicon and the older Intel ones included (matrix code picks faster
# instructions at run time where the CPU has them).
case "$ARCH" in
  arm64) BUILD_ARCH="armv8.5-a" ;;
  x86_64) BUILD_ARCH="x86-64-v2" ;;
esac

cmake -S "$SOURCE" -B "$BUILD" \
  -DCMAKE_BUILD_TYPE=Release \
  ${ARCH_FLAGS[@]+"${ARCH_FLAGS[@]}"} \
  -DCMAKE_OSX_DEPLOYMENT_TARGET=13.0 \
  -DBUILD_ARCH="$BUILD_ARCH" \
  -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
  -DGIT_SUBMODULE=OFF \
  -DCOMPILE_TESTS=OFF \
  -DCOMPILE_UNIT_TESTS=OFF \
  -DCOURLY_HELPER_SOURCE="$HELPER_SOURCE" >/dev/null
cmake --build "$BUILD" --target courly-bergamot -j "$(sysctl -n hw.ncpu)"

mkdir -p "$(dirname "$OUTPUT")"
cp "${BUILD}/app/courly-bergamot" "$OUTPUT"
strip -x "$OUTPUT"
lipo "$OUTPUT" -verify_arch "$ARCH" || die "courly-bergamot was not built for $ARCH"
echo "built $OUTPUT"
