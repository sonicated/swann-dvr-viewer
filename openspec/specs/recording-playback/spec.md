# Recording Playback Specification

## Purpose

Defines in-app playback of historical recordings retrieved from the DVR, including transport controls, session lifecycle and failure handling.

## Requirements

### Requirement: Historical playback only
The system SHALL play the selected recording from its beginning in the application and SHALL NOT substitute live video. Playback SHALL require no manual export in the Swann VMS and no VMS running.

#### Scenario: Play a known clip
- **WHEN** the user double-clicks a recording
- **THEN** footage matching that camera and time in the official VMS is shown

### Requirement: Transport controls
The system SHALL provide play, pause, resume, stop, progress, elapsed/duration display and fullscreen, and seek where verified. Unsupported controls SHALL be disabled with a stated reason. Fullscreen SHALL show only the video, filling the screen with no other UI; double-clicking the video SHALL enter and leave it, and Escape SHALL also leave it.

#### Scenario: Seek unsupported
- **WHEN** the verified backend does not support seeking
- **THEN** the scrubber is disabled and indicates why

#### Scenario: Fullscreen playback
- **WHEN** the user double-clicks a playing recording
- **THEN** the video fills the screen with no other UI, and double-clicking again returns to the normal view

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

### Requirement: Download recordings
The system SHALL let the user download the selected recording as a separate action, saving it to a user-chosen folder under an automatic file name built from the camera name and the recorder-local start time. File names SHALL be safe on Windows and Linux, and an existing file SHALL never be overwritten. The default format SHALL be MP4 (H.264 with correct timing); the user MAY instead save the original H.264 stream unchanged (`.h264`). Neither format SHALL re-encode the video. Downloads SHALL show progress, be cancellable, use bounded memory, and leave no partial file after cancellation or failure, including a full disk. Downloading SHALL leave the DVR recording untouched.

#### Scenario: Downloaded file plays elsewhere
- **WHEN** a recording is downloaded as MP4
- **THEN** the file opens in VLC with the correct duration and timing, showing the same footage as in-app playback

#### Scenario: Cancelled download
- **WHEN** the user cancels a download
- **THEN** no partial file remains in the chosen folder

#### Scenario: Name already taken
- **WHEN** a file with the automatic name already exists
- **THEN** the new file gets a distinct name and the existing file is unchanged
