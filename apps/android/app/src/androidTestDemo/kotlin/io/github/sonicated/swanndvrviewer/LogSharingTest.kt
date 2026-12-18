package io.github.sonicated.swanndvrviewer

import android.content.Context
import androidx.core.content.FileProvider
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.io.File
import java.util.UUID
import java.util.zip.ZipInputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class LogSharingTest {
    @Test
    fun sharedArchiveOpensThroughFileProviderAndContainsOnlyRedactedLogs() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val logs = File(context.cacheDir, "log-sharing-test-${UUID.randomUUID()}").apply {
            check(mkdirs())
        }
        var archive: File? = null
        try {
            File(logs, "viewer.log").writeText("password=[REDACTED]\n")
            File(logs, "viewer.2025-01-01.log").writeText("authenticated_url=[REDACTED]\n")
            File(logs, "credentials.txt").writeText("must-not-be-shared")

            archive = createLogArchive(context, logs)
            val uri = FileProvider.getUriForFile(
                context,
                "${context.packageName}.fileprovider",
                checkNotNull(archive),
            )
            val entries = mutableMapOf<String, String>()
            ZipInputStream(checkNotNull(context.contentResolver.openInputStream(uri))).use { zip ->
                while (true) {
                    val entry = zip.nextEntry ?: break
                    entries[entry.name] = zip.readBytes().decodeToString()
                    zip.closeEntry()
                }
            }

            assertEquals(setOf("viewer.log", "viewer.2025-01-01.log"), entries.keys)
            assertTrue(entries.values.all { "[REDACTED]" in it })
            assertTrue(entries.values.none { "must-not-be-shared" in it })
        } finally {
            archive?.delete()
            logs.deleteRecursively()
        }
    }
}
