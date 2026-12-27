package digital.ventral.ips.probe

import android.Manifest
import android.content.Context
import android.content.pm.CrossProfileApps
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import android.os.Process
import android.os.UserManager
import android.system.ErrnoException
import android.system.OsConstants
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.NetworkInterface
import java.net.Socket

object ProbeEnvironment {
    const val PERM_INTERACT_ACROSS_USERS = "android.permission.INTERACT_ACROSS_USERS"
    const val PERM_INTERACT_ACROSS_PROFILES = "android.permission.INTERACT_ACROSS_PROFILES"
    const val PERM_ACCESS_LOCAL_NETWORK = "android.permission.ACCESS_LOCAL_NETWORK"

    fun currentUserId(): Int = Process.myUid() / 100_000

    fun collect(context: Context): JSONObject {
        val um = context.getSystemService(UserManager::class.java)
        val cpa = context.getSystemService(CrossProfileApps::class.java)

        val root = JSONObject()
        root.put("timestamp_ms", System.currentTimeMillis())
        root.put("package_name", context.packageName)
        root.put("uid", Process.myUid())
        root.put("user_id", currentUserId())

        val device = JSONObject()
        device.put("model", Build.MODEL)
        device.put("device", Build.DEVICE)
        device.put("brand", Build.BRAND)
        device.put("display", Build.DISPLAY)
        device.put("fingerprint", Build.FINGERPRINT)
        device.put("release", Build.VERSION.RELEASE)
        device.put("sdk_int", Build.VERSION.SDK_INT)
        device.put("security_patch", Build.VERSION.SECURITY_PATCH)
        root.put("device", device)

        val profile = JSONObject()
        profile.put("is_system_user", um?.isSystemUser ?: false)
        profile.put("is_managed_profile", um?.isManagedProfile ?: false)
        profile.put("is_profile", um?.isProfile ?: false)
        profile.put("is_user_unlocked", um?.isUserUnlocked ?: false)
        root.put("profile", profile)

        val perms = JSONObject()
        val permNames = listOf(
            Manifest.permission.INTERNET,
            Manifest.permission.ACCESS_NETWORK_STATE,
            Manifest.permission.POST_NOTIFICATIONS,
            PERM_ACCESS_LOCAL_NETWORK,
            PERM_INTERACT_ACROSS_PROFILES,
            PERM_INTERACT_ACROSS_USERS,
        )
        for (p in permNames) {
            val granted = context.checkSelfPermission(p) == PackageManager.PERMISSION_GRANTED
            perms.put(p.substringAfterLast('.'), granted)
        }
        perms.put("socket_creation_probe", probeSocketCreation())
        root.put("permissions", perms)

        val crossProfile = JSONObject()
        if (cpa != null) {
            val targets = JSONArray()
            runCatching {
                for (handle in cpa.targetUserProfiles) {
                    targets.put(handle.toString())
                }
            }.onFailure {
                crossProfile.put("target_profiles_error", formatThrowable(it))
            }
            crossProfile.put("target_user_profiles", targets)
            crossProfile.put("can_interact_across_profiles", runCatching { cpa.canInteractAcrossProfiles() }.getOrElse { false })
            crossProfile.put("can_request_interact_across_profiles", runCatching { cpa.canRequestInteractAcrossProfiles() }.getOrElse { false })
        }
        root.put("cross_profile_apps", crossProfile)

        root.put("network", collectNetworkInfo(context))
        return root
    }

    fun findPrimaryLanIpv4(): String? {
        return runCatching {
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return null
            val candidates = mutableListOf<Pair<String, String>>()
            while (interfaces.hasMoreElements()) {
                val iface = interfaces.nextElement()
                if (!iface.isUp || iface.isLoopback) continue
                val addrs = iface.inetAddresses
                while (addrs.hasMoreElements()) {
                    val addr = addrs.nextElement()
                    if (addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress) {
                        val host = addr.hostAddress ?: continue
                        candidates.add(iface.name to host)
                    }
                }
            }
            candidates.firstOrNull { it.first.startsWith("wlan") }?.second
                ?: candidates.firstOrNull()?.second
        }.getOrNull()
    }

    private fun probeSocketCreation(): JSONObject {
        val result = JSONObject()
        try {
            Socket().use {
                result.put("ok", true)
            }
        } catch (t: Throwable) {
            result.put("ok", false)
            result.put("error", formatThrowable(t))
        }
        return result
    }

    private fun collectNetworkInfo(context: Context): JSONObject {
        val netObj = JSONObject()
        val cm = context.getSystemService(ConnectivityManager::class.java)
        val active = cm?.activeNetwork
        val caps = if (active != null) cm.getNetworkCapabilities(active) else null
        netObj.put("has_active_network", active != null)
        netObj.put("wifi", caps?.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) ?: false)
        netObj.put("cellular", caps?.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) ?: false)
        netObj.put("vpn", caps?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) ?: false)

        val ifacesJson = JSONArray()
        runCatching {
            val ifaces = NetworkInterface.getNetworkInterfaces()
            while (ifaces != null && ifaces.hasMoreElements()) {
                val iface = ifaces.nextElement()
                if (!iface.isUp) continue
                val addrsJson = JSONArray()
                val addrs = iface.inetAddresses
                while (addrs.hasMoreElements()) {
                    val addr = addrs.nextElement()
                    if (addr is Inet4Address || addr is Inet6Address) {
                        addrsJson.put(addr.hostAddress ?: "")
                    }
                }
                if (addrsJson.length() > 0) {
                    val entry = JSONObject()
                    entry.put("name", iface.name)
                    entry.put("loopback", iface.isLoopback)
                    entry.put("addresses", addrsJson)
                    ifacesJson.put(entry)
                }
            }
        }.onFailure {
            netObj.put("interfaces_error", formatThrowable(it))
        }
        netObj.put("interfaces", ifacesJson)
        return netObj
    }

    fun formatThrowable(t: Throwable): String {
        val chain = mutableListOf<String>()
        var cur: Throwable? = t
        while (cur != null) {
            val errnoStr = if (cur is ErrnoException) {
                " [errno=${cur.errno} (${OsConstants.errnoName(cur.errno)})]"
            } else {
                ""
            }
            chain.add("${cur.javaClass.simpleName}: ${cur.message ?: ""}$errnoStr")
            cur = cur.cause
        }
        return chain.joinToString(" <- ")
    }
}
