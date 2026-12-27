package digital.ventral.ips.rust

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import java.io.File
import java.util.UUID

object UriHelper {
    private const val STAGING_DIR = "share_staging"

    data class ResolvedUri(
        val uriString: String,
        val displayName: String,
        val mimeType: String,
        val sizeBytes: Long
    )

    fun resolveForSharing(context: Context, uri: Uri, persistable: Boolean): ResolvedUri {
        if (persistable) {
            runCatching {
                context.contentResolver.takePersistableUriPermission(
                    uri,
                    Intent.FLAG_GRANT_READ_URI_PERMISSION
                )
            }
        }
        runCatching {
            context.grantUriPermission(
                context.packageName,
                uri,
                Intent.FLAG_GRANT_READ_URI_PERMISSION
            )
        }

        val rawName = queryDisplayName(context, uri)
        val safeName = sanitizeSingleComponent(rawName)
        val mime = queryMimeType(context, uri, safeName)
        val size = querySize(context, uri)

        // If size is unknown (e.g. Contact .vcf stream) or this is a transient non-persistable share
        // URI whose Activity grant could expire when ShareTrampolineActivity finishes, stage into our
        // private noBackupFilesDir (never world-readable, wiped immediately on Stop Sharing).
        if (!persistable || size < 0L) {
            val stagedFile = stagePrivateCopy(context, uri, safeName)
            if (stagedFile != null) {
                return ResolvedUri(
                    uriString = Uri.fromFile(stagedFile).toString(),
                    displayName = safeName,
                    mimeType = mime,
                    sizeBytes = stagedFile.length()
                )
            }
        }

        return ResolvedUri(
            uriString = uri.toString(),
            displayName = safeName,
            mimeType = mime,
            sizeBytes = size
        )
    }

    fun openDetachedReadFd(context: Context, uriStr: String): Int {
        val uri = Uri.parse(uriStr)
        if (uri.scheme == "file") {
            val path = uri.path ?: return -1
            val file = File(path)
            val stagingRoot = File(context.noBackupFilesDir, STAGING_DIR).canonicalFile
            // Enforce strict containment inside private share_staging directory for file:// URIs!
            if (!file.canonicalFile.path.startsWith(stagingRoot.path + File.separator)) {
                return -1
            }
            val pfd = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
            return pfd.detachFd()
        }
        val pfd = context.contentResolver.openFileDescriptor(uri, "r") ?: return -1
        return pfd.detachFd()
    }

    fun clearStaging(context: Context) {
        runCatching {
            val dir = File(context.noBackupFilesDir, STAGING_DIR)
            if (dir.exists()) {
                dir.deleteRecursively()
            }
        }
    }

    private fun stagePrivateCopy(context: Context, uri: Uri, safeName: String): File? {
        return runCatching {
            val dir = File(context.noBackupFilesDir, STAGING_DIR).apply { mkdirs() }
            val unique = "${UUID.randomUUID().toString().take(8)}_$safeName"
            val out = File(dir, unique)
            context.contentResolver.openInputStream(uri)?.use { input ->
                out.outputStream().use { output -> input.copyTo(output) }
            } ?: return null
            out
        }.getOrNull()
    }

    private fun queryDisplayName(context: Context, uri: Uri): String {
        runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME),
                null,
                null,
                null
            )?.use { c ->
                if (c.moveToFirst() && !c.isNull(0)) {
                    val v = c.getString(0)
                    if (!v.isNullOrBlank()) return v
                }
            }
        }
        uri.lastPathSegment?.takeIf { it.isNotBlank() }?.let { return it }
        return "share_${System.currentTimeMillis()}"
    }

    private fun querySize(context: Context, uri: Uri): Long {
        runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.SIZE),
                null,
                null,
                null
            )?.use { c ->
                if (c.moveToFirst() && !c.isNull(0)) {
                    val sz = c.getLong(0)
                    if (sz >= 0L) return sz
                }
            }
        }
        runCatching {
            context.contentResolver.openAssetFileDescriptor(uri, "r")?.use { afd ->
                if (afd.length >= 0L) return afd.length
                val st = afd.parcelFileDescriptor.statSize
                if (st >= 0L) return st
            }
        }
        return -1L
    }

    fun queryMimeType(context: Context, uri: Uri, fallbackName: String): String {
        context.contentResolver.getType(uri)?.takeIf { it.isNotBlank() }?.let { return it }
        val ext = fallbackName.substringAfterLast('.', "").lowercase()
        if (ext.isNotEmpty()) {
            MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext)?.let { return it }
        }
        return "application/octet-stream"
    }

    fun sanitizeSingleComponent(raw: String): String {
        val tail = raw.substringAfterLast('/').substringAfterLast('\\')
        val cleaned = buildString {
            for (ch in tail) {
                if (ch.code < 32 || ch in "/\\:*?\"<>|") append('_') else append(ch)
            }
        }.trim().trimStart('.').trim()
        if (cleaned.isEmpty() || cleaned == "." || cleaned == "..") {
            return "share_${System.currentTimeMillis()}.bin"
        }
        return if (cleaned.length <= 180) cleaned else cleaned.take(180)
    }
}
