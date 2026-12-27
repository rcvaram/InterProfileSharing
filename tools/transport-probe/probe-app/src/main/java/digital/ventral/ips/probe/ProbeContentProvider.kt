package digital.ventral.ips.probe

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri

/**
 * Diagnostic-only ContentProvider used to empirically verify Android/GrapheneOS
 * cross-user ContentProvider isolation. Exposes no user data (only userId + timestamp).
 */
class ProbeContentProvider : ContentProvider() {
    override fun onCreate(): Boolean = true

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?
    ): Cursor {
        val cursor = MatrixCursor(arrayOf("user_id", "timestamp_ms", "path"))
        cursor.addRow(
            arrayOf(
                ProbeEnvironment.currentUserId(),
                System.currentTimeMillis(),
                uri.path ?: ""
            )
        )
        return cursor
    }

    override fun getType(uri: Uri): String = "vnd.android.cursor.item/vnd.digital.ventral.ips.probe"
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?): Int = 0
}
