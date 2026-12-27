#!/usr/bin/env bash
set -euo pipefail

# Explicitly grants `android.permission.INTERACT_ACROSS_USERS` to `digital.ventral.ips.rust`
# across the specified GrapheneOS user profiles and force-stops the app so Android 17+'s
# kernel netd eBPF UID map refreshes immediately.
#
# Usage:
#   ./android-rust/grant-grapheneos-permissions.sh 0 10

export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
export PATH="$ANDROID_HOME/platform-tools:$PATH"

PKG="${IPS_PACKAGE_ID:-digital.ventral.ips.rust}"

if [ "$#" -lt 2 ]; then
    echo "Usage: $0 <user_id_1> <user_id_2> [additional_user_ids...]" >&2
    echo "Example (Owner=0 and Private=10): $0 0 10" >&2
    echo "" >&2
    echo "Available profiles on connected device:" >&2
    adb shell pm list users || true
    exit 1
fi

for uid in "$@"; do
    if ! [[ "$uid" =~ ^[0-9]+$ ]]; then
        echo "ERROR: Invalid numeric user ID '$uid'" >&2
        exit 1
    fi
    echo "=== Granting INTERACT_ACROSS_USERS to $PKG in user $uid ==="
    adb shell pm grant --user "$uid" "$PKG" android.permission.INTERACT_ACROSS_USERS
    adb shell am force-stop --user "$uid" "$PKG"
done

echo ""
echo "=== Symmetric cross-profile loopback permission applied ==="
echo "Configured profiles ($*) can now share text, clipboard, and files over 127.0.0.1."
