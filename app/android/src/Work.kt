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
private const val SEND_JOB = 2
private const val NOTIFICATION = 1
private const val CHANNEL = "uploads"

/** Android drops notifications that change more often than a few times a second. */
private const val PAUSE = 500L

/** What src/background.rs says about the work. */
internal class Progress(packed: Long) {
    val left = (packed and 0xffff).toInt()
    val done = (packed shr 16 and 0xffff).toInt()
    val isStuck = packed shr 32 and 1 == 1L

    /** Places that are published and not on the map yet. */
    val sending = (packed shr 33 and 0xffff).toInt()
    val cannotSend = packed shr 49 and 1 == 1L
    val isDone = left == 0
}

/**
 * Keeps a job running while there are photos to read, so that Android lets the app go on
 * when another one is on the screen. Rust does the work. Android only allows such a job from version
 * 14 on; before that, the work goes on when the app is opened again.
 *
 * Another, short one does the same for places that the mapper has published. It works on all versions, and
 * needs no notification.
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

    /** The same for the job that sends. */
    private var sendJob: SendJob? = null
    private var isSendPlanned = false

    /** Waits until something has changed since [seen]. */
    private external fun next(seen: Long): Long

    /** The same, without waiting. */
    private external fun now(): Long

    private external fun jobState(publishing: Boolean, active: Boolean)

    /** Forgets earlier failures. */
    private external fun hope()

    /** Sends what is published, without waiting for the next try. */
    private external fun sendAgain()

    /** This Android has no such jobs, so the app says that it has to stay open. */
    private external fun onlyInFront()

    /** Rust has to be loaded. */
    fun watch(context: Context) {
        if (Build.VERSION.SDK_INT < 34) onlyInFront()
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

    fun disappears(context: Context) {
        isVisible = false
        // The app is stopped soon, and what was tapped a moment ago is not in the news yet.
        progress = Progress(now())
        planToSend(context.applicationContext)
    }

    /** Android has dropped the notification for as long as it was not allowed to show any. */
    fun showAgain() {
        job?.show(progress)
    }

    private fun hear(context: Context, news: Progress) {
        progress = news
        hearOfSending(context)
        val running = job ?: return plan(context)
        when {
            news.isDone -> end(running, again = false)
            news.isStuck -> end(running, again = true)
            else -> running.show(news)
        }
    }

    private fun hearOfSending(context: Context) {
        val running = sendJob ?: return planToSend(context)
        if (progress.sending > 0 && !progress.cannotSend) return
        sendJob = null
        // With a rest that gets longer each time, and once there is a network.
        isSendPlanned = progress.sending > 0
        jobState(true, false)
        running.end(isSendPlanned)
    }

    /** As long as the app is on the screen, it needs no job. */
    private fun planToSend(context: Context) {
        if (isVisible || isSendPlanned || sendJob != null || progress.sending == 0) return
        val info = { isUrgent: Boolean ->
            JobInfo.Builder(SEND_JOB, ComponentName(context, SendJob::class.java))
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .apply { if (isUrgent && Build.VERSION.SDK_INT >= 31) setExpedited(true) }
                .build()
        }
        val scheduler = context.getSystemService(JobScheduler::class.java)
        // Android allows only so many urgent ones a day.
        isSendPlanned = listOf(true, false).any {
            scheduler.schedule(info(it)) == JobScheduler.RESULT_SUCCESS
        }
    }

    /** False if there is nothing to send, or if Android has closed the app in the meantime. */
    fun startsToSend(started: SendJob): Boolean {
        isSendPlanned = false
        if (!isWatching) return false
        progress = Progress(now())
        if (progress.sending == 0) return false
        jobState(true, true)
        sendJob = started
        sendAgain()
        return true
    }

    /** Android stops the job, for example without a network. True to get it back later. */
    fun stopsToSend(): Boolean {
        if (sendJob != null) jobState(true, false)
        sendJob = null
        isSendPlanned = progress.sending > 0
        return isSendPlanned
    }

    private fun end(running: WorkJob, again: Boolean) {
        job = null
        jobState(false, false)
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
        jobState(false, true)
        job = started
        hope()
        started.show(progress)
        return true
    }

    /** Android stops the job, for example without a network. True to get it back later. */
    fun stops(): Boolean {
        if (job != null) jobState(false, false)
        job = null
        isPlanned = !progress.isDone
        return isPlanned
    }
}

/**
 * Lets the app send what the mapper has published right before they left it. If Android has closed the app by
 * then, that goes on when it is opened again.
 */
class SendJob : JobService() {
    private var parameters: JobParameters? = null

    override fun onStartJob(parameters: JobParameters): Boolean {
        this.parameters = parameters
        return Work.startsToSend(this)
    }

    override fun onStopJob(parameters: JobParameters): Boolean = Work.stopsToSend()

    fun end(again: Boolean) = jobFinished(parameters, again)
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
        val name = "Reading photos"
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
                if (total == 1) "Reading 1 photo" else "${progress.done} of $total photos are ready",
            )
            // Until the first one is ready, there is nothing to measure.
            .setProgress(total, progress.done, progress.done == 0)
            .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .build()
        val policy = JOB_END_NOTIFICATION_POLICY_REMOVE
        setNotification(parameters!!, NOTIFICATION, notification, policy)
    }
}
