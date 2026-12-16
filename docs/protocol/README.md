# Protocol notes

Verified recorder behavior only. Each note records the firmware and the
evidence. Raw captures, credentials and footage never go in this repository.

| Note | Status |
|---|---|
| [live.md](live.md) | Live RTSP verified on DVR8-4980, firmware 8.1.0-20211216 |
| [vendor-and-pyswann.md](vendor-and-pyswann.md) | pyswann (MIT, reference only, no playback) and Swann articles reviewed |
| [archive.md](archive.md) | Archive search, replay and download on port 9000: identified from a VMS capture and verified with the probe |
| [standards.md](standards.md) | ONVIF / standard interfaces: not offered on DVR8-4980 8.1.0-20211216 |

## Firmware matrix

| Model | Firmware | Live RTSP | Archive search | Replay | Seek | ONVIF | Evidence |
|---|---|---|---|---|---|---|---|
| DVR8-4980 | 8.1.0-20211216 | Verified 2026-12-16 | Verified (111/112; no paging, inclusive overlap, empty = ack 1) | Verified (121 + 122/121; 131 download) | By reopen at time (verified to the second) | None (checked 2026-12-16) | live.md, archive.md, standards.md |
