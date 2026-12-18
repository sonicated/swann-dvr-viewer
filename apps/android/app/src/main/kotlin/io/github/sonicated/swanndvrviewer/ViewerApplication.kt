package io.github.sonicated.swanndvrviewer

import android.app.Application
import androidx.lifecycle.ProcessLifecycleOwner
import io.github.sonicated.swanndvrviewer.core.Core
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import java.io.File

internal fun interface DownloadTaskRunner {
    suspend fun run(recordingId: String, format: DownloadFormat, onProgress: (UInt) -> Unit)
}

class ViewerApplication : Application() {
    internal lateinit var container: AppContainer
        private set

    override fun onCreate() {
        super.onCreate()
        container = AppContainer(this)
        ProcessLifecycleOwner.get().lifecycle.addObserver(container.repository)
    }
}

internal class AppContainer(application: Application) {
    val downloads = SafDownloadDestination(application)
    val repository = CoreRepository(
        Core(
            application.filesDir.absolutePath,
            File(application.filesDir, "logs").absolutePath,
            KeystoreSecretStore(application),
        ),
    )
    var downloadRunner = DownloadTaskRunner { recordingId, format, onProgress ->
        repository.download(downloads, recordingId, format, onProgress)
    }
}
