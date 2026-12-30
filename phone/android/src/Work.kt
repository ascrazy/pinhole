package me.ascrazy.pinhole

import android.annotation.TargetApi
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Handler
import android.os.Looper
import kotlin.concurrent.thread

private const val JOB = 1
private const val NOTIFICATION = 1
private const val CHANNEL = "uploads"

/** Android drops notifications that change more often than a few times a second. */
private const val PAUSE = 500L

/** What src/background.rs says about the work. */
internal class Progress(packed: Long) {
    val left = (packed and 0xffff).toInt()
    val done = (packed shr 16 and 0xffff).toInt()
    val percent = (packed shr 32 and 0xff).toInt()
    val isStuck = packed shr 40 and 1 == 1L
    val reading = (packed shr 41 and 0xffff).toInt()
    val isDone = left == 0 && reading == 0
}

/**
 * Keeps a job running while there are photos to upload or to read, so that Android lets the app go on
 * when another one is on the screen. Rust does the work. Android only allows such a job from version
 * 14 on; before that, the work goes on when the app is opened again.
 *
 * Everything but the waiting happens on the main thread.
 */
internal object Work {
    private val main = Handler(Looper.getMainLooper())
    private var isWatching = false
    private var progress = Progress(0)

    /** Where the job is running. */
    private var job: WorkJob? = null

    /** Whether Android has the job, and starts it when there is a network. */
    private var isPlanned = false
    private var isVisible = false

    /** Waits until something has changed since [seen]. */
    private external fun next(seen: Long): Long

    /** Forgets earlier failures. */
    private external fun hope()

    /** This Android has no such jobs, so the app says that it has to stay open. */
    private external fun onlyInFront()

    /** Rust has to be loaded. */
    fun watch(context: Context) {
        if (Build.VERSION.SDK_INT < 34) return onlyInFront()
        if (isWatching) return
        isWatching = true
        val app = context.applicationContext
        thread(name = "work", isDaemon = true) {
            var seen = 0L
            while (true) {
                seen = next(seen)
                val news = Progress(seen)
                main.post { hear(app, news) }
                Thread.sleep(PAUSE)
            }
        }
    }

    fun appears(context: Context) {
        isVisible = true
        // One that Android has put off for long starts at once.
        isPlanned = false
        plan(context)
    }

    fun disappears() {
        isVisible = false
    }

    /** Android has dropped the notification for as long as it was not allowed to show any. */
    fun showAgain() {
        job?.show(progress)
    }

    private fun hear(context: Context, news: Progress) {
        progress = news
        val running = job ?: return plan(context)
        when {
            news.isDone -> end(running, again = false)
            news.isStuck -> end(running, again = true)
            else -> running.show(news)
        }
    }

    private fun end(running: WorkJob, again: Boolean) {
        job = null
        running.end(again)
    }

    /** Android only takes such a job while the app is on the screen. */
    private fun plan(context: Context) {
        if (Build.VERSION.SDK_INT < 34 || !isVisible || isPlanned || job != null) return
        if (progress.isDone || progress.isStuck) return
        val info = JobInfo.Builder(JOB, ComponentName(context, WorkJob::class.java))
            .setUserInitiated(true)
            .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
            .build()
        val scheduler = context.getSystemService(JobScheduler::class.java)
        isPlanned = scheduler.schedule(info) == JobScheduler.RESULT_SUCCESS
    }

    /** False if there is nothing to do, or if Android has closed the app in the meantime. */
    fun starts(started: WorkJob): Boolean {
        isPlanned = false
        if (!isWatching || progress.isDone) return false
        job = started
        hope()
        started.show(progress)
        return true
    }

    /** Android stops the job, for example without a network. True to get it back later. */
    fun stops(): Boolean {
        job = null
        isPlanned = !progress.isDone
        return isPlanned
    }
}

@TargetApi(34)
class WorkJob : JobService() {
    private var parameters: JobParameters? = null

    override fun onStartJob(parameters: JobParameters): Boolean {
        this.parameters = parameters
        return Work.starts(this)
    }

    override fun onStopJob(parameters: JobParameters): Boolean = Work.stops()

    fun end(again: Boolean) = jobFinished(parameters, again)

    /**
     * Android wants a notification for every such job, but only shows it if the mapper allows that. The
     * panel with the new photos offers it once. Without it, the job is only in Android's list of active
     * apps, and does the same.
     */
    internal fun show(progress: Progress) {
        val name = "Uploading and reading photos"
        val total = progress.done + progress.left
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, name, NotificationManager.IMPORTANCE_LOW),
        )
        val open = Intent(this, PinholeActivity::class.java)
            .setAction(Intent.ACTION_MAIN)
            .addCategory(Intent.CATEGORY_LAUNCHER)
        val notification = Notification.Builder(this, CHANNEL)
            .setSmallIcon(resource("icon_one_colour", "drawable"))
            .setContentTitle(
                when {
                    progress.left > 0 -> "Uploading photo ${progress.done + 1} of $total"
                    progress.reading == 1 -> "Reading 1 photo"
                    else -> "Reading ${progress.reading} photos"
                },
            )
            .setProgress(total * 100, progress.done * 100 + progress.percent, progress.left == 0)
            .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .build()
        val policy = JOB_END_NOTIFICATION_POLICY_REMOVE
        setNotification(parameters!!, NOTIFICATION, notification, policy)
    }
}
