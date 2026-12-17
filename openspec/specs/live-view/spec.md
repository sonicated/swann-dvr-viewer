# Live View Specification

## Purpose

Defines live multi-camera viewing from the DVR over RTSP, including layout, quality selection, state indication and recovery from failures.

## Requirements

### Requirement: Live View tab and navigation
The system SHALL provide Live View and Recordings tabs, default to Live View after a successful connection, and use the configured channel selection and names.

#### Scenario: Default after connect
- **WHEN** a connection succeeds
- **THEN** Live View is shown with the selected channels

### Requirement: Grid layouts
The system SHALL show selected channels simultaneously, defaulting to 2×2 for four cameras, and offer 1×1, 2×2, 3×3 and 4×2 layouts for up to eight tiles. Unused tiles SHALL remain empty.

#### Scenario: Four cameras
- **WHEN** four channels are selected
- **THEN** four live tiles appear in a 2×2 grid labelled with camera names

### Requirement: Enlarge and fullscreen
The system SHALL enlarge a tile on double-click, restore the grid on double-click or Escape, and support fullscreen on Windows and Linux.

#### Scenario: Enlarge and return
- **WHEN** the user double-clicks a tile and then presses Escape
- **THEN** the tile fills the view and then the grid returns

### Requirement: Stream quality selection
The system SHALL use the sub stream for multi-camera grids and the main stream for a single enlarged camera by default, with an explicit per-view override. Automatic selection SHALL be enabled only for stream variants verified on the recorder. Only streams needed by the visible layout SHALL be open.

#### Scenario: Enlarged camera switches to main stream
- **WHEN** a tile is enlarged and the main stream is verified
- **THEN** the sub-stream session is closed and the main stream is opened

#### Scenario: Layout or tab change
- **WHEN** the layout changes or the user opens the Recordings tab
- **THEN** streams not visible are closed and no decoder session is leaked

### Requirement: Honest per-camera state
The system SHALL show each tile as connecting, live, reconnecting/stale, offline or error, mark live video with a LIVE indicator, and SHALL NOT display a stale frame as live.

#### Scenario: Stream stalls
- **WHEN** no new frame arrives within the stale threshold
- **THEN** the tile shows a stale or reconnecting indicator instead of LIVE

### Requirement: Independent bounded reconnection
The system SHALL reconnect a failed stream with bounded exponential backoff without disrupting other tiles, and SHALL stop automatic retries on authentication or permission errors until corrected. Initial connections SHALL use bounded concurrency.

#### Scenario: One camera interrupted
- **WHEN** one camera's stream is interrupted
- **THEN** other tiles keep playing, the failed tile is marked, and its image resumes when the stream returns

#### Scenario: Authentication error
- **WHEN** a stream fails authentication
- **THEN** no automatic retry occurs until credentials change

### Requirement: Audio and non-interference
The system SHALL mute all streams by default and allow audio from one selected channel where supported. Live viewing SHALL NOT record video or modify camera settings.

#### Scenario: Default audio
- **WHEN** Live View opens
- **THEN** all streams are muted
