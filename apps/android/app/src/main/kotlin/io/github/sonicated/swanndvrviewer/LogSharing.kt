package io.github.sonicated.swanndvrviewer

import android.content.Context
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream

internal fun createLogArchive(
    context: Context,
    logDirectory: File = File(context.filesDir, "logs"),
): File {
    val logFiles = logDirectory.listFiles()
        ?.filter { it.isFile && it.name.startsWith("viewer") && it.name.endsWith(".log") }
        ?.sortedBy { it.name }
        ?: throw IOException("Could not read the application log directory")
    if (logFiles.isEmpty()) throw IOException("No log files are available to share")

    val outputDirectory = File(context.cacheDir, "log-exports")
    if (!outputDirectory.isDirectory && !outputDirectory.mkdirs()) {
        throw IOException("Could not create the log export directory")
    }
    val archive = File.createTempFile("swann-logs-", ".zip", outputDirectory)
    var completed = false
    try {
        ZipOutputStream(FileOutputStream(archive).buffered()).use { zip ->
            logFiles.forEach { log ->
                zip.putNextEntry(ZipEntry(log.name))
                log.inputStream().use { it.copyTo(zip) }
                zip.closeEntry()
            }
        }
        completed = true
        return archive
    } finally {
        if (!completed) archive.delete()
    }
}
