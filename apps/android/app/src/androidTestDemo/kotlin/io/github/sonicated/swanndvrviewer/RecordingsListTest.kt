package io.github.sonicated.swanndvrviewer

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.junit4.v2.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.assertIsDisplayed
import androidx.test.ext.junit.runners.AndroidJUnit4
import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.RecordingType
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class RecordingsListTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun tenThousandRowsAreVirtualizedAndScrollPositionSurvivesScreenRecreation() {
        val rows = (0 until 10_000).map { index ->
            RecordingRow(
                id = "recording-$index",
                cameraId = 1u.toUByte(),
                camera = "CH1",
                startMs = index.toLong(),
                durationMs = null,
                kind = RecordingType.UNKNOWN,
                startText = "2026-01-01 00:00:00",
                endText = "—",
                durationText = "—",
                kindText = "Unknown",
            )
        }

        compose.setContent {
            MaterialTheme {
                var showingPlayer by remember { mutableStateOf(false) }
                val listState = rememberLazyListState()
                if (showingPlayer) {
                    Column {
                        Text("Player")
                        Button(onClick = { showingPlayer = false }) {
                            Text("Back to recordings")
                        }
                    }
                } else {
                    RecordingResultsList(
                        rows,
                        listState,
                        onRecordingSelected = { showingPlayer = true },
                    )
                }
            }
        }

        compose.onNodeWithTag("recordings-list").performScrollToIndex(9_999)
        compose.onNodeWithTag("recording-row-recording-9999").assertIsDisplayed()
        compose.onNodeWithTag("recording-row-recording-9999").performClick()
        compose.onNodeWithText("Player").assertIsDisplayed()
        compose.onNodeWithText("Back to recordings").performClick()
        compose.onNodeWithTag("recording-row-recording-9999").assertIsDisplayed()
    }
}
