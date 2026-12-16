# Live RTSP: DVR8-4980

- **Date verified:** 2026-12-16
- **Recorder:** Swann DVR8-4980, address 192.168.1.100 on the LAN
- **Firmware:** 8.1.0-20211216 (reported by the owner from the DVR menu, 2026-12-16)
- **Method:** `tools/probe live` (read-only: OPTIONS, DESCRIBE, SETUP, PLAY, TEARDOWN only),
  run from a Windows 11 PC on the same /24, with the owner's `admin` account.
  The full report is not stored. The results below are transcribed from it.

## Ports

| Port | Open | Notes |
|---|---|---|
| 554 | yes | RTSP |
| 85 | yes | HTTP. `GET /` without credentials returns `200 OK`, empty `<title>`, no `Server` header |
| 9000 | yes | Client port (proprietary). Not probed yet |
| 80, 8000 | no | |

## RTSP server

- `Server` header: `Rtsp Server`. On a 401 response it was `Rtsp Server 1080*720*30*4096`. That
  looks like width\*height\*fps\*kbps, but it is **unverified** and not consistent with
  the measured main-stream bitrate (see below). Do not rely on it.
- `OPTIONS` Public: `OPTIONS, DESCRIBE, SETUP, PLAY, RECORD, TEARDOWN, ANNOUNCE, SET_PARAMETER, GET_PARAMETER`.
  The viewer must **never** send `RECORD`, `ANNOUNCE` or `SET_PARAMETER` (read-only rule).
- **Authentication is enforced:** a wrong password gets `401 Unauthorized` with a
  `Digest` challenge on DESCRIBE for both streams. The correct password is accepted
  through the Digest challenge. Credentials go in the `Authorization` header and never in the URL.
- Transport verified: `RTP/AVP/TCP;unicast;interleaved=0-1`. UDP not tested.

## Paths and codecs

Template `/{channel}/{stream}`: `ch01`–`ch08`, `0` = main, `1` = sub. **Both variants
verified on all eight channels.**

| Channels | Main `/chNN/0` | Sub `/chNN/1` |
|---|---|---|
| 1–8 | 200 OK, single `video` track, `H264/90000` | 200 OK, single `video` track, `H264/90000` |

No audio track was advertised on any channel. Resolution and frame rate were not
measured; the media spike (task 4.1) will decode the stream to get them.

## Concurrency and bitrate (10 s, TCP interleaved, staggered start 250 ms)

8 sub streams at once, then 8 main streams at once. Every session succeeded.

| Channel | Camera connected | Sub kbit/s | Main kbit/s |
|---|---|---|---|
| CH1 | yes | 93 | 6687 |
| CH2 | yes | 99 | 7004 |
| CH3 | yes | 106 | 6904 |
| CH4 | yes | 109 | 6842 |
| CH5 | no | 87 | 126 |
| CH6 | no | 87 | 127 |
| CH7 | no | 96 | 138 |
| CH8 | no | 86 | 140 |

- Time from PLAY to first RTP packet: about 260–410 ms (a few measured under 10 ms, probably
  already buffered). This is not glass-to-glass latency.
- Four real main streams together came to about 27 Mbit/s.

## Findings that affect the design

1. **A successful DESCRIBE or stream does not mean a camera is connected.** Channels 5–8
   have no camera but still answer 200 and stream H.264 (presumably a "no video"
   placeholder). The live-view and recorder-connection specs require accurate
   empty/offline state, so availability must come from another verified source
   (for example the HTTP or client interface, to be investigated in 3.2–3.4).
   Bitrate is only a weak heuristic and must not be presented as fact.
2. Sub streams are very low bitrate (about 90–110 kbit/s). Check their resolution and quality
   in the media spike before choosing sub streams as the grid default.
3. Main and sub streams are both verified on every channel, so automatic quality selection
   can be enabled for this firmware, subject to recording the firmware version.
4. Eight concurrent sub streams and eight concurrent main streams were accepted by
   the recorder. This covers the physical eight-stream test at the RTSP level, but
   four of the eight were placeholders.
