package me.ascrazy.pinhole

import android.app.Activity
import android.app.ActivityManager
import android.app.ActivityOptions
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.SurfaceView
import dev.rune.RuneActivity

private var checkedExit = false

/**
 * Rune's activity, whose photo picker also asks to keep each photo's location, whose links open over
 * the app, and which shares with ChatGPT.
 */
class PinholeActivity : RuneActivity() {
    private external fun startDiagnostics(root: String, sdk: Int)
    private external fun previousExit(reason: Int, at: Long)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Keeps the last picture while something covers the app. Otherwise it is black for a moment
        // when that slides away.
        if (Build.VERSION.SDK_INT >= 34) {
            runeView.setSurfaceLifecycle(SurfaceView.SURFACE_LIFECYCLE_FOLLOWS_ATTACHMENT)
        }
        startDiagnostics(noBackupFilesDir.absolutePath, Build.VERSION.SDK_INT)
        if (Build.VERSION.SDK_INT >= 30 && !checkedExit) {
            checkedExit = true
            val manager = getSystemService(ActivityManager::class.java)
            kotlin.concurrent.thread(name = "previous-exit") {
                val exit = runCatching {
                    manager.getHistoricalProcessExitReasons(null, 0, 1).firstOrNull()
                }.getOrNull()
                if (exit != null) previousExit(exit.reason, exit.timestamp)
            }
        }
        Work.watch(this)
        Device.watch(this)
        Position.watch(this)
    }

    override fun onStart() {
        super.onStart()
        Work.appears(this)
        Position.appears(this)
    }

    override fun onStop() {
        super.onStop()
        Work.disappears(this)
        Position.disappears()
    }

    /** This app asks Android for the mapper's position, and for notifications. */
    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == Position.REQUEST) Position.answered(this) else Work.showAgain()
    }

    override fun startActivityForResult(intent: Intent, requestCode: Int, options: Bundle?) {
        if (intent.action == "android.provider.action.PICK_IMAGES") {
            // MediaStore.EXTRA_REQUEST_LOCATION_METADATA_ACCESS. Older Android versions ignore it
            // and remove the location.
            intent.putExtra("android.provider.extra.REQUEST_LOCATION_METADATA_ACCESS", true)
        }
        if (intent.action == Intent.ACTION_CHOOSER && askChatGpt(intent, requestCode, options)) {
            return
        }
        super.startActivityForResult(intent, requestCode, options)
    }

    /**
     * Web pages slide in like the app's own, as a Custom Tab: the mapper's browser shows them, with
     * its passwords and cookies, and this app cannot see what happens there. Browsers without
     * Custom Tabs ignore all of this and open the page as usual.
     */
    override fun startActivity(intent: Intent, options: Bundle?) {
        if (intent.action != Intent.ACTION_VIEW || intent.scheme !in listOf("https", "http")) {
            return super.startActivity(intent, options)
        }
        // No other page that this app opens has this path. See download_page in src/server.rs.
        if (intent.data?.path == "/app/" && askObtainium(intent.data)) return
        SignIn.leaves(this)
        // The names are those of androidx.browser's CustomTabsIntent. The session has to be there,
        // even without one.
        intent.putExtras(Bundle().apply { putBinder("$TABS.SESSION", null) })
        intent.putExtra("$TABS.TOOLBAR_COLOR", getColor(resource("page", "color")))
        intent.putExtra("$TABS.EXIT_ANIMATION_BUNDLE", slide("page_back", "page_out"))
        super.startActivity(intent, slide("page_in", "page_behind"))
    }

    /**
     * Opens ChatGPT instead of the list of all apps. "Ask in ChatGPT" is the only thing that this app
     * shares. False if ChatGPT is not installed, or does not take what is shared.
     */
    private fun askChatGpt(chooser: Intent, requestCode: Int, options: Bundle?): Boolean {
        @Suppress("DEPRECATION") // The new one needs Android 13.
        val shared = chooser.getParcelableExtra<Intent>(Intent.EXTRA_INTENT) ?: return false
        val direct = Intent(shared)
            .setPackage("com.openai.chatgpt")
            // As an app of its own, between which and this one the mapper can switch.
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        return try {
            super.startActivityForResult(direct, requestCode, options)
            true
        } catch (_: ActivityNotFoundException) {
            false
        }
    }

    /**
     * Opens this app in Obtainium, where the mapper can update it, instead of the [page] with the download.
     * False if something else has installed it, such as a browser.
     */
    private fun askObtainium(page: Uri?): Boolean {
        val installer = installer() ?: return false
        // There is one from F-Droid, too, with more behind this name.
        if (!installer.startsWith("dev.imranr.obtainium")) return false
        val ways = listOf(
            // From Obtainium 1.7.5 on.
            Intent(Intent.ACTION_SHOW_APP_INFO).putExtra(Intent.EXTRA_PACKAGE_NAME, packageName),
            // Opens the app if it was added with this address, and otherwise offers to add it.
            Intent(Intent.ACTION_VIEW, Uri.parse("obtainium://add/$page")),
        )
        for (way in ways) {
            try {
                // As an app of its own, like ChatGPT above.
                super.startActivity(way.setPackage(installer).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), null)
                return true
            } catch (_: ActivityNotFoundException) {
                continue
            }
        }
        return false
    }

    /** The app that has installed this version of ours. Android lets us see that one. */
    private fun installer(): String? =
        if (Build.VERSION.SDK_INT >= 30) {
            packageManager.getInstallSourceInfo(packageName).installingPackageName
        } else {
            @Suppress("DEPRECATION")
            packageManager.getInstallerPackageName(packageName)
        }

    private companion object {
        const val TABS = "android.support.customtabs.extra"
    }
}

/**
 * Receives the link with which signing in ends, and hands it to the app, which closes the web page
 * above it. Without this step, the browser would choose how that looks.
 */
class ReturnActivity : Activity() {
    /** Android only lets an activity that is in front choose the animation. */
    override fun onResume() {
        super.onResume()
        startActivity(Intent(Intent.ACTION_VIEW, intent.data, this, PinholeActivity::class.java))
        // Android puts the app on top of the page at once, so the app pushes it out instead of
        // coming from behind.
        @Suppress("DEPRECATION")
        overridePendingTransition(resource("page_push", "anim"), resource("page_out", "anim"))
        finish()
    }
}

private fun Context.slide(enter: String, exit: String): Bundle =
    ActivityOptions.makeCustomAnimation(this, resource(enter, "anim"), resource(exit, "anim"))
        .toBundle()

/** Rune's build does not make an R class. */
internal fun Context.resource(name: String, type: String) =
    resources.getIdentifier(name, type, packageName)
