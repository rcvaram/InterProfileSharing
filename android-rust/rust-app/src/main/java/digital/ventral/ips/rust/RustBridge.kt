package digital.ventral.ips.rust

import android.content.Context

object RustBridge {
    init {
        System.loadLibrary("ips_slint_ui")
    }

    @JvmStatic
    external fun nativeOnAppResumed(context: Context)

    @JvmStatic
    external fun nativeShareText(context: Context, text: String): String

    @JvmStatic
    external fun nativeShareUri(
        context: Context,
        uri: String,
        displayName: String,
        mimeType: String,
        sizeBytes: Long
    ): String

    @JvmStatic
    external fun nativeStopLocalServer(context: Context)

    @JvmStatic
    external fun nativeIsServerRunning(context: Context): Boolean

    @JvmStatic
    external fun nativePollRemoteShares(context: Context, force: Boolean): String

    @JvmStatic
    external fun nativeDownloadShareToFd(
        context: Context,
        shareId: String,
        detachedWriteFd: Int
    ): String

    @JvmStatic
    external fun nativeStopRemoteServer(context: Context): String

    @JvmStatic
    external fun nativeOnNotificationDismissed(context: Context)
}
