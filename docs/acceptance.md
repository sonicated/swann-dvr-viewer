# Device acceptance results

Recorder: Swann DVR8-4980, firmware 8.1.0-20211216, four cameras on CH1–CH4, CH5–CH8 empty.
Release stays blocked until every test passes on Windows and Linux (task 9.4).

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
