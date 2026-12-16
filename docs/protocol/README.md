# Protocol notes

Verified recorder behavior only. Each note records the firmware and the
evidence. Raw captures, credentials and footage never go in this repository.

| Note | Status |
|---|---|
| [live.md](live.md) | Live RTSP verified on DVR8-4980, firmware 8.1.0-20211216 |
| [vendor-and-pyswann.md](vendor-and-pyswann.md) | pyswann (MIT, reference only, no playback) and Swann articles reviewed |
| [archive.md](archive.md) | Archive search, replay and download identified on port 9000 from a VMS capture; probe confirmation pending (3.5) |

## Firmware matrix

| Model | Firmware | Live RTSP | Archive search | Replay | Seek | Evidence |
|---|---|---|---|---|---|---|
| DVR8-4980 | 8.1.0-20211216 | Verified 2026-12-16 | Identified (111/112) | Identified (121, 131 download) | By reopen at time (observed) | live.md, archive.md |
