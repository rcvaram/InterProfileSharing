package digital.ventral.ips.probe

import android.content.Context
import android.net.LocalSocket
import android.net.LocalSocketAddress
import android.net.Uri
import android.os.SystemClock
import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.charset.StandardCharsets
import java.util.UUID

object ProbeClient {
    private const val CONNECT_TIMEOUT_MS = 2_000
    private const val READ_TIMEOUT_MS = 2_000

    fun runAll(context: Context, targetUserId: Int, explicitLanIp: String? = null): JSONObject {
        val report = JSONObject()
        report.put("environment", ProbeEnvironment.collect(context))
        report.put("target_user_id", targetUserId)

        val probes = JSONObject()
        probes.put("loopback_ipv4", probeTcp("127.0.0.1", ProbeServerService.PORT_LOOPBACK_V4))
        probes.put("loopback_ipv6", probeTcp("::1", ProbeServerService.PORT_LOOPBACK_V6))

        val lanIp = explicitLanIp?.takeIf { it.isNotBlank() } ?: ProbeEnvironment.findPrimaryLanIpv4()
        if (lanIp != null) {
            probes.put("lan_local_ipv4", probeTcp(lanIp, ProbeServerService.PORT_LAN_V4))
        } else {
            probes.put(
                "lan_local_ipv4",
                JSONObject().put("ok", false).put("skipped", true).put("reason", "no non-loopback IPv4 address")
            )
        }

        probes.put("unix_abstract_socket", probeUnixAbstract(ProbeServerService.UNIX_ABSTRACT_NAME))
        probes.put("content_provider_cross_user", probeContentProvider(context, targetUserId))

        report.put("probes", probes)
        return report
    }

    private fun probeTcp(host: String, port: Int): JSONObject {
        val out = JSONObject()
        out.put("target", "$host:$port")
        val nonce = UUID.randomUUID().toString().take(8)
        val startMs = SystemClock.elapsedRealtime()
        try {
            Socket().use { s ->
                s.connect(InetSocketAddress(host, port), CONNECT_TIMEOUT_MS)
                s.soTimeout = READ_TIMEOUT_MS
                val writer = OutputStreamWriter(s.getOutputStream(), StandardCharsets.UTF_8)
                writer.write("IPS_PROBE_PING $nonce\n")
                writer.flush()

                val reader = BufferedReader(InputStreamReader(s.getInputStream(), StandardCharsets.UTF_8))
                val reply = reader.readLine()
                val rttMs = SystemClock.elapsedRealtime() - startMs
                out.put("rtt_ms", rttMs)
                if (reply != null && reply.contains("nonce=$nonce")) {
                    out.put("ok", true)
                    out.put("reply", reply)
                } else {
                    out.put("ok", false)
                    out.put("error", "unexpected_reply: $reply")
                }
            }
        } catch (t: Throwable) {
            out.put("ok", false)
            out.put("rtt_ms", SystemClock.elapsedRealtime() - startMs)
            out.put("error", ProbeEnvironment.formatThrowable(t))
        }
        return out
    }

    private fun probeUnixAbstract(name: String): JSONObject {
        val out = JSONObject()
        out.put("target", "@$name")
        val nonce = UUID.randomUUID().toString().take(8)
        val startMs = SystemClock.elapsedRealtime()
        try {
            LocalSocket().use { s ->
                s.connect(LocalSocketAddress(name, LocalSocketAddress.Namespace.ABSTRACT))
                s.soTimeout = READ_TIMEOUT_MS
                val writer = OutputStreamWriter(s.outputStream, StandardCharsets.UTF_8)
                writer.write("IPS_PROBE_PING $nonce\n")
                writer.flush()

                val reader = BufferedReader(InputStreamReader(s.inputStream, StandardCharsets.UTF_8))
                val reply = reader.readLine()
                val rttMs = SystemClock.elapsedRealtime() - startMs
                out.put("rtt_ms", rttMs)
                if (reply != null && reply.contains("nonce=$nonce")) {
                    out.put("ok", true)
                    out.put("reply", reply)
                } else {
                    out.put("ok", false)
                    out.put("error", "unexpected_reply: $reply")
                }
            }
        } catch (t: Throwable) {
            out.put("ok", false)
            out.put("rtt_ms", SystemClock.elapsedRealtime() - startMs)
            out.put("error", ProbeEnvironment.formatThrowable(t))
        }
        return out
    }

    private fun probeContentProvider(context: Context, targetUserId: Int): JSONObject {
        val out = JSONObject()
        val uriStr = "content://$targetUserId@${context.packageName}.provider/ping"
        out.put("target", uriStr)
        val startMs = SystemClock.elapsedRealtime()
        try {
            context.contentResolver.query(Uri.parse(uriStr), null, null, null, null)?.use { c ->
                val rttMs = SystemClock.elapsedRealtime() - startMs
                out.put("rtt_ms", rttMs)
                if (c.moveToFirst()) {
                    out.put("ok", true)
                    out.put("remote_user_id", c.getInt(0))
                    out.put("remote_timestamp_ms", c.getLong(1))
                } else {
                    out.put("ok", false)
                    out.put("error", "empty_cursor")
                }
            } ?: run {
                out.put("ok", false)
                out.put("rtt_ms", SystemClock.elapsedRealtime() - startMs)
                out.put("error", "null_cursor")
            }
        } catch (t: Throwable) {
            out.put("ok", false)
            out.put("rtt_ms", SystemClock.elapsedRealtime() - startMs)
            out.put("error", ProbeEnvironment.formatThrowable(t))
        }
        return out
    }
}
