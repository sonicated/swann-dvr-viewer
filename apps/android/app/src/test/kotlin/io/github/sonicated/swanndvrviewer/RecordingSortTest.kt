package io.github.sonicated.swanndvrviewer

import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.RecordingType
import org.junit.Assert.assertEquals
import org.junit.Test

class RecordingSortTest {
    private val rows = listOf(
        row("older", camera = "CH2", start = 10),
        row("newer", camera = "CH1", start = 30),
        row("middle", camera = "CH1", start = 20),
    )

    @Test
    fun newestFirstIsTheDefaultAndCameraCanBeSorted() {
        assertEquals(
            listOf("newer", "middle", "older"),
            sortRecordingRows(rows, RecordingSortColumn.Start, ascending = false).map { it.id },
        )
        assertEquals(
            listOf("newer", "middle", "older"),
            sortRecordingRows(rows, RecordingSortColumn.Camera, ascending = true).map { it.id },
        )
    }

    private fun row(id: String, camera: String, start: Long) = RecordingRow(
        id = id,
        cameraId = 1u.toUByte(),
        camera = camera,
        startMs = start,
        durationMs = null,
        kind = RecordingType.UNKNOWN,
        startText = "2026-01-01 00:00:00",
        endText = "—",
        durationText = "—",
        kindText = "Unknown",
    )
}
