package io.github.sonicated.swanndvrviewer

import android.app.NotificationManager
import android.content.Context
import android.os.SystemClock
import androidx.lifecycle.Lifecycle
import androidx.test.core.app.ActivityScenario
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import java.io.File
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class DownloadServiceTest {
    @Test
    fun downloadCompletesAfterActivityMovesToBackground() = runBlocking {
        val application = ApplicationProvider.getApplicationContext<ViewerApplication>()
        val originalRunner = application.container.downloadRunner
        val started = CompletableDeferred<Unit>()
        val finish = CompletableDeferred<Unit>()
        application.container.downloadRunner = DownloadTaskRunner { _, _, onProgress ->
            onProgress(500u)
            started.complete(Unit)
            finish.await()
        }

        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                scenario.onActivity {
                    DownloadService.enqueue(it, "test-recording", DownloadFormat.MP4)
                }
                withTimeout(TimeUnit.SECONDS.toMillis(10)) { started.await() }
                scenario.moveToState(Lifecycle.State.CREATED)
                finish.complete(Unit)
                waitForNotification(
                    application,
                    application.getString(R.string.download_complete),
                )
            }
        } finally {
            application.container.downloadRunner = originalRunner
        }
    }

    @Test
    fun cancellingFromNotificationCancelsTheDownloadWorker() = runBlocking {
        val application = ApplicationProvider.getApplicationContext<ViewerApplication>()
        val originalRunner = application.container.downloadRunner
        val started = CompletableDeferred<Unit>()
        val cancelled = CompletableDeferred<Unit>()
        val partialFile = File(application.cacheDir, "service-download-test.part")
        application.container.downloadRunner = DownloadTaskRunner { _, _, onProgress ->
            partialFile.writeText("partial")
            onProgress(100u)
            started.complete(Unit)
            try {
                awaitCancellation()
            } finally {
                partialFile.delete()
                cancelled.complete(Unit)
            }
        }

        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                scenario.onActivity {
                    DownloadService.enqueue(it, "test-recording", DownloadFormat.MP4)
                }
                withTimeout(TimeUnit.SECONDS.toMillis(10)) { started.await() }
                val manager = application.getSystemService(NotificationManager::class.java)
                val notification = manager.activeNotifications
                    .firstOrNull { it.notification.actions?.isNotEmpty() == true }
                assertNotNull("Download notification did not expose a cancel action", notification)
                notification!!.notification.actions[0].actionIntent.send()
                withTimeout(TimeUnit.SECONDS.toMillis(10)) { cancelled.await() }
                assertTrue("Cancellation left a partial file", !partialFile.exists())
                waitForNotification(
                    application,
                    application.getString(R.string.download_cancelled),
                )
            }
        } finally {
            application.container.downloadRunner = originalRunner
        }
    }

    private suspend fun waitForNotification(context: Context, expectedTitle: String) {
        val manager = context.getSystemService(NotificationManager::class.java)
        withTimeout(TimeUnit.SECONDS.toMillis(10)) {
            while (manager.activeNotifications.none {
                    it.notification.extras.getCharSequence("android.title") == expectedTitle
                }
            ) {
                SystemClock.sleep(25)
            }
        }
        assertTrue(
            manager.activeNotifications.any {
                it.notification.extras.getCharSequence("android.title") == expectedTitle
            },
        )
    }
}
