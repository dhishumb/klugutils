// dev/yoink/BiometricBridge.kt
//
// Wraps AndroidKeyStore + BiometricPrompt so Rust can talk to it
// through three small JNI calls (storeMasterKey, retrieveMasterKey,
// clearMasterKey). Doing this in Kotlin keeps the Rust side trivial
// — BiometricPrompt is async and Activity-bound, and KeyGenParameterSpec
// is heavy on builder-pattern Java that would be 4× more code in JNI.
//
// Drop this file into the Dioxus-generated Android project under:
//   gen/android/app/src/main/java/dev/yoink/BiometricBridge.kt
//
// (Path may differ slightly depending on dx CLI version — the rule is
// just that the package matches the JNI lookup `dev/yoink/BiometricBridge`
// in `crates/yoink-mobile/src/platform.rs`.)

package dev.yoink

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicReference

object BiometricBridge {
    private const val KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "yoink_master_key_v1"
    private const val PREFS = "yoink_secure_store"
    private const val PREF_CIPHERTEXT = "ciphertext"
    private const val PREF_IV = "iv"
    private const val GCM_TAG_BITS = 128

    /** True if the device has a usable strong biometric enrolled. */
    @JvmStatic
    fun isBiometricAvailable(context: Context): Boolean {
        val mgr = BiometricManager.from(context)
        return mgr.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
            BiometricManager.BIOMETRIC_SUCCESS
    }

    /**
     * Encrypts `masterKey` with a fresh KeyStore key (auth-required), and
     * persists the ciphertext + IV to SharedPreferences. The KeyStore key
     * never leaves the secure element — only the ciphertext is on disk.
     */
    @JvmStatic
    fun storeMasterKey(context: Context, masterKey: ByteArray) {
        val secretKey = getOrCreateKey()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, secretKey)
        val ciphertext = cipher.doFinal(masterKey)
        val iv = cipher.iv
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString(PREF_CIPHERTEXT, android.util.Base64.encodeToString(ciphertext, android.util.Base64.NO_WRAP))
            .putString(PREF_IV, android.util.Base64.encodeToString(iv, android.util.Base64.NO_WRAP))
            .apply()
    }

    /**
     * Prompts the user for biometric, then decrypts and returns the stored
     * master key. Returns null if no key has been stored. Blocks the
     * calling (JNI) thread until the BiometricPrompt callback fires.
     */
    @JvmStatic
    fun retrieveMasterKey(context: Context): ByteArray? {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val ciphertextB64 = prefs.getString(PREF_CIPHERTEXT, null) ?: return null
        val ivB64 = prefs.getString(PREF_IV, null) ?: return null
        val ciphertext = android.util.Base64.decode(ciphertextB64, android.util.Base64.NO_WRAP)
        val iv = android.util.Base64.decode(ivB64, android.util.Base64.NO_WRAP)

        val secretKey = loadKey() ?: return null
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, secretKey, GCMParameterSpec(GCM_TAG_BITS, iv))

        val activity = context as? FragmentActivity
            ?: throw IllegalStateException("retrieveMasterKey requires a FragmentActivity context")

        val latch = CountDownLatch(1)
        val result = AtomicReference<ByteArray?>(null)
        val error = AtomicReference<Throwable?>(null)

        val executor = ContextCompat.getMainExecutor(context)
        val prompt = BiometricPrompt(activity, executor,
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(r: BiometricPrompt.AuthenticationResult) {
                    try {
                        val authedCipher = r.cryptoObject?.cipher ?: cipher
                        result.set(authedCipher.doFinal(ciphertext))
                    } catch (e: Throwable) {
                        error.set(e)
                    } finally {
                        latch.countDown()
                    }
                }
                override fun onAuthenticationError(code: Int, msg: CharSequence) {
                    error.set(RuntimeException("biometric error $code: $msg"))
                    latch.countDown()
                }
                override fun onAuthenticationFailed() {
                    // user retried; wait for the full lifecycle
                }
            })

        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle("Unlock yoink")
            .setSubtitle("Use your biometric to decrypt the vault key")
            .setNegativeButtonText("Cancel")
            .build()

        executor.execute {
            prompt.authenticate(info, BiometricPrompt.CryptoObject(cipher))
        }
        latch.await()

        error.get()?.let { throw it }
        return result.get()
    }

    /** Forget the stored key. Called from "Choose a different file" and on lock. */
    @JvmStatic
    fun clearMasterKey(context: Context) {
        try {
            val ks = KeyStore.getInstance(KEYSTORE).apply { load(null) }
            if (ks.containsAlias(KEY_ALIAS)) ks.deleteEntry(KEY_ALIAS)
        } catch (_: Throwable) {
        }
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().apply()
    }

    // -- internals ---------------------------------------------------

    private fun getOrCreateKey(): SecretKey {
        loadKey()?.let { return it }
        val kg = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
        kg.init(
            KeyGenParameterSpec.Builder(KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setUserAuthenticationRequired(true)
                .setKeySize(256)
                .build()
        )
        return kg.generateKey()
    }

    private fun loadKey(): SecretKey? {
        val ks = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        return ks.getKey(KEY_ALIAS, null) as? SecretKey
    }
}
