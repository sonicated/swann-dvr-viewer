package io.github.sonicated.swanndvrviewer

import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.LiveTileListener
import io.github.sonicated.swanndvrviewer.core.TileUpdate
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class DemoBindingsTest {
    @Test
    fun demoBackendAndCloseAreAvailable() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var repository: CoreRepository
            scenario.onActivity { repository = it.repository }
            val connected = runBlocking { repository.connect(null) }
            assertEquals("Demo recorder", connected.recorder.model)
            val tile = repository.openLive(1u, false, object : LiveTileListener {
                override fun onUpdate(update: TileUpdate) = Unit
            })
            repository.closeLive(tile)
            assertTrue(tile.uniffiIsDestroyed)
        }
    }
}
