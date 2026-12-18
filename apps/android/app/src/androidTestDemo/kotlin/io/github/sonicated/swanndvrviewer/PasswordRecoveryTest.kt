package io.github.sonicated.swanndvrviewer

import android.content.Context
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.lifecycle.ProcessLifecycleOwner
import androidx.test.core.app.ApplicationProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.Core
import io.github.sonicated.swanndvrviewer.core.PasswordStatus
import java.io.File
import java.security.KeyStore
import java.util.UUID
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class PasswordRecoveryTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun lostKeyPromptsAndEnteredPasswordConnects() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val id = UUID.randomUUID().toString()
        val root = File(context.noBackupFilesDir, "recovery-test-$id")
        val credentials = File(root, "credentials")
        val alias = "recovery-test-$id"
        val keystore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val store = KeystoreSecretStore(context, credentials, alias)
        val core = Core(root.absolutePath, File(root, "logs").absolutePath, store)
        try {
            val profile = core.loadProfile().apply {
                host = "192.0.2.1"
                username = "test"
                savePassword = true
            }
            core.saveProfile(profile)
            store.set("test@192.0.2.1", "old-test-password")
            keystore.deleteEntry(alias)

            val status = core.passwordStatus() as PasswordStatus.Needed
            assertNotNull(status.reason)
            assertTrue(credentials.listFiles()!!.isEmpty())
            val repository = CoreRepository(core)
            repository.onStart(ProcessLifecycleOwner.get())
            compose.setContent {
                ViewerApp(
                    repository,
                    status,
                    hasProfile = true,
                    downloads = SafDownloadDestination(context),
                )
            }
            compose.onNodeWithText("Saved password unavailable").assertExists()
            compose.onNodeWithText("Password").performTextInput("new-test-password")
            compose.onNodeWithText("Connect").performClick()
            compose.waitUntil(10_000) {
                compose.onAllNodesWithText("Saved password unavailable").fetchSemanticsNodes().isEmpty()
            }
            compose.onNodeWithText("Swann DVR Viewer").assertExists()
        } finally {
            core.close()
            keystore.deleteEntry(alias)
            root.deleteRecursively()
        }
    }
}
