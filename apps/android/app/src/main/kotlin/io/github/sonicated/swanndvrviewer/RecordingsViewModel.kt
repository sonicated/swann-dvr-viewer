package io.github.sonicated.swanndvrviewer

import androidx.compose.foundation.lazy.LazyListState
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.CreationExtras
import io.github.sonicated.swanndvrviewer.core.CoreException
import io.github.sonicated.swanndvrviewer.core.DateRange
import io.github.sonicated.swanndvrviewer.core.ProfileData
import io.github.sonicated.swanndvrviewer.core.RecordingRow
import io.github.sonicated.swanndvrviewer.core.Search
import io.github.sonicated.swanndvrviewer.core.SearchFilters
import io.github.sonicated.swanndvrviewer.core.SearchListener
import io.github.sonicated.swanndvrviewer.core.SearchOutcome
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal enum class RecordingSortColumn {
    Start,
    Camera,
    Duration,
    Type,
}

internal data class RecordingsState(
    val selectedCameras: Set<UByte> = emptySet(),
    val range: DateRange = DateRange.Today,
    val customFrom: String? = null,
    val customTo: String? = null,
    val rows: List<RecordingRow> = emptyList(),
    val searching: Boolean = false,
    val outcome: SearchOutcome? = null,
    val error: CoreException? = null,
    val sortColumn: RecordingSortColumn = RecordingSortColumn.Start,
    val ascending: Boolean = false,
    val cameraFilterInitialized: Boolean = false,
)

internal class RecordingsViewModel(
    private val repository: CoreRepository,
) : ViewModel() {
    private val lock = Any()
    private val foundRows = linkedMapOf<String, RecordingRow>()
    private var generation = 0L
    private var activeSearch: Search? = null
    private var rowsFlushJob: Job? = null
    private val _state = MutableStateFlow(RecordingsState())
    val state: StateFlow<RecordingsState> = _state
    val listState = LazyListState()

    fun syncCameras(profile: ProfileData) {
        val selected = profile.channels.filter { it.selected }.map { it.id }.toSet()
        val available = profile.channels.map { it.id }.toSet()
        _state.update { current ->
            current.copy(
                selectedCameras = if (current.cameraFilterInitialized) {
                    current.selectedCameras intersect available
                } else {
                    selected
                },
                cameraFilterInitialized = true,
            )
        }
    }

    fun setCameraSelected(camera: UByte, selected: Boolean) {
        _state.update { current ->
            current.copy(
                selectedCameras = current.selectedCameras.toMutableSet().also {
                    if (selected) it.add(camera) else it.remove(camera)
                },
                error = null,
                cameraFilterInitialized = true,
            )
        }
    }

    fun setRange(range: DateRange) {
        _state.update { it.copy(range = range, error = null) }
    }

    fun setCustomRange() {
        val today = java.time.LocalDate.now().toString()
        _state.update {
            val from = it.customFrom ?: today
            val to = it.customTo ?: today
            it.copy(range = DateRange.Days(from, to), customFrom = from, customTo = to, error = null)
        }
    }

    fun setCustomDate(from: Boolean, date: String) {
        _state.update { current ->
            val customFrom = if (from) date else current.customFrom
            val customTo = if (from) current.customTo else date
            current.copy(
                range = if (customFrom != null && customTo != null) {
                    DateRange.Days(customFrom, customTo)
                } else {
                    current.range
                },
                customFrom = customFrom,
                customTo = customTo,
                error = null,
            )
        }
    }

    fun sortBy(column: RecordingSortColumn) {
        synchronized(lock) {
            _state.update { current ->
                val ascending = if (column == current.sortColumn) {
                    !current.ascending
                } else {
                    column != RecordingSortColumn.Start
                }
                current.copy(
                    sortColumn = column,
                    ascending = ascending,
                    rows = sortRecordingRows(foundRows.values.toList(), column, ascending),
                )
            }
        }
    }

    fun search() {
        val filtersState = _state.value
        if (filtersState.selectedCameras.isEmpty()) {
            _state.update { it.copy(error = CoreException.Profile("Select at least one camera")) }
            return
        }
        val range = filtersState.range
        if (range is DateRange.Days && range.from > range.to) {
            _state.update { it.copy(error = CoreException.Profile("Start date must not follow end date")) }
            return
        }
        val filters = SearchFilters(
            cameras = filtersState.selectedCameras.sorted().map { it.toByte() }.toByteArray(),
            range = range,
            kind = null,
        )
        val requestId = synchronized(lock) {
            generation += 1
            activeSearch?.let(repository::closeSearch)
            activeSearch = null
            rowsFlushJob?.cancel()
            rowsFlushJob = null
            foundRows.clear()
            generation
        }
        _state.update {
            it.copy(rows = emptyList(), searching = true, outcome = null, error = null)
        }
        viewModelScope.launch {
            listState.scrollToItem(0)
            try {
                repository.ensureConnected()
                val search = repository.search(filters, object : SearchListener {
                    override fun onRecordings(added: List<RecordingRow>) {
                        synchronized(lock) {
                            if (generation == requestId) {
                                added.forEach { foundRows.putIfAbsent(it.id, it) }
                                scheduleRowsFlush(requestId)
                            }
                        }
                    }

                    override fun onFinished(outcome: SearchOutcome) {
                        synchronized(lock) {
                            if (generation == requestId) {
                                rowsFlushJob?.cancel()
                                rowsFlushJob = null
                                flushRows(requestId)
                                _state.update { it.copy(searching = false, outcome = outcome) }
                            }
                        }
                    }
                })
                synchronized(lock) {
                    if (generation == requestId) {
                        activeSearch = search
                    } else {
                        repository.closeSearch(search)
                    }
                }
            } catch (error: CoreException) {
                synchronized(lock) {
                    if (generation == requestId) {
                        _state.update {
                            it.copy(searching = false, outcome = null, error = error)
                        }
                    }
                }
            }
        }
    }

    override fun onCleared() {
        synchronized(lock) {
            generation += 1
            rowsFlushJob?.cancel()
            rowsFlushJob = null
            activeSearch?.let(repository::closeSearch)
            activeSearch = null
        }
    }

    private fun scheduleRowsFlush(requestId: Long) {
        if (rowsFlushJob != null) return
        rowsFlushJob = viewModelScope.launch {
            delay(50)
            synchronized(lock) {
                rowsFlushJob = null
                flushRows(requestId)
            }
        }
    }

    private fun flushRows(requestId: Long) {
        if (generation != requestId) return
        val current = _state.value
        _state.update {
            it.copy(
                rows = sortRecordingRows(
                    foundRows.values.toList(),
                    current.sortColumn,
                    current.ascending,
                ),
            )
        }
    }

    class Factory(private val repository: CoreRepository) : ViewModelProvider.Factory {
        override fun <T : ViewModel> create(modelClass: Class<T>, extras: CreationExtras): T {
            if (!modelClass.isAssignableFrom(RecordingsViewModel::class.java)) {
                throw IllegalArgumentException("Unsupported ViewModel type: ${modelClass.name}")
            }
            return modelClass.cast(RecordingsViewModel(repository))
                ?: throw IllegalArgumentException("Unsupported ViewModel type: ${modelClass.name}")
        }
    }
}

internal fun sortRecordingRows(
    rows: List<RecordingRow>,
    column: RecordingSortColumn,
    ascending: Boolean,
): List<RecordingRow> {
    val comparator = Comparator<RecordingRow> { left, right ->
        when (column) {
            RecordingSortColumn.Start -> left.startMs.compareTo(right.startMs)
            RecordingSortColumn.Camera -> left.camera.compareTo(right.camera, ignoreCase = true)
            RecordingSortColumn.Duration -> compareValues(left.durationMs, right.durationMs)
            RecordingSortColumn.Type -> left.kindText.compareTo(right.kindText, ignoreCase = true)
        }
    }
    return rows.sortedWith(if (ascending) comparator else comparator.reversed())
}
