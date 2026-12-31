package me.ascrazy.pinhole

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.IBinder
import kotlin.concurrent.thread

private const val NOTIFICATION = 2
private const val CHANNEL = "sign-in"

/** What src/chatgpt/sign_in.rs says about signing in with ChatGPT. */
internal object SignIn {
    /** Whether the app waits for the browser to come back to a port of this phone. */
    external fun waits(): Boolean

    /** Returns once it does not wait any more. */
    external fun waitUntilOver()

    /** The browser opens now, and covers the app. Android only starts a service before that. */
    fun leaves(context: Context) {
        if (waits()) context.startForegroundService(Intent(context, SignInService::class.java))
    }
}

/**
 * Keeps the app awake while the browser is in front. Android would freeze it otherwise, and the browser
 * would wait for it without end. The service does nothing else, and stops with the sign-in.
 */
class SignInService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Signing in", NotificationManager.IMPORTANCE_LOW),
        )
        val open = Intent(this, PinholeActivity::class.java)
            .setAction(Intent.ACTION_MAIN)
            .addCategory(Intent.CATEGORY_LAUNCHER)
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(resource("icon_one_colour", "drawable"))
            .setContentTitle("Waiting for your browser")
            .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .build()
        startForeground(NOTIFICATION, notification)
        thread(name = "sign-in", isDaemon = true) {
            SignIn.waitUntilOver()
            // Not if another sign-in has started it again.
            stopSelf(startId)
        }
        return START_NOT_STICKY
    }
}
