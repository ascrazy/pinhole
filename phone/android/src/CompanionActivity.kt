package app.osmcompanion

import android.content.ActivityNotFoundException
import android.content.Intent
import android.os.Bundle
import dev.rune.RuneActivity

/**
 * Rune's activity, whose photo picker also asks to keep each photo's location, and which shares with
 * ChatGPT.
 */
class CompanionActivity : RuneActivity() {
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
}
