#!/usr/bin/env bash
set -euo pipefail

# M2 GrapheneOS Cross-Profile Transport Probe Runner
# Captures device fingerprint, users, permissions, and runs automated cross-profile probes.
# NEVER silently grants privileged permissions.

PKG="digital.ventral.ips.probe"
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
APK_PATH="$REPO_ROOT/tools/transport-probe/probe-app/build/outputs/apk/debug/probe-app-debug.apk"

usage() {
    cat <<EOF
Usage: $0 <command> [args]

Commands:
  info                        Print Pixel/GrapheneOS build info and list Android users
  build                       Build the probe debug APK
  install <user_id...>        Install probe APK into the given user ID(s) (e.g. 0 10)
  start-server <u_id> [lan]   Start ProbeServerService in <u_id> (pass 'lan' to also bind local LAN IP)
  stop-server <u_id>          Stop ProbeServerService in <u_id>
  probe <client_u> <server_u> [lan_ip]
                              Run client probe in <client_u> targeting <server_u> and print JSON report
  perms <user_id...>          Show relevant permissions for $PKG in given user ID(s)

Note: This script never grants INTERACT_ACROSS_USERS automatically.
If you explicitly want to test the ADB-granted loopback baseline after capturing the ungranted baseline, run manually:
  adb shell pm grant --user <USER_ID> $PKG android.permission.INTERACT_ACROSS_USERS
  adb shell am force-stop --user <USER_ID> $PKG
EOF
}

require_device() {
    if ! adb get-state >/dev/null 2>&1; then
        echo "ERROR: No authorized ADB device connected. Run 'adb devices -l'." >&2
        exit 1
    fi
}

cmd="${1:-}"
shift || true

case "$cmd" in
    info)
        require_device
        echo "=== Device & GrapheneOS Build ==="
        for prop in ro.product.model ro.product.device ro.build.display.id ro.build.fingerprint ro.build.version.release ro.build.version.sdk ro.build.version.security_patch; do
            printf "%-32s %s\n" "$prop:" "$(adb shell getprop "$prop" | tr -d '\r')"
        done
        echo ""
        echo "=== Users ==="
        adb shell pm list users | tr -d '\r'
        ;;
    build)
        export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
        "$REPO_ROOT/gradlew" -p "$REPO_ROOT/tools/transport-probe" :probe-app:assembleDebug
        echo "Built: $APK_PATH"
        ;;
    install)
        require_device
        if [ "$#" -lt 1 ]; then usage; exit 1; fi
        if [ ! -f "$APK_PATH" ]; then
            echo "APK not found; building first..."
            export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
            "$REPO_ROOT/gradlew" -p "$REPO_ROOT/tools/transport-probe" :probe-app:assembleDebug
        fi
        for uid in "$@"; do
            echo "Installing $PKG into user $uid..."
            adb install --user "$uid" -r "$APK_PATH"
        done
        ;;
    start-server)
        require_device
        uid="${1:?server user_id required}"
        lan_flag="${2:-}"
        enable_lan="false"
        if [ "$lan_flag" = "lan" ]; then enable_lan="true"; fi
        adb logcat -c
        adb shell am start-foreground-service --user "$uid" -n "$PKG/.ProbeServerService" \
            -a "$PKG.START_SERVER" --ez enable_lan "$enable_lan"
        sleep 2
        adb logcat -d | grep -E 'IpsProbeServer|IpsProbeCmd' || true
        ;;
    stop-server)
        require_device
        uid="${1:?server user_id required}"
        adb shell am startservice --user "$uid" -n "$PKG/.ProbeServerService" -a "$PKG.STOP_SERVER"
        ;;
    probe)
        require_device
        client_u="${1:?client user_id required}"
        server_u="${2:?server user_id required}"
        lan_ip="${3:-}"
        adb logcat -c
        extra_lan=()
        if [ -n "$lan_ip" ]; then
            extra_lan=(--es lan_ip "$lan_ip")
        fi
        adb shell am broadcast --user "$client_u" -n "$PKG/.ProbeCommandReceiver" \
            --es cmd run_probe --ei target_user "$server_u" "${extra_lan[@]}"
        sleep 5
        adb logcat -d | grep -E 'PROBE_REPORT_COMPACT|IpsProbeServer|IpsProbeCmd' || true
        ;;
    perms)
        require_device
        if [ "$#" -lt 1 ]; then usage; exit 1; fi
        for uid in "$@"; do
            echo "=== Permissions for $PKG in user $uid ==="
            adb shell dumpsys package "$PKG" | awk -v u="User $uid:" '
                index($0, u) { in_u=1 }
                in_u && /User [0-9]+:/ && !index($0, u) { in_u=0 }
                in_u && /(INTERNET|LOCAL_NETWORK|INTERACT_ACROSS|POST_NOTIFICATIONS)/ { print }
            '
        done
        ;;
    *)
        usage
        exit 1
        ;;
esac
