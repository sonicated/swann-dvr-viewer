## Purpose

Defines in-app playback of historical recordings retrieved from the DVR, including transport controls, session lifecycle and failure handling.

## ADDED Requirements

### Requirement: Historical playback only
The system SHALL play the selected recording from its beginning in the application and SHALL NOT substitute live video. Playback SHALL require no manual export in the Swann VMS and no VMS running.

#### Scenario: Play a known clip
- **WHEN** the user double-clicks a recording
- **THEN** footage matching that camera and time in the official VMS is shown

### Requirement: Transport controls
The system SHALL provide play, pause, resume, stop, progress, elapsed/duration display and fullscreen, and seek where verified. Unsupported controls SHALL be disabled with a stated reason.

#### Scenario: Seek unsupported
- **WHEN** the verified backend does not support seeking
- **THEN** the scrubber is disabled and indicates why

### Requirement: Single session lifecycle
The system SHALL keep one historical playback session by default, stop the previous session when another recording is selected, support previous/next navigation without losing list position, and stop live sessions on entering playback by default while preserving UI state.

#### Scenario: Switch recordings
- **WHEN** the user selects a different recording during playback
- **THEN** the earlier session is closed before or as the new one starts

### Requirement: Temporary-file fallback
If direct streaming is not possible but authenticated clip retrieval is, the system SHALL retrieve only the selected recording to a protected temporary file with visible progress and cancellation, play it, delete it after use, and remove leftovers at next startup. It SHALL bound temporary storage and handle disk-full without data loss.

#### Scenario: Crash cleanup
- **WHEN** the application restarts after a crash that left a temporary clip
- **THEN** the stale file is removed

### Requirement: Unavailable footage and network loss
The system SHALL report overwritten or unavailable recordings without crashing or modifying the recorder, and SHALL remain usable and offer retry after a network interruption during search or playback.

#### Scenario: Overwritten recording
- **WHEN** the user plays a recording the DVR no longer holds
- **THEN** a specific unavailable message is shown and the list stays usable

### Requirement: Explicit export (optional)
Where export is implemented, it SHALL be a separate user action writing to a user-chosen location in a standard or clearly labelled format, leaving the DVR recording untouched.

#### Scenario: Export opens externally
- **WHEN** a recording is exported
- **THEN** the file opens in VLC with correct timing and channel
