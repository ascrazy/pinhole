package app.osmcompanion

import android.content.Intent
import android.os.Bundle
import dev.rune.RuneActivity

/** Rune's activity, whose photo picker also asks to keep each photo's location. */
class CompanionActivity : RuneActivity() {
    override fun startActivityForResult(intent: Intent, requestCode: Int, options: Bundle?) {
        if (intent.action == "android.provider.action.PICK_IMAGES") {
            // MediaStore.EXTRA_REQUEST_LOCATION_METADATA_ACCESS. Older Android versions ignore it
            // and remove the location.
            intent.putExtra("android.provider.extra.REQUEST_LOCATION_METADATA_ACCESS", true)
        }
        super.startActivityForResult(intent, requestCode, options)
    }
}
