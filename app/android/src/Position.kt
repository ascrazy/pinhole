package me.ascrazy.pinhole

import android.Manifest.permission.ACCESS_COARSE_LOCATION
import android.Manifest.permission.ACCESS_FINE_LOCATION
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import java.lang.ref.WeakReference
import kotlin.concurrent.thread

/**
 * Says where the mapper is while the page with places around them is open. src/location.rs asks for it. Everything
 * here happens on the main thread, except for waiting.
 */
internal object Position : LocationListener {
    /** No other request of this app has this number. */
    const val REQUEST = 7301

    private const val MILLISECONDS = 2000L
    private const val METRES = 3f
    /** Afterwards, the app goes on without it. Inside a house, it can take long. */
    private const val PATIENCE = 10_000L
    /** An older position can be where the mapper was before a ride. */
    private const val RECENT = 5 * 60 * 1_000_000_000L

    /** The app stands still behind Android's question, so the page has to be there before. */
    private const val SLIDE = 500L

    private val main = Handler(Looper.getMainLooper())
    private val giveUp = Runnable { missing(false) }
    private var activity = WeakReference<Activity>(null)
    private var manager: LocationManager? = null
    private var isWaiting = false
    private var isWanted = false
    private var isAsking = false
    private var isListening = false

    /** Returns once the app wants something else: to know where the mapper is, or not any more. */
    private external fun waitForWish(): Boolean

    private external fun found(lat: Double, lon: Double, metres: Float)

    private external fun missing(isRefused: Boolean)

    /** Rust has to be loaded. */
    fun watch(activity: Activity) {
        this.activity = WeakReference(activity)
        // An activity that is gone never hears the answer.
        isAsking = false
        if (isWaiting) return
        isWaiting = true
        thread(name = "position", isDaemon = true) {
            while (true) {
                val wanted = waitForWish()
                main.post { want(wanted) }
            }
        }
    }

    private fun want(wanted: Boolean) {
        isWanted = wanted
        if (!wanted) return stop()
        val activity = activity.get() ?: return missing(false)
        if (isAllowed(activity)) return listen(activity)
        if (isAsking) return
        isAsking = true
        main.postDelayed({ ask(activity) }, SLIDE)
    }

    private fun ask(activity: Activity) {
        // The page is closed again already.
        if (!isWanted || activity.isDestroyed) {
            isAsking = false
            return
        }
        // Android shows no question any more once the mapper has refused twice, and answers itself.
        activity.requestPermissions(arrayOf(ACCESS_FINE_LOCATION, ACCESS_COARSE_LOCATION), REQUEST)
    }

    /** The mapper has answered, or something came in between. */
    fun answered(activity: Activity) {
        isAsking = false
        if (!isWanted) return
        if (isAllowed(activity)) listen(activity) else missing(true)
    }

    /** The app is on the screen again. Meanwhile, the mapper may have allowed it in Android's settings. */
    fun appears(activity: Activity) {
        if (isWanted && !isListening && isAllowed(activity)) listen(activity)
    }

    /** Nobody looks at the map. */
    fun disappears() = stop()

    private fun isAllowed(context: Context) =
        listOf(ACCESS_FINE_LOCATION, ACCESS_COARSE_LOCATION)
            .any { context.checkSelfPermission(it) == PERMISSION_GRANTED }

    @SuppressLint("MissingPermission") // Only called once it is allowed.
    private fun listen(context: Context) {
        stop()
        val manager = context.applicationContext.getSystemService(LocationManager::class.java)
        this.manager = manager
        // Only those that are on, and that this app may use.
        val on = manager.getProviders(true)
        val best = listOf("fused").filter { it in on }.ifEmpty {
            listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER).filter { it in on }
        }
        if (best.isEmpty()) return missing(false)
        isListening = true
        main.postDelayed(giveUp, PATIENCE)
        best.forEach { manager.requestLocationUpdates(it, MILLISECONDS, METRES, this, Looper.getMainLooper()) }
        val now = SystemClock.elapsedRealtimeNanos()
        on.mapNotNull { manager.getLastKnownLocation(it) }
            .filter { now - it.elapsedRealtimeNanos < RECENT }
            .maxByOrNull { it.elapsedRealtimeNanos }
            ?.let { onLocationChanged(it) }
    }

    private fun stop() {
        main.removeCallbacks(giveUp)
        if (!isListening) return
        isListening = false
        manager?.removeUpdates(this)
    }

    override fun onLocationChanged(location: Location) {
        main.removeCallbacks(giveUp)
        found(location.latitude, location.longitude, if (location.hasAccuracy()) location.accuracy else 0f)
    }

    // Android 10 calls these, and has nothing itself that they could do.
    override fun onProviderEnabled(provider: String) = Unit

    override fun onProviderDisabled(provider: String) = Unit

    @Deprecated("Only Android 10 calls it")
    override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) = Unit
}
