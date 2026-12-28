package me.ascrazy.pinhole.phonetest

import android.Manifest
import android.content.ContentUris
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import dev.rune.RuneActivity

/** Rune's activity with two more ways to pick photos. The selection limit says which one is meant. */
class PhotoActivity : RuneActivity() {
    private var waiting: Long? = null

    override fun launchPhotoPicker(requestId: Long, filter: Int, selectionLimit: Int) {
        when (selectionLimit) {
            ASK_FOR_LOCATION -> pickAskingForLocation(requestId)
            FROM_GALLERY -> askThenReadGallery(requestId)
            else -> super.launchPhotoPicker(requestId, filter, selectionLimit)
        }
    }

    /** The system picker with the extra from API 37.1. Older versions ignore it. */
    @Suppress("DEPRECATION")
    private fun pickAskingForLocation(requestId: Long) {
        val intent = Intent("android.provider.action.PICK_IMAGES")
            .setType("image/*")
            .putExtra("android.provider.extra.PICK_IMAGES_MAX", 30)
            .putExtra("android.provider.extra.REQUEST_LOCATION_METADATA_ACCESS", true)
        waiting = requestId
        startActivityForResult(intent, PICK_CODE)
    }

    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        if (requestCode != PICK_CODE) return super.onActivityResult(requestCode, resultCode, data)
        val requestId = waiting ?: return
        waiting = null
        runeView.onPhotoPickActivityResult(requestId, resultCode, data)
    }

    private val imagePermission =
        if (Build.VERSION.SDK_INT >= 33) Manifest.permission.READ_MEDIA_IMAGES
        else Manifest.permission.READ_EXTERNAL_STORAGE

    private fun granted(name: String) = checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED

    private fun askThenReadGallery(requestId: Long) {
        if (granted(imagePermission) && granted(Manifest.permission.ACCESS_MEDIA_LOCATION)) {
            return readGallery(requestId)
        }
        waiting = requestId
        requestPermissions(arrayOf(imagePermission, Manifest.permission.ACCESS_MEDIA_LOCATION), PERMISSION_CODE)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (requestCode != PERMISSION_CODE) {
            return super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        }
        val requestId = waiting ?: return
        waiting = null
        if (granted(Manifest.permission.ACCESS_MEDIA_LOCATION)) readGallery(requestId)
        else runeView.deliverPhotoPickError(requestId, "photo location access was not allowed")
    }

    /** The latest camera photos, asking Android for the original files with their location. */
    private fun readGallery(requestId: Long) {
        val images = MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val uris = ArrayList<Uri>()
        try {
            contentResolver.query(
                images,
                arrayOf(MediaStore.Images.Media._ID),
                "${MediaStore.Images.Media.RELATIVE_PATH} LIKE ?",
                arrayOf("DCIM/%"),
                "${MediaStore.Images.Media.DATE_ADDED} DESC",
            )?.use { rows ->
                while (rows.moveToNext() && uris.size < 15) {
                    uris.add(MediaStore.setRequireOriginal(ContentUris.withAppendedId(images, rows.getLong(0))))
                }
            }
        } catch (e: RuntimeException) {
            return runeView.deliverPhotoPickError(requestId, e.message ?: e.javaClass.simpleName)
        }
        if (uris.isEmpty()) runeView.deliverPhotoPickError(requestId, "no camera photos found")
        else runeView.deliverPhotoPickResult(requestId, uris)
    }

    private companion object {
        const val ASK_FOR_LOCATION = 31
        const val FROM_GALLERY = 32
        const val PICK_CODE = 0x7101
        const val PERMISSION_CODE = 0x7102
    }
}
