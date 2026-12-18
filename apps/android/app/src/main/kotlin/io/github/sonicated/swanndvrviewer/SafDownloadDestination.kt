package io.github.sonicated.swanndvrviewer

import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.DocumentsContract
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants
import io.github.sonicated.swanndvrviewer.core.Core
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import io.github.sonicated.swanndvrviewer.core.DownloadListener
import io.github.sonicated.swanndvrviewer.core.DownloadOutcome
import java.io.File
import java.io.FileInputStream
import java.io.IOException
import java.io.OutputStream
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext

internal interface SafDocumentApi {
    fun childNames(tree: Uri): Set<String>
    fun createDocument(tree: Uri, name: String, mimeType: String): Uri
    fun displayName(uri: Uri): String
    fun openSeekableDescriptor(uri: Uri): ParcelFileDescriptor?
    fun openOutputStream(uri: Uri): OutputStream?
    fun rename(uri: Uri, name: String): Uri?
    fun delete(uri: Uri): Boolean
}

internal interface SafDownloadHandle : AutoCloseable {
    fun cancel()
}

internal fun interface SafDownloadStarter {
    fun start(fd: Int, listener: DownloadListener): SafDownloadHandle
}

internal class SafDownloadDestination(
    context: Context,
    documentApi: SafDocumentApi? = null,
) : SafDocumentApi {
    private val appContext = context.applicationContext
    private val resolver = appContext.contentResolver
    private val documents = documentApi ?: this
    private val preferences =
        appContext.getSharedPreferences("download_destination", Context.MODE_PRIVATE)

    fun selectedFolder(): Uri? = preferences.getString(FOLDER_URI, null)?.let(Uri::parse)

    fun rememberFolder(uri: Uri) {
        val previous = selectedFolder()
        resolver.takePersistableUriPermission(
            uri,
            android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION or
                android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
        )
        if (!preferences.edit().putString(FOLDER_URI, uri.toString()).commit()) {
            if (previous != null && previous != uri) {
                resolver.releasePersistableUriPermission(uri, PERMISSION_FLAGS)
            }
            throw IOException("Could not save the download folder")
        }
        if (previous != null && previous != uri) {
            resolver.releasePersistableUriPermission(previous, PERMISSION_FLAGS)
        }
    }

    fun selectedFolderName(): String? = selectedFolder()?.let { tree ->
        documents.displayName(
            DocumentsContract.buildDocumentUriUsingTree(
                tree,
                DocumentsContract.getTreeDocumentId(tree),
            ),
        )
    }

    suspend fun download(
        core: Core,
        recordingId: String,
        format: DownloadFormat,
        onProgress: (UInt) -> Unit = {},
    ): Uri {
        val tree = selectedFolder()
            ?: throw IOException("Choose a download folder in Settings first")
        val name = withContext(Dispatchers.IO) { core.downloadName(recordingId, format) }
        val starter = SafDownloadStarter { fd, listener ->
            val handle = core.download(recordingId, format, fd, listener)
            object : SafDownloadHandle {
                override fun cancel() = handle.cancel()
                override fun close() = handle.close()
            }
        }
        return downloadTo(tree, name, format, starter, onProgress)
    }

    internal suspend fun downloadTo(
        tree: Uri,
        name: String,
        format: DownloadFormat,
        starter: SafDownloadStarter,
        onProgress: (UInt) -> Unit = {},
    ): Uri = withContext(Dispatchers.IO) {
        var partial: Uri? = null
        var temporary: File? = null
        var failure: Throwable? = null
        try {
            val mimeType = when (format) {
                DownloadFormat.MP4 -> "video/mp4"
                DownloadFormat.ORIGINAL -> "video/avc"
            }
            val finalName = uniqueDownloadName(name, documents.childNames(tree))
            val partName = partialDownloadName(finalName)
            partial = documents.createDocument(tree, partName, mimeType)
            val createdPartName = documents.displayName(partial)
            if (createdPartName != partName) {
                throw IOException("The selected provider did not preserve the partial-file name")
            }
            val committedName = finalName

            val providerDescriptor = documents.openSeekableDescriptor(partial)
            val copyAfterDownload = providerDescriptor == null
            if (copyAfterDownload) {
                temporary = File.createTempFile("swann-download-", ".part", appContext.cacheDir)
            }
            val descriptor = providerDescriptor ?: ParcelFileDescriptor.open(
                checkNotNull(temporary),
                ParcelFileDescriptor.MODE_CREATE or
                    ParcelFileDescriptor.MODE_READ_WRITE or
                    ParcelFileDescriptor.MODE_TRUNCATE,
            )
            val completion = CompletableDeferred<DownloadOutcome>()
            val listener = object : DownloadListener {
                override fun onProgress(permille: UInt) {
                    onProgress(permille)
                }

                override fun onFinished(outcome: DownloadOutcome) {
                    completion.complete(outcome)
                }
            }
            val download = starter.start(descriptor.detachFd(), listener)
            try {
                val outcome = try {
                    completion.await()
                } catch (cancelled: CancellationException) {
                    download.cancel()
                    withContext(NonCancellable) { completion.await() }
                    throw cancelled
                }
                when (outcome) {
                    DownloadOutcome.Saved -> Unit
                    is DownloadOutcome.Cancelled -> throw CancellationException(outcome.message)
                    is DownloadOutcome.Failed -> throw IOException(outcome.message)
                }
            } finally {
                download.close()
            }

            if (copyAfterDownload) copyTemporaryFile(checkNotNull(temporary), partial)
            val availableNames = documents.childNames(tree)
            val destinationName = if (committedName in availableNames) {
                uniqueDownloadName(committedName, availableNames - createdPartName)
            } else {
                committedName
            }
            val completed = documents.rename(partial, destinationName)
                ?: throw IOException("The selected provider could not finish the download")
            partial = null
            completed
        } catch (error: Throwable) {
            failure = error
            throw error
        } finally {
            temporary?.let { file ->
                if (!file.delete() && file.exists()) {
                    val cleanupFailure = IOException("Could not remove the temporary download")
                    if (failure != null) {
                        failure.addSuppressed(cleanupFailure)
                    } else {
                        throw cleanupFailure
                    }
                }
            }
            partial?.let { deletePartial(it, failure) }
        }
    }

    override fun childNames(tree: Uri): Set<String> {
        val rootId = DocumentsContract.getTreeDocumentId(tree)
        val children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, rootId)
        val names = mutableSetOf<String>()
        resolver.query(
            children,
            arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
            null,
            null,
            null,
        )?.use { cursor ->
            val nameColumn = cursor.getColumnIndexOrThrow(
                DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            )
            while (cursor.moveToNext()) names += cursor.getString(nameColumn)
        } ?: throw IOException("The selected provider could not list the download folder")
        return names
    }

    override fun displayName(uri: Uri): String {
        resolver.query(
            uri,
            arrayOf(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
            null,
            null,
            null,
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                return cursor.getString(
                    cursor.getColumnIndexOrThrow(DocumentsContract.Document.COLUMN_DISPLAY_NAME),
                )
            }
        }
        throw IOException("The selected provider did not return a document name")
    }

    override fun openSeekableDescriptor(uri: Uri): ParcelFileDescriptor? {
        val descriptor = resolver.openFileDescriptor(uri, "rw") ?: return null
        return try {
            Os.lseek(descriptor.fileDescriptor, 0, OsConstants.SEEK_SET)
            descriptor
        } catch (_: ErrnoException) {
            descriptor.close()
            null
        }
    }

    private fun copyTemporaryFile(file: File, document: Uri) {
        FileInputStream(file).use { input ->
            (documents.openOutputStream(document)
                ?: throw IOException("The selected provider could not write the download"))
                .use { output -> input.copyTo(output) }
        }
    }

    private fun deletePartial(uri: Uri, originalFailure: Throwable?) {
        try {
            if (!documents.delete(uri)) {
                throw IOException("The selected provider could not remove the partial download")
            }
        } catch (cleanupFailure: Exception) {
            if (originalFailure != null) {
                originalFailure.addSuppressed(cleanupFailure)
            } else {
                throw cleanupFailure
            }
        }
    }

    override fun createDocument(tree: Uri, name: String, mimeType: String): Uri {
        val rootId = DocumentsContract.getTreeDocumentId(tree)
        val parent = DocumentsContract.buildDocumentUriUsingTree(tree, rootId)
        return DocumentsContract.createDocument(resolver, parent, mimeType, name)
            ?: throw IOException("The selected provider could not create a download document")
    }

    override fun openOutputStream(uri: Uri): OutputStream? = resolver.openOutputStream(uri, "w")

    override fun rename(uri: Uri, name: String): Uri? =
        DocumentsContract.renameDocument(resolver, uri, name)

    override fun delete(uri: Uri): Boolean = DocumentsContract.deleteDocument(resolver, uri)

    private companion object {
        const val FOLDER_URI = "folder_uri"
        const val PERMISSION_FLAGS =
            android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION or
                android.content.Intent.FLAG_GRANT_WRITE_URI_PERMISSION
    }
}

internal fun uniqueDownloadName(name: String, existing: Set<String>): String {
    if (name !in existing && partialDownloadName(name) !in existing && "$name.part" !in existing) {
        return name
    }
    val dot = name.lastIndexOf('.')
    val stem = if (dot > 0) name.substring(0, dot) else name
    val extension = if (dot > 0) name.substring(dot) else ""
    var suffix = 2
    while (true) {
        val candidate = "$stem ($suffix)$extension"
        if (
            candidate !in existing &&
            partialDownloadName(candidate) !in existing &&
            "$candidate.part" !in existing
        ) {
            return candidate
        }
        suffix++
    }
}

private fun partialDownloadName(name: String): String {
    val dot = name.lastIndexOf('.')
    return if (dot > 0) {
        "${name.substring(0, dot)}.part${name.substring(dot)}"
    } else {
        "$name.part"
    }
}

