# Device acceptance results

Recorder: Swann DVR8-4980, firmware 8.1.0-20211216, four cameras on CH1–CH4, CH5–CH8 empty.
Desktop release stays blocked until its Windows and Linux tests pass. Android release also
requires physical-device acceptance; emulator tests alone do not count. This change's run is
scoped to the connected current phone. Low-end-device compatibility remains unverified.

## Live View (task 6.6), Linux, 2026-12-16

| # | Test | Result | Evidence |
|---|---|---|---|
| 11 | Four cameras | **Pass** | Default 2×2 grid, CH1–CH4 labelled, all LIVE (sub streams) within about 1 s |
| 12 | Eight-channel layout | **Partial** | 4×2 with CH1–CH8: all eight streams open together. CH5–CH8 show the DVR's black "no video" placeholder marked LIVE, because the recorder streams a placeholder for empty channels and camera presence is not reported (`docs/protocol/live.md`, finding 1). The official VMS also shows black tiles for these slots. Limitation: the spec's "accurate empty/offline state" for channels without a camera is not met; decoding the 890/611 channel-status reply may provide it later |
| 13 | Enlarge | **Pass** | `cargo test -p viewer -- --ignored dvr_enlarge`: CH2 enlarged switches to the 2560×1944 main stream with the other sessions closed, then back to four sub streams |
| 14 | Single-camera interruption | **Outstanding** | Needs a camera physically disconnected and reconnected while the viewer runs |

## Windows, 2026-12-17

Windows 11 x64 laptop. All opt-in DVR tests run with
`cargo test --workspace -- --ignored --test-threads=1`:

| Test | Result |
|---|---|
| `media` `live_channel_1_plays` | Pass |
| `swann` `a_recording_replays_and_seeks`, `archive_bounds_cover_…`, `seek_after_a_long_pause_still_works` | Pass |
| `viewer` `dvr_enlarge_switches_to_main_and_back` (acceptance 13, task 6.4) | Pass after a fix: pictures larger than the GPU's maximum texture side are now downscaled instead of tripping egui's assertion |
| `viewer` `dvr_playback_opener_survives_switching_and_idle` | Pass after widening its search to 7 days (CH2 had fewer than three recordings in the last day) |
| `viewer` `dvr_download_writes_mp4_and_original` | Pass |
| `viewer` `os_store_round_trip` (Windows Credential Manager) | Pass |

Live View acceptance on Windows:

| # | Test | Result | Evidence |
|---|---|---|---|
| 11 | Four cameras | **Pass** | Release viewer: owner confirmed the 2×2 grid shows CH1–CH4 live |
| 12 | Eight-channel layout | Not run | |
| 13 | Enlarge | **Pass** (test level) | `dvr_enlarge` above |
| 14 | Single-camera interruption | **Outstanding** | Needs a camera physically disconnected and reconnected |

Eight-stream hardware: eight concurrent streams verified at RTSP and decode level, but four are
placeholders, so the eight real cameras case remains unvalidated.

## Linux, 2026-12-17: after extracting `viewer-core`

Regression run for the `add-android-app` change (task 1.6): search, playback, downloads, live
tiles and the demo moved from `apps/viewer` into `crates/viewer-core`. Everything that needs no
new hardware was rerun against the DVR8-4980 with no behaviour change found.

All opt-in DVR tests, `cargo test --workspace -- --ignored --test-threads=1`:

| Test | Result |
|---|---|
| `media` `live_channel_1_plays` | Pass |
| `swann` `a_recording_replays_and_seeks`, `archive_bounds_cover_…`, `seek_after_a_long_pause_still_works` | Pass |
| `viewer` `dvr_enlarge_switches_to_main_and_back` | Pass |
| `viewer` `dvr_playback_opener_survives_switching_and_idle` | Pass: three back-to-back opens over the one shared sign-in, then an open after 30 s idle |
| `viewer` `dvr_download_writes_mp4_and_original` | Pass: MP4 (40.45 s for a 40 s recording, decodes cleanly) and `.h264` downloaded while a playback replay stays open |
| `viewer` `os_store_round_trip` (Secret Service) | Pass |

Debug viewer against the DVR (unattended, `SWANN_PASSWORD` and `SWANN_VIEWER_SCREENSHOT`):

| # | Test | Result | Evidence |
|---|---|---|---|
| 11 | Four cameras | **Pass** | 2×2 grid, CH1–CH4 LIVE on sub streams, four streams open |
| 12 | Eight-channel layout | **Partial** (unchanged) | 4×2 with eight streams open; CH5–CH8 are the DVR's black placeholder marked LIVE, as before |
| 13 | Enlarge | **Pass** (test level) | `dvr_enlarge` above |
| 14 | Single-camera interruption | **Outstanding** | Needs a camera physically disconnected and reconnected |
| – | Search and play | **Pass** | Recordings, Yesterday, CH1–CH4: results listed newest first, the first plays (0:02 of 0:40) |

No warnings, errors or passwords in the log of these runs. Demo mode
(`SWANN_VIEWER_DEMO_SHOTS`) still produces its four screenshots.

## Android acceptance — current phone, 2026-12-18

The demo-flavour instrumentation suite passes on the `Pixel_Tablet_Edited` Android 12 emulator
with `cd apps/android && ./gradlew connectedDemoDebugAndroidTest`; it checks the demo UI and Rust
core without a recorder. Physical checks below were run only on the connected Samsung SM-S938B
(Android 17, real app version 0.1.0 / version code 1000) against the DVR8-4980 on the same local
network. No older or low-end phone was tested; compatibility remains unverified.

| Check | Result | Evidence |
|---|---|---|
| Live grid and hardware decode | **Pass** | Four camera tiles showed LIVE. Android logs showed four hardware `c2.qti.avc.decoder` clients; the resource manager reported `sw codec : no`. |
| Recording search, playback and seek | **Pass** | Physical search returned recordings; a recording played and seeking was exercised. |
| Portrait player controls | **Pass** | After the controls were changed to wrap, the Download action was visible on a second row in portrait. |
| Playback rotation | **Partial** | Rotation continued playback without restarting from zero; exact position continuity was not measured. |
| Background and live return | **Partial** | Home was pressed for about six seconds; after returning, all four tiles showed LIVE. A later screen-off resource-manager snapshot listed all four app hardware decoder allocations as removed, but the close interval after Home was not measured directly. |
| Saved-password reuse | **Pass** | After force-stopping and relaunching the app, it returned to four LIVE tiles without showing a password prompt. No password value was inspected or recorded. |
| Download | **Pass** | A 66,069,218-byte `video/mp4` was saved in the selected folder with no partial suffix and opened once in the phone's built-in Video Player. |
| Software fallback | **Pass (device test harness)** | The phone test binary forced a MediaCodec error and then a silent decoder against a synthetic stream; OpenH264 rendered 120 and 104 frames respectively. The live DVR streams did not trigger fallback. |
| Decode CPU | **Observed** | Whole-app CPU samples during the run were 5.4% and 12% (the latter 10% user + 2.4% kernel); a later short sample was 0%. These are process-wide snapshots, not decoder-only measurements. |

The first physical download exposed an Android Downloads-provider filename change: it appended
`.mp4` to the temporary document. Temporary names now keep the media extension, and the download
completed successfully on retry. Notification permission was denied by choice; notification
progress and cancellation were not tested. The phone's original 30-second screen timeout and
automatic rotation were restored after testing.

### Android app scenarios

| Scenario (`android-app`) | Result |
|---|---|
| Same recording, same result | Not run (desktop comparison is task 8.2) |
| Unverified firmware | Not run on phones |
| Enlarge and return | Pass — one tile enlarged; Back restored the four-tile grid |
| Back from the player | Not run on phones |
| Rotate during playback | Partial — continued without restarting from zero; exact position not measured |
| Phone portrait grid | Pass — four tiles were visible in portrait |
| Home button during live view | Partial — four tiles returned LIVE; resource-manager logs later showed all app decoder allocations removed, but closure within five seconds of Home was not timed |
| Screen turned off during playback | Not run on phones |
| Hardware decoder rejects the stream | Pass (device test harness) — forced MediaCodec error rendered software frames |
| Stalled decoder | Pass (device test harness) — silent MediaCodec path rendered software frames |
| On mobile data away from home | Not run on phones |
| Permissions at install | Not run on phones |
| Leave the app during a download | Not run on phones |
| Cancel from the notification | Not run on phones |
| Key invalidated | Not run on phones |
| Restored on a new phone | Not run on phones |
| Share logs | Not run on phones |
| Emulator without a recorder | Demo-flavour emulator suite passes; physical run not applicable |

### Related live-view scenarios

| Scenario (`live-view`) | Result |
|---|---|
| Default after connect | Pass — four tiles showed LIVE |
| Four cameras | Pass — CH1–CH4 showed LIVE |
| Enlarge and return | Pass — Back restored the four-tile grid |
| Enlarged camera switches to main stream | Not run on phones |
| Layout or tab change | Not run on phones |
| Stream stalls | Not run on phones |
| One camera interrupted | Not run on phones |
| Authentication error | Not run on phones |
| Default audio | Not run on phones |

### Related recording-search scenarios

| Scenario (`recording-search`) | Result |
|---|---|
| Excluded channels | Not run on phones |
| Overlapping windows | Not run on phones |
| Midnight-spanning range | Not run on phones |
| Repeated cursor | Not run on phones |
| BST/GMT transition | Not run on phones |
| Cancel traversal | Not run on phones |
| Empty archive | Not run on phones |
| Tab round trip | Not run on phones |

### Related recording-playback scenarios

| Scenario (`recording-playback`) | Result |
|---|---|
| Play a known clip | Pass — a search result played |
| Seek unsupported | Not run on phones |
| Fullscreen playback | Not run on phones |
| Switch recordings | Not run on phones |
| Crash cleanup | Not run on phones |
| Overwritten recording | Not run on phones |
| Downloaded file plays elsewhere | Pass — opened in the phone's built-in Video Player |
| Cancelled download | Not run on phones |
| Name already taken | Not run on phones |

### VPN routing — current phone, 2026-12-18

Checks used an isolated real-debug app on the current Samsung SM-S938B (Android 17). At the
time, the release-signed app and its data were left untouched; no older phones were tested.

| Route | Result | Evidence |
|---|---|---|
| External Wi-Fi with VPN | **Not run** | External Wi-Fi was unavailable during this session. |
| Cellular with VPN | **Pass** | The phone showed cellular and an active VPN; all four DVR channels stayed LIVE, with timestamps advancing in successive screenshots. |
| Cellular with VPN disconnected | **Pass** | OpenVPN showed disconnected and cellular remained active. The viewer reported a client-port timeout and displayed: “Check the address, ports, network, or VPN route.” |
