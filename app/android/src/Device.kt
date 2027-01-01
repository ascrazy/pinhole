package me.ascrazy.pinhole

import android.annotation.SuppressLint
import android.content.Context
import android.provider.Settings
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.io.File
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.spec.ECGenParameterSpec
import kotlin.concurrent.thread

private const val STORE = "AndroidKeyStore"
private const val KEY = "pinhole-ai"

/**
 * Lets the phone's secure hardware confirm which phone this is, and that this is our app, when the mapper turns
 * Pinhole AI on. src/device.rs asks for it. The question and the answer are files, which only this app can read.
 */
internal object Device {
    private var isWatching = false

    /** Returns once src/device.rs has a question. */
    private external fun waitForQuestion()

    /** The answer is there, or there is none. */
    private external fun answered()

    /** Rust has to be loaded. */
    fun watch(context: Context) {
        if (isWatching) return
        isWatching = true
        val app = context.applicationContext
        thread(name = "device", isDaemon = true) {
            while (true) {
                waitForQuestion()
                // Some phones have no such hardware, or cannot use it without a connection. Then there is no answer.
                runCatching { answer(app) }
                answered()
            }
        }
    }

    // A number for this phone and our signature, which no other app gets.
    @SuppressLint("HardwareIds")
    private fun answer(context: Context) {
        val folder = File(context.filesDir, "device")
        val challenge = File(folder, "question").readText()
        val id = Settings.Secure.getString(context.contentResolver, Settings.Secure.ANDROID_ID)
        // The server does the same, in worker/src/attestation.ts. So nobody can put in another number later.
        val bound = MessageDigest.getInstance("SHA-256").digest("$challenge\n$id".toByteArray())
        val keys = KeyStore.getInstance(STORE).apply { load(null) }
        val wanted = KeyGenParameterSpec.Builder(KEY, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .setAttestationChallenge(bound)
            .build()
        val certificates = try {
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, STORE)
                .apply { initialize(wanted) }
                .generateKeyPair()
            keys.getCertificateChain(KEY).map { Base64.encodeToString(it.encoded, Base64.NO_WRAP) }
        } finally {
            // Only what the hardware says about it is of use.
            keys.deleteEntry(KEY)
        }
        File(folder, "answer").writeText((listOf(id) + certificates).joinToString("\n"))
    }
}
