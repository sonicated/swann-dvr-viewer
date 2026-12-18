package io.github.sonicated.swanndvrviewer

import org.junit.Assert.assertEquals
import org.junit.Test

class DownloadNameTest {
    @Test
    fun avoidsExistingFinalAndPartialDocuments() {
        assertEquals(
            "Camera (3).mp4",
            uniqueDownloadName(
                "Camera.mp4",
                setOf("Camera.mp4", "Camera (2).part.mp4"),
            ),
        )
    }

    @Test
    fun keepsAvailableNameUnchanged() {
        assertEquals("Camera.mp4", uniqueDownloadName("Camera.mp4", emptySet()))
    }
}
