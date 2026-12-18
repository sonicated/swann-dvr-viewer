package io.github.sonicated.swanndvrviewer

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.util.Log
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import io.github.sonicated.swanndvrviewer.core.DownloadFormat
import java.util.concurrent.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

class DownloadService : Service() {
    private val serviceScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val notificationManager by lazy {
        getSystemService(NotificationManager::class.java)
    }
    private var downloadJob: Job? = null
    private var latestStartId = 0

    override fun onCreate() {
        super.onCreate()
        notificationManager.createNotificationChannel(
            NotificationChannel(
                CHANNEL_ID,
                getString(R.string.download_notification_channel),
                NotificationManager.IMPORTANCE_LOW,
            ),
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        latestStartId = startId
        if (intent?.action == ACTION_CANCEL) {
            downloadJob?.cancel()
            return START_NOT_STICKY
        }
        if (downloadJob?.isActive == true) {
            notificationManager.notify(
                NOTIFICATION_ID,
                finishedNotification(R.string.download_already_running),
            )
            return START_NOT_STICKY
        }
        val recordingId = intent?.getStringExtra(EXTRA_RECORDING_ID)
        val formatName = intent?.getStringExtra(EXTRA_FORMAT)
        val format = DownloadFormat.values().firstOrNull { it.name == formatName }
        if (recordingId == null || format == null) {
            Log.w(TAG, "Ignoring download request with missing or invalid parameters")
            stopSelf(startId)
            return START_NOT_STICKY
        }

        startForegroundCompat(progressNotification(0u))
        val container = (application as ViewerApplication).container
        downloadJob = serviceScope.launch {
            try {
                container.downloadRunner.run(recordingId, format) {
                    notificationManager.notify(NOTIFICATION_ID, progressNotification(it))
                }
                notificationManager.notify(NOTIFICATION_ID, finishedNotification(R.string.download_complete))
            } catch (_: CancellationException) {
                notificationManager.notify(NOTIFICATION_ID, finishedNotification(R.string.download_cancelled))
            } catch (_: Exception) {
                notificationManager.notify(NOTIFICATION_ID, finishedNotification(R.string.download_failed))
            } finally {
                stopForeground(STOP_FOREGROUND_DETACH)
                stopSelfResult(latestStartId)
            }
        }
        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        downloadJob?.cancel()
        serviceScope.cancel()
        super.onDestroy()
    }

    private fun startForegroundCompat(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun progressNotification(progress: UInt): Notification =
        Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle(getString(R.string.download_in_progress))
            .setContentText(getString(R.string.download_progress, progress.toInt() / 10))
            .setProgress(1000, progress.toInt(), false)
            .setOngoing(true)
            .addAction(
                0,
                getString(R.string.cancel),
                PendingIntent.getService(
                    this,
                    NOTIFICATION_ID,
                    Intent(this, DownloadService::class.java).setAction(ACTION_CANCEL),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                ),
            )
            .build()

    private fun finishedNotification(messageId: Int): Notification =
        Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.stat_sys_download_done)
            .setContentTitle(getString(messageId))
            .setAutoCancel(true)
            .build()

    companion object {
        private const val ACTION_START = "io.github.sonicated.swanndvrviewer.DOWNLOAD"
        private const val ACTION_CANCEL = "io.github.sonicated.swanndvrviewer.CANCEL_DOWNLOAD"
        private const val EXTRA_RECORDING_ID = "recording_id"
        private const val EXTRA_FORMAT = "format"
        private const val CHANNEL_ID = "downloads"
        private const val NOTIFICATION_ID = 7301
        private const val TAG = "DownloadService"

        fun enqueue(context: Context, recordingId: String, format: DownloadFormat) {
            val intent = Intent(context, DownloadService::class.java)
                .setAction(ACTION_START)
                .putExtra(EXTRA_RECORDING_ID, recordingId)
                .putExtra(EXTRA_FORMAT, format.name)
            context.startForegroundService(intent)
        }
    }
}
