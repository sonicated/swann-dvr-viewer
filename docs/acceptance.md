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

Windows: tests 11–14 not run yet (also outstanding for task 6.4).

Eight-stream hardware: eight concurrent streams verified at RTSP and decode level, but four are
placeholders, so the eight real cameras case remains unvalidated.
