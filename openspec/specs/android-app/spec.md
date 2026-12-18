# android-app Specification

## Purpose

Defines the Android app: how the viewer's live view, recording search, playback, download and connection features behave on a phone or tablet, and the Android-specific rules for touch, lifecycle, decoding, password storage, files and permissions.

## Requirements

### Requirement: Feature parity with the desktop viewer
The Android app SHALL provide the setup screen with Test Connection, Settings, Live View and Recordings with the same behaviour as the desktop viewer, as defined by the recorder-connection, live-view, recording-search and recording-playback capabilities, except where this capability defines the touch or platform equivalent. The app SHALL use the same verified recorder protocol and firmware gate as the desktop viewer, and SHALL refuse search and playback on unverified firmware with the same message.

#### Scenario: Same recording, same result
- **WHEN** the same camera and day are searched on the desktop viewer and on the Android app against the same recorder
- **THEN** both list the same recordings with the same recorder-local start times and durations

#### Scenario: Unverified firmware
- **WHEN** the app connects to a recorder whose firmware is not on the verified list
- **THEN** live view may work, and search and playback are shown as unavailable with the unsupported-firmware message

### Requirement: Touch navigation
The app SHALL map the desktop interactions to touch: a tap on a live tile SHALL enlarge it and switch it to the main stream, the system back action SHALL return from an enlarged tile, from fullscreen and from the player to the previous view, and a tap on a recording SHALL play it. Live View and Recordings SHALL be reachable from a persistent navigation control. Every action SHALL be usable without a hardware keyboard, and touch targets SHALL be at least 48 dp.

#### Scenario: Enlarge and return
- **WHEN** the user taps a live tile and then uses the system back action
- **THEN** the tile fills the view on the main stream, and back restores the grid on the sub stream with the main-stream session closed

#### Scenario: Back from the player
- **WHEN** the user is playing a recording and uses the system back action
- **THEN** playback stops, its session is closed and the search results are shown at the same scroll position

### Requirement: Adaptive layouts and fullscreen
The app SHALL fit its layouts to the window size and orientation: on a narrow portrait window the live grid SHALL use one or two columns, and wider windows SHALL offer the 1×1, 2×2, 3×3 and 4×2 layouts. An enlarged camera or playing recording in landscape SHALL be shown fullscreen with the system bars hidden until the user swipes them in. Rotating the device or resizing the window SHALL NOT restart a live stream, lose search results or reset the playback position.

#### Scenario: Rotate during playback
- **WHEN** the user rotates the device from portrait to landscape while a recording plays
- **THEN** the video continues from the same position and fills the screen

#### Scenario: Phone portrait grid
- **WHEN** four cameras are selected on a phone in portrait
- **THEN** all four tiles are visible without horizontal scrolling

### Requirement: Foreground-only streaming
The app SHALL keep live streams and playback open only while it is in the foreground. When the app is no longer visible it SHALL close every live and playback session on the recorder within 5 seconds, and when it returns it SHALL reopen the streams the visible view needs and restore the playback position paused. The app SHALL NOT keep a recorder connection open in the background except for a download in progress.

#### Scenario: Home button during live view
- **WHEN** the user leaves the app from Live View
- **THEN** all RTSP sessions are closed within 5 seconds, and returning to the app reconnects the visible tiles

#### Scenario: Screen turned off during playback
- **WHEN** the screen turns off while a recording plays
- **THEN** the replay session is closed, and on return the player shows the same recording paused at the same position

### Requirement: On-device video decoding
The app SHALL decode video on the device and SHALL prefer the device's hardware video decoder. If the hardware decoder is unavailable or fails on a stream, the app SHALL fall back to built-in software decoding for that stream without user action and SHALL record the fallback in the log. The per-tile states, the stale threshold and the rule that a frozen picture is never shown as LIVE SHALL hold for both decoders.

#### Scenario: Hardware decoder rejects the stream
- **WHEN** the device's hardware decoder cannot decode a camera's stream
- **THEN** that tile switches to software decoding and shows live video, and other tiles are unaffected

#### Scenario: Stalled decoder
- **WHEN** a tile stops producing new pictures for longer than the stale threshold
- **THEN** the tile shows stale or reconnecting instead of LIVE, whichever decoder it uses

### Requirement: Local network operation
The app SHALL connect only to the configured recorder address and SHALL send no data to any other host, including analytics or crash-reporting services. When the device has no network that can reach the recorder, the app SHALL say that the recorder is unreachable and suggest joining the same Wi-Fi network, rather than retrying silently. The app SHALL request only the permissions needed to reach the recorder on the local network and, if the user opts in, to show download progress notifications. AndroidX's app-specific, signature-protected permission for internal broadcast receivers is also permitted; it SHALL NOT grant access to user data or devices.

#### Scenario: On mobile data away from home
- **WHEN** the app is opened with only a mobile data connection
- **THEN** the connection fails with the unreachable-recorder message that mentions the local network, and no other host is contacted

#### Scenario: Permissions at install
- **WHEN** the app is installed
- **THEN** it requests no location, camera, microphone, contacts or storage-wide permissions

### Requirement: Downloads on Android
The app SHALL save downloads through the system file picker or to a user-chosen folder granted through it, using the same automatic file name, formats, no-overwrite rule and no-partial-file rule as the desktop download requirement. A download in progress SHALL continue when the user leaves the app, SHALL show its progress in a notification with a cancel action, and SHALL be cancelled cleanly if the recorder becomes unreachable. Downloaded files SHALL be visible to other apps through the chosen location.

#### Scenario: Leave the app during a download
- **WHEN** the user starts a download and switches to another app
- **THEN** the download completes, the notification reports it, and the file opens in a video player from the chosen folder

#### Scenario: Cancel from the notification
- **WHEN** the user cancels a download from its notification
- **THEN** the download stops and no partial file remains in the chosen folder

### Requirement: Saved password and backups on Android
Saving the password SHALL be opt-in. A saved password SHALL be encrypted with a key held in the Android Keystore that cannot be exported, and SHALL NOT be stored or logged in plain text. If the key is lost or unusable, for example after the screen lock is removed or the app data is restored to another device, the app SHALL discard the saved password and ask for it, without crashing. The app's settings and saved password SHALL be excluded from cloud backup and device-to-device transfer.

#### Scenario: Key invalidated
- **WHEN** the Keystore key can no longer decrypt the saved password
- **THEN** the app asks for the password, explains that the saved one could not be used, and continues normally once it is entered

#### Scenario: Restored on a new phone
- **WHEN** the user sets up a new phone from a backup of the old one
- **THEN** the app starts at the setup screen with no saved address or password from the old phone

### Requirement: Android diagnostics
The app SHALL keep rotated, redacted log files in app-private storage for seven days, SHALL let the user share the current log files through the system share sheet from Settings, and SHALL NOT write passwords or authenticated addresses to the log files, the system log or any shared file.

#### Scenario: Share logs
- **WHEN** the user shares logs from Settings after a failed connection
- **THEN** the shared files explain the failure and contain no password or authenticated URL

### Requirement: Android demo build
The project SHALL provide a separately built Android demo variant that opens with synthetic cameras and made-up recordings without a recorder, uses the same decoding, player and user interface as the real app, never connects to a recorder, and is not attached to releases.

#### Scenario: Emulator without a recorder
- **WHEN** the demo variant is started on an emulator with no recorder on the network
- **THEN** Live View shows the synthetic cameras as live and Recordings lists and plays the made-up recordings
