# Recording Search Specification

## Purpose

Defines how the viewer queries the DVR's real archive, merges results across cameras, and reports completeness and failure honestly.

## Requirements

### Requirement: Search by channel and time range
The system SHALL query the DVR archive for the selected channels and a date/time range, interpreting times in the configured recorder time zone, and SHALL return only recordings from selected channels. Default search SHALL be today, newest first, with quick ranges Today, Yesterday, Last 7 days, Last 30 days and All retained footage.

#### Scenario: Excluded channels
- **WHEN** four of eight channels are selected and a day is searched
- **THEN** no result belongs to an excluded channel

### Requirement: Merged, deduplicated results
The system SHALL merge results across channels into one list sortable by time or camera, deduplicate overlaps using stable DVR IDs (or a documented composite key), and show camera, start, end/duration and type.

#### Scenario: Overlapping windows
- **WHEN** adjacent search windows return the same recording
- **THEN** it appears once

### Requirement: Paging, windows and boundaries
The system SHALL partition queries according to verified DVR limits, follow all pages, detect repeated cursors, handle inclusive/exclusive boundaries, and correctly handle recordings that span midnight and long recordings.

#### Scenario: Midnight-spanning range
- **WHEN** a range crossing midnight spanning multiple pages is searched
- **THEN** no clips are missing, duplicated or time-shifted

#### Scenario: Repeated cursor
- **WHEN** the backend returns a cursor already seen
- **THEN** the traversal stops that branch and reports a partial result

### Requirement: Time handling
The system SHALL use UTC internally while preserving the recorder time zone and original identifiers, SHALL address daylight-saving ambiguity explicitly, and SHALL NOT assume the PC clock matches the DVR.

#### Scenario: BST/GMT transition
- **WHEN** a range includes a UK clock change
- **THEN** results are placed at their correct instants and ambiguous local times are resolved explicitly

### Requirement: Whole-archive browsing with honest completeness
The system SHALL support All retained footage as a bounded, cancellable background traversal with incremental results, and SHALL claim completeness only after all windows and pages have succeeded. If archive bounds cannot be determined it SHALL require a date range or state the limitation.

#### Scenario: Cancel traversal
- **WHEN** the user cancels an All search
- **THEN** no further queries are issued and the results so far are labelled partial

### Requirement: Distinct result states
The system SHALL visibly distinguish an empty result, a partial result, a failed search and an offline recorder, and SHALL NOT display unknown or empty entries as recordings. Recording type (motion, continuous, manual, other) SHALL be shown only when known, otherwise Unknown.

#### Scenario: Empty archive
- **WHEN** the search succeeds with no recordings
- **THEN** an explicit empty state is shown, not an error

### Requirement: Responsive, scalable list
The system SHALL keep the UI responsive during searches, limit concurrent searches to one or two, support manual refresh that expires cached results, and virtualize the list so at least 10,000 rows do not freeze the UI. Filters, results and list position SHALL persist across tab switches.

#### Scenario: Tab round trip
- **WHEN** the user switches from Recordings to Live View and back
- **THEN** filters, results and scroll position are unchanged
