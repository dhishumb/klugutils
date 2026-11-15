// dev/yoink/DocumentPickerBridge.kt
//
// Wraps Android's Storage Access Framework for picking the vault file
// and reading it via ContentResolver. Paired with the Rust JNI calls
// in `crates/yoink-mobile/src/platform.rs` (the `android` module).
//
// Why a Kotlin helper rather than pure JNI:
// - Activity Result API needs a registered launcher; that registration
//   must happen during onCreate, before the activity reaches STARTED
//   state. Easier in Kotlin than from Rust.
// - ContentResolver.openInputStream + persistable URI permission is a
//   half-dozen Java calls; rewriting in JNI quadruples the line count.
//
// Drop this file into the Dioxus-generated Android project under:
//   gen/android/app/src/main/java/dev/yoink/DocumentPickerBridge.kt
//
// MainActivity must call `DocumentPickerBridge.register(this)` during
// onCreate so the ActivityResultLauncher is registered before the
// activity is started:
//
//     class MainActivity : FragmentActivity() {
//         override fun onCreate(savedInstanceState: Bundle?) {
//             super.onCreate(savedInstanceState)
//             DocumentPickerBridge.register(this)
//             // ... rest of Dioxus's generated bootstrap
//         }
//     }

package dev.yoink

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.activity.result.ActivityResultLauncher
import androidx.activity.result.contract.ActivityResultContracts
import java.util.concurrent.CountDownLatch
import java.util.concurrent.atomic.AtomicReference

object DocumentPickerBridge {
    private const val PREFS = "yoink_document_picker"
    private const val PREF_URI = "vault_uri"
    private const val PREF_LABEL = "vault_label"

    /// Holds the launcher registered by MainActivity. The latch + result
    /// are reset on each pickVault() call so we can block the (JNI)
    /// caller until the user finishes the picker UI.
    private var launcher: ActivityResultLauncher<Array<String>>? = null
    private var latch: CountDownLatch? = null
    private var pickedUri = AtomicReference<Uri?>(null)
    private var activityRef: ComponentActivity? = null

    /** Called once from MainActivity.onCreate. */
    @JvmStatic
    fun register(activity: ComponentActivity) {
        activityRef = activity
        launcher = activity.registerForActivityResult(
            ActivityResultContracts.OpenDocument()
        ) { uri: Uri? ->
            pickedUri.set(uri)
            uri?.let {
                try {
                    activity.contentResolver.takePersistableUriPermission(
                        it,
                        Intent.FLAG_GRANT_READ_URI_PERMISSION
                    )
                } catch (_: SecurityException) {
                    // Some providers don't support persistable permission;
                    // we'll get one-shot reads only.
                }
                // Persist for next launch.
                val label = friendlyLabel(activity, it)
                activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                    .putString(PREF_URI, it.toString())
                    .putString(PREF_LABEL, label)
                    .apply()
            }
            latch?.countDown()
        }
    }

    /**
     * Launches the system file picker (any MIME). Blocks the calling
     * thread until the user picks a file or cancels. Returns the
     * friendly label of the picked file, or null on cancel.
     */
    @JvmStatic
    fun pickVault(context: Context): String? {
        val activity = activityRef
            ?: throw IllegalStateException("DocumentPickerBridge.register() not called")
        val l = launcher
            ?: throw IllegalStateException("launcher not initialized")

        val gate = CountDownLatch(1)
        latch = gate
        pickedUri.set(null)

        // The launcher needs to be called on the main thread.
        activity.runOnUiThread {
            l.launch(arrayOf("*/*"))
        }
        gate.await()

        val uri = pickedUri.get() ?: return null
        return friendlyLabel(context, uri)
    }

    /** Returns the friendly label of the previously-picked vault, or null. */
    @JvmStatic
    fun lastPickedLabel(context: Context): String? {
        return context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getString(PREF_LABEL, null)
    }

    /**
     * Reads the bytes of the previously-picked vault through
     * ContentResolver. Returns null if no vault has been picked yet.
     */
    @JvmStatic
    fun readVaultBytes(context: Context): ByteArray? {
        val uriStr = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getString(PREF_URI, null) ?: return null
        val uri = Uri.parse(uriStr)
        return context.contentResolver.openInputStream(uri)?.use { it.readBytes() }
    }

    /** Forget the picked vault (and its persisted permission). */
    @JvmStatic
    fun clearPickedVault(context: Context) {
        val uriStr = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getString(PREF_URI, null)
        if (uriStr != null) {
            try {
                context.contentResolver.releasePersistableUriPermission(
                    Uri.parse(uriStr),
                    Intent.FLAG_GRANT_READ_URI_PERMISSION
                )
            } catch (_: SecurityException) {
            }
        }
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().apply()
    }

    // -- internals ---------------------------------------------------

    /** Best-effort display name for a content URI. */
    private fun friendlyLabel(context: Context, uri: Uri): String {
        return try {
            context.contentResolver.query(
                uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME),
                null, null, null
            )?.use {
                if (it.moveToFirst()) it.getString(0) else uri.toString()
            } ?: uri.toString()
        } catch (_: Exception) {
            uri.toString()
        }
    }
}
