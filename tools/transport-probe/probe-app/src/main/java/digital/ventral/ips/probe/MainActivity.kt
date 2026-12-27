package digital.ventral.ips.probe

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Typeface
import android.os.Bundle
import android.text.InputType
import android.util.Log
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import java.util.concurrent.Executors

class MainActivity : Activity() {

    companion object {
        const val TAG = "IpsProbeUI"
        const val EXTRA_CMD = "cmd"
        const val EXTRA_TARGET_USER = "target_user"
        const val EXTRA_ENABLE_LAN = "enable_lan"
        const val EXTRA_LAN_IP = "lan_ip"
    }

    private val ioExecutor = Executors.newSingleThreadExecutor()
    private lateinit var outputView: TextView
    private lateinit var targetUserInput: EditText
    private var lastReportJson: String = ""

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        if (checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1001)
        }

        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(32, 48, 32, 32)
        }

        val title = TextView(this).apply {
            text = "IPS GrapheneOS Transport Probe (User ${ProbeEnvironment.currentUserId()})"
            textSize = 18f
            setTypeface(null, Typeface.BOLD)
        }
        root.addView(title)

        val targetRow = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            setPadding(0, 16, 0, 16)
        }
        targetRow.addView(TextView(this).apply { text = "Target User ID: " })
        targetUserInput = EditText(this).apply {
            inputType = InputType.TYPE_CLASS_NUMBER
            setText(if (ProbeEnvironment.currentUserId() == 0) "10" else "0")
            minWidth = 160
        }
        targetRow.addView(targetUserInput)
        root.addView(targetRow)

        root.addView(Button(this).apply {
            text = "1. Start Server (Loopback + Unix)"
            setOnClickListener { startProbeServer(enableLan = false) }
        })

        root.addView(Button(this).apply {
            text = "2. Start Server (+ Local LAN IP)"
            setOnClickListener { startProbeServer(enableLan = true) }
        })

        root.addView(Button(this).apply {
            text = "3. Stop Server"
            setOnClickListener { stopProbeServer() }
        })

        root.addView(Button(this).apply {
            text = "4. Run Client Probes (to Target User)"
            setOnClickListener {
                val target = targetUserInput.text.toString().toIntOrNull() ?: 0
                runClientProbes(target, null)
            }
        })

        root.addView(Button(this).apply {
            text = "Copy JSON Report"
            setOnClickListener { copyLastReport() }
        })

        outputView = TextView(this).apply {
            typeface = Typeface.MONOSPACE
            textSize = 11f
            setPadding(0, 24, 0, 24)
            setTextIsSelectable(true)
        }

        val scroll = ScrollView(this).apply {
            addView(outputView)
        }
        root.addView(scroll, LinearLayout.LayoutParams(
            LinearLayout.LayoutParams.MATCH_PARENT,
            0,
            1f
        ))

        setContentView(root)
        showEnvironmentSummary()
        handleAutomationIntent(intent)
    }

    override fun onNewIntent(intent: Intent?) {
        super.onNewIntent(intent)
        if (intent != null) handleAutomationIntent(intent)
    }

    override fun onDestroy() {
        ioExecutor.shutdownNow()
        super.onDestroy()
    }

    private fun handleAutomationIntent(intent: Intent?) {
        val cmd = intent?.getStringExtra(EXTRA_CMD) ?: return
        when (cmd) {
            "start_server" -> {
                val lan = intent.getBooleanExtra(EXTRA_ENABLE_LAN, false)
                startProbeServer(lan)
            }
            "stop_server" -> stopProbeServer()
            "run_probe" -> {
                val target = intent.getIntExtra(EXTRA_TARGET_USER, if (ProbeEnvironment.currentUserId() == 0) 10 else 0)
                val lanIp = intent.getStringExtra(EXTRA_LAN_IP)
                targetUserInput.setText(target.toString())
                runClientProbes(target, lanIp)
            }
            "env" -> showEnvironmentSummary()
        }
    }

    private fun showEnvironmentSummary() {
        ioExecutor.execute {
            val env = ProbeEnvironment.collect(applicationContext).toString(2)
            lastReportJson = env
            Log.i(TAG, "PROBE_ENV_JSON_BEGIN\n$env\nPROBE_ENV_JSON_END")
            runOnUiThread {
                outputView.text = "Server: ${ProbeServerService.activeListenersSummary}\n\n$env"
            }
        }
    }

    private fun startProbeServer(enableLan: Boolean) {
        val svc = Intent(this, ProbeServerService::class.java).apply {
            action = ProbeServerService.ACTION_START
            putExtra(ProbeServerService.EXTRA_ENABLE_LAN, enableLan)
        }
        startForegroundService(svc)
        outputView.text = "Starting ProbeServerService (enableLan=$enableLan)..."
        outputView.postDelayed({
            outputView.text = "Server: ${ProbeServerService.activeListenersSummary}\n\n$lastReportJson"
        }, 700)
    }

    private fun stopProbeServer() {
        val svc = Intent(this, ProbeServerService::class.java).apply {
            action = ProbeServerService.ACTION_STOP
        }
        startService(svc)
        outputView.text = "ProbeServerService stop requested."
    }

    private fun runClientProbes(targetUser: Int, explicitLanIp: String?) {
        outputView.text = "Running probes from user ${ProbeEnvironment.currentUserId()} -> target user $targetUser..."
        ioExecutor.execute {
            val report = ProbeClient.runAll(applicationContext, targetUser, explicitLanIp)
            val pretty = report.toString(2)
            lastReportJson = pretty
            Log.i(TAG, "PROBE_REPORT_JSON_BEGIN\n$pretty\nPROBE_REPORT_JSON_END")
            runOnUiThread {
                outputView.text = pretty
            }
        }
    }

    private fun copyLastReport() {
        val cm = getSystemService(ClipboardManager::class.java)
        cm.setPrimaryClip(ClipData.newPlainText("IPS Transport Probe Report", lastReportJson))
        Toast.makeText(this, "Copied JSON report to clipboard", Toast.LENGTH_SHORT).show()
    }
}
