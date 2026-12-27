#!/usr/bin/env bash
set -euo pipefail

# Pure-Rust Android APK builder (`android:hasCode="false"`, zero Kotlin/Java, zero `.dex` bytecode).
# Cross-compiles `libips_slint_ui.so` with 16 KB ELF page alignment (NDK r30) and packages
# `digital.ventral.ips.rust` directly with Android SDK `aapt2`, `zipalign -P 16`, and `apksigner`.

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"

NDK_VERSION="${NDK_VERSION:-30.0.16248370}"
export ANDROID_NDK_ROOT="${ANDROID_NDK_ROOT:-$ANDROID_HOME/ndk/$NDK_VERSION}"

if [ -z "${BUILD_TOOLS_VERSION:-}" ]; then
    for candidate in 37.0.0 36.0.0 35.0.0 34.0.0; do
        if [ -d "$ANDROID_HOME/build-tools/$candidate" ]; then
            BUILD_TOOLS_VERSION="$candidate"
            break
        fi
    done
fi
BUILD_TOOLS_VERSION="${BUILD_TOOLS_VERSION:-35.0.0}"
BUILD_TOOLS="$ANDROID_HOME/build-tools/$BUILD_TOOLS_VERSION"
ANDROID_JAR="${ANDROID_JAR:-$ANDROID_HOME/platforms/android-34/android.jar}"

for req in "$ANDROID_NDK_ROOT" "$BUILD_TOOLS"; do
    if [ ! -d "$req" ]; then
        echo "ERROR: Required Android SDK directory missing: $req" >&2
        exit 1
    fi
done
if [ ! -f "$ANDROID_JAR" ]; then
    echo "ERROR: Android platform jar not found at $ANDROID_JAR" >&2
    exit 1
fi

BUILD_TYPE="${1:-Debug}"
case "$BUILD_TYPE" in
    Debug|Release) ;;
    *)
        echo "Usage: $0 [Debug|Release]" >&2
        exit 1
        ;;
esac

TOOLCHAIN="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/linux-x86_64"
export CC_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android34-clang"
export CXX_aarch64_linux_android="$TOOLCHAIN/bin/aarch64-linux-android34-clang++"
export AR_aarch64_linux_android="$TOOLCHAIN/bin/llvm-ar"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$TOOLCHAIN/bin/aarch64-linux-android34-clang"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"

echo "=== [1/4] Cross-compiling libips_slint_ui.so (aarch64-linux-android, release --locked) ==="
(
    cd "$REPO_ROOT/rust"
    cargo build --release --locked -p ips-slint-ui --lib --target aarch64-linux-android
)

STAGE_DIR="$(mktemp -d "${TMPDIR:-/var/tmp}/profilebridge-apk.XXXXXX")"
trap 'rm -rf "$STAGE_DIR"' EXIT

# Release automation can inject a version without modifying the tracked manifest.
MANIFEST_PATH="$REPO_ROOT/android-rust/AndroidManifest.xml"
if [ -n "${VERSION_NAME:-}" ] || [ -n "${VERSION_CODE:-}" ]; then
    : "${VERSION_NAME:?VERSION_NAME is required when overriding the Android version}"
    : "${VERSION_CODE:?VERSION_CODE is required when overriding the Android version}"
    if ! [[ "$VERSION_CODE" =~ ^[1-9][0-9]*$ ]]; then
        echo "ERROR: VERSION_CODE must be a positive integer" >&2
        exit 1
    fi
    sed \
        -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$VERSION_CODE\"/" \
        -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"$VERSION_NAME\"/" \
        "$MANIFEST_PATH" > "$STAGE_DIR/AndroidManifest.xml"
    MANIFEST_PATH="$STAGE_DIR/AndroidManifest.xml"
fi

SO_PATH="$STAGE_DIR/apk_root/lib/arm64-v8a/libips_slint_ui.so"
mkdir -p "$(dirname "$SO_PATH")"
cp "$REPO_ROOT/rust/target/aarch64-linux-android/release/libips_slint_ui.so" "$SO_PATH"
"$TOOLCHAIN/bin/llvm-strip" --strip-unneeded "$SO_PATH"

# Slint/Skia may leave C++ STL symbols dynamically unresolved even when the
# final ELF has no DT_NEEDED entry for libc++_shared.so. Package the NDK runtime
# whenever either the ELF declares it or undefined libc++ symbols require it.
NEEDED_LIBS="$("$TOOLCHAIN/bin/llvm-readelf" -d "$SO_PATH" | sed -n 's/.*Shared library: \[\(.*\)\].*/\1/p')"
UNDEF_STL="$("$TOOLCHAIN/bin/llvm-nm" -u -D "$SO_PATH" | grep '_ZNSt6' || true)"
if printf '%s\n' "$NEEDED_LIBS" | grep -Fxq 'libc++_shared.so' || [ -n "$UNDEF_STL" ]; then
    LIBCXX_SHARED="$ANDROID_NDK_ROOT/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so"
    if [ ! -f "$LIBCXX_SHARED" ]; then
        echo "ERROR: C++ STL symbols require libc++_shared.so but the NDK runtime was not found: $LIBCXX_SHARED" >&2
        exit 1
    fi
    cp "$LIBCXX_SHARED" "$STAGE_DIR/apk_root/lib/arm64-v8a/libc++_shared.so"
    echo "Packaged NDK libc++ runtime for libips_slint_ui.so"
fi

if [ -n "$UNDEF_STL" ]; then
    if [ ! -f "$STAGE_DIR/apk_root/lib/arm64-v8a/libc++_shared.so" ]; then
        echo "ERROR: C++ STL symbols are unresolved and no libc++_shared.so dependency was packaged:" >&2
        echo "$UNDEF_STL" >&2
        exit 1
    fi
    EXPORTED_STL="$("$TOOLCHAIN/bin/llvm-nm" --defined-only -D "$STAGE_DIR/apk_root/lib/arm64-v8a/libc++_shared.so")"
    while IFS= read -r symbol; do
        [ -z "$symbol" ] && continue
        if ! printf '%s\n' "$EXPORTED_STL" | grep -Fq "$symbol"; then
            echo "ERROR: C++ STL symbol is not exported by bundled libc++_shared.so: $symbol" >&2
            exit 1
        fi
    done < <(printf '%s\n' "$UNDEF_STL" | awk '{print $NF}')
fi
READELF_PHDRS="$("$TOOLCHAIN/bin/llvm-readelf" -l "$SO_PATH")"
if ! printf '%s\n' "$READELF_PHDRS" | grep -E 'LOAD.*0x(4000|10000)' >/dev/null; then
    echo "ERROR: libips_slint_ui.so is missing >=16 KB (0x4000) ELF page alignment" >&2
    exit 1
fi
ls -lh "$SO_PATH"

echo "=== [2/4] Linking pure-Rust resources & manifest via aapt2 ($BUILD_TYPE) ==="
AAPT2="$BUILD_TOOLS/aapt2"
ZIPALIGN="$BUILD_TOOLS/zipalign"
APKSIGNER="$BUILD_TOOLS/apksigner"

"$AAPT2" compile --dir "$REPO_ROOT/android-rust/res" -o "$STAGE_DIR/res.zip"

AAPT_LINK_ARGS=(
    -I "$ANDROID_JAR"
    --manifest "$MANIFEST_PATH"
    -o "$STAGE_DIR/base.apk"
    "$STAGE_DIR/res.zip"
)
if [ "$BUILD_TYPE" = "Debug" ]; then
    AAPT_LINK_ARGS=(--debug-mode "${AAPT_LINK_ARGS[@]}")
fi
"$AAPT2" link "${AAPT_LINK_ARGS[@]}"

# Normalize mtime & strip extra zip attributes (-X) for deterministic uncompressed native libraries.
find "$STAGE_DIR/apk_root/lib/arm64-v8a" -type f -name '*.so' -exec touch -t 198001010000.00 {} +
(
    cd "$STAGE_DIR/apk_root"
    TZ=UTC zip -q -X -0 "$STAGE_DIR/base.apk" lib/arm64-v8a/*.so
)

echo "=== [3/4] Enforcing 16 KB APK page alignment & verifying zero DEX bytecode ==="
ZIPALIGN_HELP="$("$ZIPALIGN" 2>&1 || true)"
if printf '%s\n' "$ZIPALIGN_HELP" | grep -- '-P <pagesize_kb>' >/dev/null; then
    "$ZIPALIGN" -f -P 16 4 "$STAGE_DIR/base.apk" "$STAGE_DIR/aligned.apk"
    "$ZIPALIGN" -c -P 16 4 "$STAGE_DIR/aligned.apk"
else
    "$ZIPALIGN" -f -p 4 "$STAGE_DIR/base.apk" "$STAGE_DIR/aligned.apk"
    "$ZIPALIGN" -c -p 4 "$STAGE_DIR/aligned.apk"
fi

if unzip -l "$STAGE_DIR/aligned.apk" | grep -E '\.dex$' >/dev/null; then
    echo "ERROR: Unexpected .dex bytecode found inside pure-Rust APK!" >&2
    exit 1
fi

DIST_DIR="$REPO_ROOT/android-rust/dist"
mkdir -p "$DIST_DIR"

echo "=== [4/4] Finalizing $BUILD_TYPE APK ==="
if [ "$BUILD_TYPE" = "Debug" ]; then
    DEBUG_KS="${IPS_DEBUG_KEYSTORE:-$HOME/.android/debug.keystore}"
    if [ ! -f "$DEBUG_KS" ]; then
        mkdir -p "$(dirname "$DEBUG_KS")"
        keytool -genkeypair -v \
            -keystore "$DEBUG_KS" \
            -storepass android \
            -alias androiddebugkey \
            -keypass android \
            -keyalg RSA \
            -keysize 2048 \
            -validity 10000 \
            -dname "CN=Android Debug,O=Android,C=US" >/dev/null 2>&1
    fi
    OUT_APK="$DIST_DIR/ips-rust-debug.apk"
    cp "$STAGE_DIR/aligned.apk" "$OUT_APK"
    "$APKSIGNER" sign \
        --ks "$DEBUG_KS" \
        --ks-pass pass:android \
        --ks-key-alias androiddebugkey \
        --key-pass pass:android \
        --v1-signing-enabled false \
        --v2-signing-enabled true \
        --v3-signing-enabled true \
        "$OUT_APK"
    "$APKSIGNER" verify "$OUT_APK"
else
    if [ -n "${IPS_KEYSTORE_PATH:-}" ] && [ -f "${IPS_KEYSTORE_PATH}" ]; then
        OUT_APK="$DIST_DIR/ips-rust-release.apk"
        cp "$STAGE_DIR/aligned.apk" "$OUT_APK"
        "$APKSIGNER" sign \
            --ks "$IPS_KEYSTORE_PATH" \
            --ks-pass "env:IPS_KEYSTORE_PASSWORD" \
            --ks-key-alias "${IPS_KEY_ALIAS:?IPS_KEY_ALIAS required}" \
            --key-pass "env:IPS_KEY_PASSWORD" \
            --v1-signing-enabled false \
            --v2-signing-enabled true \
            --v3-signing-enabled true \
            "$OUT_APK"
        "$APKSIGNER" verify "$OUT_APK"
    else
        OUT_APK="$DIST_DIR/ips-rust-release-unsigned.apk"
        cp "$STAGE_DIR/aligned.apk" "$OUT_APK"
    fi
fi

ls -lh "$OUT_APK"
