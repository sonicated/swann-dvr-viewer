package io.github.sonicated.swanndvrviewer

import android.app.DatePickerDialog
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import io.github.sonicated.swanndvrviewer.core.CoreException
import io.github.sonicated.swanndvrviewer.core.DateRange
import io.github.sonicated.swanndvrviewer.core.ProfileData
import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.SearchOutcome
import java.time.LocalDate

@Composable
internal fun RecordingsScreen(
    profile: ProfileData,
    model: RecordingsViewModel,
    onSettings: () -> Unit,
    onAbout: () -> Unit,
    onRecordingSelected: (RecordingRow) -> Unit,
) {
    val state by model.state.collectAsState()
    var rangeMenuExpanded by remember { mutableStateOf(false) }
    var datePickerEndpoint by remember { mutableStateOf<Boolean?>(null) }
    val context = LocalContext.current

    LaunchedEffect(profile.channels) {
        model.syncCameras(profile)
    }

    LaunchedEffect(datePickerEndpoint) {
        val endpoint = datePickerEndpoint ?: return@LaunchedEffect
        val date = (if (endpoint) state.customFrom else state.customTo)
            ?.let { runCatching { LocalDate.parse(it) }.getOrNull() }
            ?: LocalDate.now()
        DatePickerDialog(
            context,
            { _, year, month, day ->
                model.setCustomDate(endpoint, LocalDate.of(year, month + 1, day).toString())
                datePickerEndpoint = null
            },
            date.year,
            date.monthValue - 1,
            date.dayOfMonth,
        ).apply {
            setOnCancelListener { datePickerEndpoint = null }
        }.show()
    }

    Column(Modifier.fillMaxSize().padding(8.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column {
                Text(stringResource(R.string.app_name), style = MaterialTheme.typography.titleMedium)
                Text(stringResource(R.string.recordings))
            }
            Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Button(onClick = onSettings) { Text(stringResource(R.string.settings)) }
                Button(onClick = onAbout) { Text(stringResource(R.string.about)) }
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            profile.channels.forEach { channel ->
                val name = channel.name?.takeIf { it.isNotBlank() }
                    ?: stringResource(R.string.camera_label, channel.id.toInt())
                FilterChip(
                    selected = channel.id in state.selectedCameras,
                    onClick = {
                        model.setCameraSelected(channel.id, channel.id !in state.selectedCameras)
                    },
                    label = { Text(name) },
                )
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            androidx.compose.foundation.layout.Box {
                TextButton(onClick = { rangeMenuExpanded = true }) {
                    Text(stringResource(rangeLabel(state.range)))
                }
                DropdownMenu(
                    expanded = rangeMenuExpanded,
                    onDismissRequest = { rangeMenuExpanded = false },
                ) {
                    listOf(
                        DateRange.Today,
                        DateRange.Yesterday,
                        DateRange.Last7Days,
                        DateRange.Last30Days,
                        DateRange.AllRetained,
                    ).forEach { range ->
                        DropdownMenuItem(
                            text = { Text(stringResource(rangeLabel(range))) },
                            onClick = {
                                model.setRange(range)
                                rangeMenuExpanded = false
                            },
                        )
                    }
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.custom_dates)) },
                        onClick = {
                            model.setCustomRange()
                            rangeMenuExpanded = false
                        },
                    )
                }
            }
            if (state.range is DateRange.Days) {
                TextButton(onClick = { datePickerEndpoint = true }) {
                    Text(stringResource(R.string.date_from, state.customFrom.orEmpty()))
                }
                TextButton(onClick = { datePickerEndpoint = false }) {
                    Text(stringResource(R.string.date_to, state.customTo.orEmpty()))
                }
            }
            Button(onClick = model::search) {
                Text(stringResource(if (state.searching) R.string.searching else R.string.search))
            }
        }

        SearchStatus(state = state)
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            SortHeader(
                RecordingSortColumn.Start,
                state.sortColumn,
                state.ascending,
                model,
                Modifier.weight(1f),
            )
            SortHeader(
                RecordingSortColumn.Camera,
                state.sortColumn,
                state.ascending,
                model,
                Modifier.weight(1f),
            )
            SortHeader(
                RecordingSortColumn.Duration,
                state.sortColumn,
                state.ascending,
                model,
                Modifier.weight(1f),
            )
            SortHeader(
                RecordingSortColumn.Type,
                state.sortColumn,
                state.ascending,
                model,
                Modifier.weight(1f),
            )
        }
        RecordingResultsList(
            rows = state.rows,
            listState = model.listState,
            onRecordingSelected = onRecordingSelected,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun SortHeader(
    column: RecordingSortColumn,
    selected: RecordingSortColumn,
    ascending: Boolean,
    model: RecordingsViewModel,
    modifier: Modifier,
) {
    val label = when (column) {
        RecordingSortColumn.Start -> R.string.recording_start
        RecordingSortColumn.Camera -> R.string.recording_camera
        RecordingSortColumn.Duration -> R.string.recording_duration
        RecordingSortColumn.Type -> R.string.recording_type
    }
    TextButton(
        onClick = { model.sortBy(column) },
        modifier = modifier.heightIn(min = 48.dp),
    ) {
        val marker = if (column == selected) {
            if (ascending) " ↑" else " ↓"
        } else {
            ""
        }
        Text(stringResource(label) + marker, maxLines = 1)
    }
}

@Composable
private fun SearchStatus(state: RecordingsState) {
    val message = when {
        state.error is CoreException.Profile &&
            state.selectedCameras.isEmpty() -> stringResource(R.string.select_camera)
        state.error is CoreException.Profile -> stringResource(R.string.invalid_date_range)
        state.error != null -> coreErrorMessage(state.error)
        state.searching -> stringResource(R.string.search_progress, state.rows.size)
        state.outcome is SearchOutcome.Partial ->
            stringResource(R.string.search_partial, state.outcome.reasons.joinToString("; "))
        state.outcome is SearchOutcome.NeedsRange ->
            stringResource(R.string.search_needs_range, state.outcome.reason)
        state.outcome is SearchOutcome.Failed -> coreErrorMessage(state.outcome.error)
        state.outcome == SearchOutcome.Complete && state.rows.isEmpty() ->
            stringResource(R.string.search_empty)
        state.outcome == SearchOutcome.Complete ->
            stringResource(R.string.search_complete, state.rows.size)
        else -> null
    }
    message?.let { Text(it, Modifier.padding(vertical = 4.dp)) }
}

@Composable
internal fun RecordingResultsList(
    rows: List<RecordingRow>,
    listState: LazyListState,
    onRecordingSelected: (RecordingRow) -> Unit,
    modifier: Modifier = Modifier,
) {
    LazyColumn(
        state = listState,
        modifier = modifier.fillMaxWidth().testTag("recordings-list"),
    ) {
        items(rows, key = { it.id }) { row ->
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 64.dp)
                    .testTag("recording-row-${row.id}")
                    .clickable { onRecordingSelected(row) }
                    .padding(horizontal = 8.dp, vertical = 6.dp),
            ) {
                Text("${row.camera}  ${row.startText}")
                Text("${row.endText}  ${row.durationText}  ${row.kindText}")
            }
        }
    }
}

private fun rangeLabel(range: DateRange): Int = when (range) {
    DateRange.Today -> R.string.range_today
    DateRange.Yesterday -> R.string.range_yesterday
    DateRange.Last7Days -> R.string.range_last_7_days
    DateRange.Last30Days -> R.string.range_last_30_days
    DateRange.AllRetained -> R.string.range_all_retained
    is DateRange.Days -> R.string.custom_dates
}
