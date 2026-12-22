package io.github.akiro_aki.savesync

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import io.github.akiro_aki.savesync.storage.DroidDeck
import io.github.akiro_aki.savesync.ui.App
import io.github.akiro_aki.savesync.ui.SaveSyncTheme

class MainActivity : ComponentActivity() {
    private val vm: AppViewModel by viewModels()

    /** The system folder picker, opened on DroidDeck's files. */
    private val pickTree = registerForActivityResult(object : ActivityResultContracts.OpenDocumentTree() {
        override fun createIntent(context: android.content.Context, input: Uri?): Intent =
            super.createIntent(context, input).addFlags(
                Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION or
                    Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
            )
    }) { vm.onTreeGranted(it) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        setContent {
            SaveSyncTheme {
                val state = vm.state.collectAsStateWithLifecycle().value
                App(
                    state = state,
                    vm = vm,
                    pickDroidDeck = { pickTree.launch(DroidDeck.pickerStart) },
                    pickOther = { pickTree.launch(null) },
                    openUrl = ::openUrl,
                    openDroidDeck = ::openDroidDeck,
                )
            }
        }
    }

    private fun openUrl(url: String) {
        runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) }
    }

    private fun openDroidDeck() {
        packageManager.getLaunchIntentForPackage(DroidDeck.PACKAGE)?.let { runCatching { startActivity(it) } }
    }
}
