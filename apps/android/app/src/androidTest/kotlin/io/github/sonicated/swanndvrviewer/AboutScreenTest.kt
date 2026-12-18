package io.github.sonicated.swanndvrviewer

import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class AboutScreenTest {
    @get:Rule
    val compose = createAndroidComposeRule<MainActivity>()

    @Test
    fun showsVersionAndBundledNotices() {
        compose.onNodeWithText("About").performClick()
        compose.onNodeWithText("Version ${BuildConfig.VERSION_NAME}").assertExists()
        compose.onNodeWithText("Notices").assertExists()
        compose.onNodeWithText("Rust dependency licences").assertExists()
        compose.onNodeWithText("Android dependency licences").assertExists()
        compose.onNodeWithText("Notices").performClick()
        compose.onNodeWithText("H.264 patents", substring = true).assertExists()

        val assets = compose.activity.assets
        assertTrue(assets.open("NOTICE.md").bufferedReader().use { it.readText().contains("OpenH264") })
        assertTrue(assets.open("rust-licenses.html").bufferedReader().use { it.readText().contains("openh264") })
        assertTrue(assets.open("android-licenses.html").bufferedReader().use { it.readText().contains("Java Native Access") })
        assertTrue(assets.open("ndk-licenses.txt").bufferedReader().use { it.readText().contains("libc++") })
    }
}
