package io.github.sonicated.swanndvrviewer

import android.content.Context
import android.net.Uri
import android.os.ParcelFileDescriptor
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import io.github.sonicated.swanndvrviewer.core.DownloadListener
import io.github.sonicated.swanndvrviewer.core.DownloadOutcome
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class SafDownloadDestinationTest {
    @Test
    fun savesAndUsesASuffixInsteadOfOverwriting() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val documents = FakeSafDocuments(context)
        try {
            val destination = SafDownloadDestination(context, documents)
            val tree = Uri.parse("content://saf-test/tree/root")
            val starter = writingStarter(byteArrayOf(1, 2, 3))

            val first = destination.downloadTo(
                tree,
                "Camera.mp4",
                DownloadFormat.MP4,
                starter,
            )
            val second = destination.downloadTo(
                tree,
                "Camera.mp4",
                DownloadFormat.MP4,
                starter,
            )

            assertEquals("Camera.mp4", documents.displayName(first))
            assertEquals("Camera (2).mp4", documents.displayName(second))
            assertArrayEquals(byteArrayOf(1, 2, 3), documents.bytes(first))
        } finally {
            documents.close()
        }
    }

    @Test
    fun savesWhenProviderRequiresTheMimeExtensionInTheDocumentName() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val documents = FakeSafDocuments(context, appendMimeExtension = true)
        try {
            val destination = SafDownloadDestination(context, documents)
            val tree = Uri.parse("content://saf-test/tree/root")
            val file = destination.downloadTo(
                tree,
                "Camera.mp4",
                DownloadFormat.MP4,
                writingStarter(byteArrayOf(1, 2, 3)),
            )

            assertEquals("Camera.mp4", documents.displayName(file))
            assertArrayEquals(byteArrayOf(1, 2, 3), documents.bytes(file))
        } finally {
            documents.close()
        }
    }

    @Test
    fun cancellationRemovesThePartialDocument() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val documents = FakeSafDocuments(context)
        try {
            val destination = SafDownloadDestination(context, documents)
            val tree = Uri.parse("content://saf-test/tree/root")
            val started = CountDownLatch(1)
            val job = CoroutineScope(Dispatchers.IO).async {
                try {
                    destination.downloadTo(
                        tree,
                        "Camera.mp4",
                        DownloadFormat.MP4,
                        SafDownloadStarter { fd, listener ->
                            val descriptor = ParcelFileDescriptor.adoptFd(fd)
                            started.countDown()
                            object : SafDownloadHandle {
                                override fun cancel() {
                                    descriptor.close()
                                    listener.onFinished(
                                        DownloadOutcome.Cancelled("cancelled by test"),
                                    )
                                }

                                override fun close() = descriptor.close()
                            }
                        },
                    )
                } catch (_: CancellationException) {
                    null
                }
            }

            assertTrue("download did not start", started.await(10, TimeUnit.SECONDS))
            job.cancelAndJoin()
            assertTrue(documents.childNames(tree).isEmpty())
        } finally {
            documents.close()
        }
    }

    private fun writingStarter(bytes: ByteArray) = SafDownloadStarter { fd, listener ->
        val descriptor = ParcelFileDescriptor.adoptFd(fd)
        ParcelFileDescriptor.AutoCloseOutputStream(descriptor).use { it.write(bytes) }
        listener.onFinished(DownloadOutcome.Saved)
        object : SafDownloadHandle {
            override fun cancel() = Unit
            override fun close() = Unit
        }
    }

    private class FakeSafDocuments(
        context: Context,
        private val appendMimeExtension: Boolean = false,
    ) : SafDocumentApi, AutoCloseable {
        private val root = File(context.cacheDir, "saf-test-${UUID.randomUUID()}").apply {
            check(mkdirs())
        }
        private val files = mutableMapOf<String, Pair<String, File>>()

        override fun childNames(tree: Uri): Set<String> =
            files.values.mapTo(mutableSetOf()) { it.first }

        override fun createDocument(tree: Uri, name: String, mimeType: String): Uri {
            val mimeExtension = when (mimeType) {
                "video/mp4" -> ".mp4"
                "video/avc" -> ".h264"
                else -> ""
            }
            val createdName = if (
                appendMimeExtension &&
                mimeExtension.isNotEmpty() &&
                !name.endsWith(mimeExtension, ignoreCase = true)
            ) {
                name + mimeExtension
            } else {
                name
            }
            if (files.values.any { it.first == createdName }) {
                throw IOException("document already exists: $createdName")
            }
            val file = File(root, createdName)
            check(file.createNewFile())
            val uri = Uri.parse("content://saf-test/document/${Uri.encode(createdName)}")
            files[uri.toString()] = createdName to file
            return uri
        }

        override fun displayName(uri: Uri): String =
            files[uri.toString()]?.first ?: throw IOException("missing test document")

        override fun openSeekableDescriptor(uri: Uri): ParcelFileDescriptor? {
            val file = files[uri.toString()]?.second ?: throw IOException("missing test document")
            return ParcelFileDescriptor.open(
                file,
                ParcelFileDescriptor.MODE_READ_WRITE or ParcelFileDescriptor.MODE_TRUNCATE,
            )
        }

        override fun openOutputStream(uri: Uri) =
            files[uri.toString()]?.second?.outputStream()

        override fun rename(uri: Uri, name: String): Uri? {
            if (files.values.any { it.first == name }) return null
            val (oldName, file) = files.remove(uri.toString()) ?: return null
            val renamed = File(root, name)
            if (!file.renameTo(renamed)) {
                files[uri.toString()] = oldName to file
                return null
            }
            val newUri = Uri.parse("content://saf-test/document/${Uri.encode(name)}")
            files[newUri.toString()] = name to renamed
            return newUri
        }

        override fun delete(uri: Uri): Boolean {
            val (_, file) = files.remove(uri.toString()) ?: return false
            return file.delete()
        }

        fun bytes(uri: Uri): ByteArray =
            files[uri.toString()]?.second?.readBytes() ?: throw IOException("missing test document")

        override fun close() {
            root.deleteRecursively()
        }
    }
}
