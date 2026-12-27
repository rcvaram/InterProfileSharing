#!/usr/bin/env bash
set -euo pipefail

# Builds the Rust + Slint aarch64 shared library (`libips_slint_ui.so`) with 16 KB ELF page
# alignment (NDK r28+) and packages the GrapheneOS Release 1 APK (`digital.ventral.ips.rust`).

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"

NDK_VERSION="${NDK_VERSION:-30.0.16248370}"
export ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-$ANDROID_HOME/ndk/$NDK_VERSION}"

if [ ! -d "$ANDROID_NDK_ROOT" ]; then
    echo "ERROR: Android NDK not found at $ANDROID_NDK_ROOT" >&2
    exit 1
fi

TOOLCHAIN="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/linux-x86_64"
export CC_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android34-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android34-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN/bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN/bin/aarch64-linux-android34-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"

echo "=== [1/3] Cross-compiling libips_slint_ui.so (aarch64-linux-android, release --locked) ==="
(
    cd "$REPO_ROOT/rust"
    cargo build --release --locked -p ips-slint-ui --lib --target aarch64-linux-android
)

JNI_DIR="$REPO_ROOT/android-rust/rust-app/src/main/jniLibs/arm64-v8a"
mkdir -p "$JNI_DIR"
cp "$REPO_ROOT/rust/target/aarch64-linux-android/release/libips_slint_ui.so" "$JNI_DIR/libips_slint_ui.so"
"$TOOLCHAIN/bin/llvm-strip" --strip-unneeded "$JNI_DIR/libips_slint_ui.so"
UNDEF_STL="$("$TOOLCHAIN/bin/llvm-nm" -u -D "$JNI_DIR/libips_slint_ui.so" | grep '_ZNSt6' || true)"
if [ -n "$UNDEF_STL" ]; then
    echo "ERROR: Unresolved C++ STL symbols in libips_slint_ui.so:" >&2
    echo "$UNDEF_STL" >&2
    exit 1
fi
READELF_PHDRS="$("$TOOLCHAIN/bin/llvm-readelf" -l "$JNI_DIR/libips_slint_ui.so")"
if ! printf '%s\n' "$READELF_PHDRS" | grep -E 'LOAD.*0x(4000|10000)' >/dev/null; then
    echo "ERROR: libips_slint_ui.so is missing >=16 KB (0x4000) ELF page alignment" >&2
    exit 1
fi
ls -lh "$JNI_DIR/libips_slint_ui.so"

echo "=== [2/3] Packaging Android APK (digital.ventral.ips.rust) ==="
BUILD_TYPE="${1:-Debug}"
"$REPO_ROOT/gradlew" --no-daemon --console=plain -p "$REPO_ROOT/android-rust" ":rust-app:assemble${BUILD_TYPE}"

echo "=== [3/3] Done ==="
find "$REPO_ROOT/android-rust/rust-app/build/outputs/apk" -name "*.apk" -exec ls -lh {} +
