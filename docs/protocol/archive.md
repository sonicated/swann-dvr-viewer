# Archive search, replay and download: DVR8-4980 (task 3.4)

- **Date:** 2026-12-16
- **Recorder:** DVR8-4980, firmware 8.1.0-20211216
- **Evidence:** one owner-performed Swann Security VMS session, captured on the owner's PC
  with a capture filter limited to the DVR (`host 192.168.1.100`). It covered start-up, Playback →
  Basic with one channel, a search of one marked day, play, one timeline seek, and download of one
  file as MP4. The raw capture is private and **not** in this repository. All example values
  below are **synthetic**. Field layouts are as observed and are to be confirmed by the probe (3.5).
- **Analysis tools:** a stdlib pcapng reader with TCP reassembly, plus pyswann's
  documented header layout and bit-permutation ("ysf") de-obfuscation, re-implemented
  for analysis only.

## Summary

Everything (control, live, search, replay and download) runs over **TCP port 9000**
using the RaySharp client protocol. HTTP 85 and RTSP 554 were not used by VMS.

| VMS action | Message (type/subtype) | Connection |
|---|---|---|
| Login | 31/0 (80-byte "plain" variant) | control |
| Status/bootstrap | 890/610, 890/611, 211/502, 626, 439 | control |
| Live view at start-up | 71/0, one per channel | new connection per stream |
| Date marks (calendar) | **111/102** | control |
| Search a day | **112/101** | control |
| Play / seek | **121/0**, then 122/121 and 122/122 | new connections per playback |
| Download a file | **131/0** | new connection |

## Framing

16-byte little-endian header:

| Offset | Size | Field |
|---|---|---|
| 0 | 1 | bits 0–1 version, bits 2–7 extension words (×4 bytes) |
| 1 | 1 | reserved |
| 2 | 2 | ack (0 = success) |
| 4 | 2 | message type |
| 6 | 2 | subtype |
| 8 | 4 | payload size |
| 12 | 4 | sequence (one counter for the whole client, across connections) |

- **Version 2** (client requests, most replies): bytes 2–15 of the header and the whole payload
  are each obfuscated with the ysf bit permutation, which is keyless and fully reversible.
- **Version 0** (observed on the **replies to 111 and 112**): header and payload are plain.
- Media data after a stream's acknowledgement does **not** use this framing (see Media).

**Security consequence:** the 80-byte login sends username and password protected only by
the keyless permutation, which in practice is **plaintext on the LAN**. VMS first tried a
352-byte "crypto" login, which this firmware rejected (ack 11), and then fell back to the
plain variant. Per the spec, the viewer must not claim encryption, and the login message must
never be logged or included in diagnostics.

## Common types

`DateTime` (8 bytes, recorder local time): `u16 year, u8 month, u8 day, u8 hour, u8 minute,
u8 second, u8 pad`.

## Login (31/0)

- Request payload: 80 bytes (pyswann's layout: `char user[36], char pass[36], u32, u32`).
- Reply: 1232 bytes, version 2. It contains the firmware string, and at offset 160 a `u32`
  (value 0x12 in the capture) that is presented on every later live, replay and download
  request. It is treated as the **session key**: media connections never log in themselves.

## Calendar: 111/102

Request (152 bytes, version 2):

| Offset | Field | Example |
|---|---|---|
| 0 | u32 **channel bitmask** (bit 0 = CH1) | `0x00000001` |
| 4 | DateTime start | 2026-01-01 00:00:00 |
| 12 | DateTime end | 2026-01-31 23:59:59 |
| 20 | u32 record-type mask | `0xFFFFFFFF` (all) |
| 24 | zero | |

Reply (version 0): a sequence of 12-byte entries `{u32 len = 12, u16 year, u8 month, u8 day,
u32 flags}`, one per day **with** recordings. The meaning of `flags` is unknown.

## Search: 112/101

Request (152 bytes, version 2):

| Offset | Field | Example |
|---|---|---|
| 0 | u32 **channel index, 0-based** | `0` = CH1 |
| 4 | DateTime start | 2026-01-02 00:00:00 |
| 12 | DateTime end | 2026-01-02 23:59:59 |
| 20 | u32 record-type mask | `0xFFFFFFFF` |
| 128 | u32 unknown | `0xFFFFFFFF` |
| rest | zero | |

Reply (version 0): N × 48-byte records:

| Offset | Size | Field | Example |
|---|---|---|---|
| 0 | 4 | u32 record length | 48 |
| 4 | 8 | DateTime start | 2026-01-02 10:00:00 |
| 12 | 8 | DateTime end | 2026-01-02 10:00:40 |
| 20 | 4 | bytes `00 00 01 00`: unknown (channel/type?) | |
| 24 | 4 | u32 **size in bytes** | about 30 MB for a 40 s main-stream clip |
| 28 | 4 | u16 file number, u8, u8 (storage location?) | |
| 32 | 2 | u16 segment index within the file | |
| 34 | 14 | zero | |

- Observed: one request returned **16 records**. Whether 16 is a page limit is
  **unknown**. Paging must be established in 3.6 before "complete" can be claimed.
- All observed records were clips of about 40 s with identical type bytes. Whether the type is
  motion, continuous or manual is unknown, so it is shown as Unknown until proven.

## Replay: 121/0, control 122

Request (84 bytes, version 2):

| Offset | Field |
|---|---|
| 0 | u32 session key |
| 4 | u32 channel index (0-based) |
| 8 | u32 record-type mask `0xFFFFFFFF` |
| 12 | DateTime start (where playback begins) |
| 20 | DateTime end (VMS sent end of day) |
| 68 | u32 `0xFFFFFFFF` (unknown) |

- Replay is **by channel and time**, not by record ID. Playing a record means requesting from its
  start time.
- **Seek = a new 121 request** with a new start time, on new connections. Seeking
  by reopening is the safe mechanism the spec allows.
- VMS opened **three** connections per playback: one empty (opened and closed), one that received
  about 13 KB, and one that received the stream (about 23 MB over 20 s). The roles of the first two are unknown.
- **`122/121` (no payload) on the media connection starts the flow.** Verified: without it the
  recorder acks the 121 and then sends nothing. VMS also sent `122/122` and `122/121` again
  during playback, probably pause and resume. To be confirmed in 3.6.

## Download: 131/0

Request (100 bytes, version 2): seven `u32` (`0x18, session key, 0, 0x100, 0, 0, 0x4c`),
then **the search record without its leading length word** (44 bytes, offsets 28–71), 4 zero
bytes, 8 bytes that VMS fills with what looks like a client pointer (**zero works**, verified),
`u32 0x1c`, and zeros. Verified by the probe: our request is byte-identical to VMS's apart from
the session key and those 8 bytes.
The reply is an ack followed by media frames for the whole record at LAN speed (30 MB in under
2 s). This is a strong basis for the playback spec's temporary-file fallback.

## Live: 71/0

Request (12 bytes): `u32 channel index, u32 stream (0 main, 1 sub), u32 session key`.

## Media frames

- Each frame is a 12-byte prefix (contains the frame length) followed by a **`RSFm`** header
  (contains frame length, **width and height**: main 2560×1944, sub 704×480), then
  **H.264 Annex-B** NAL units (SPS High profile observed).
- The same format is used for live, replay and download. The VMS "MP4/AVI" export is therefore
  a client-side remux of this native stream.
- The exact `RSFm` field layout (timestamps, frame type, audio) is to be decoded in 3.5/3.6.

## Observations to follow up

1. **Recorder clock:** records were returned with local times up to about 30 minutes **after** the
   PC's clock at capture time. The DVR clock or time zone may be off. Check the DVR's
   time setting, because it affects how results line up with the configured time zone.
2. 439 (324-byte request after login), 626 and the 890 status replies are not decoded.
   890/611 is likely the per-channel status (video loss), which would fix live.md finding 1.
3. The type and flag fields, paging limit, and roles of the extra replay connections are open for 3.6.

## Probe verification (task 3.5), 2026-12-16

`tools/probe archive`, run against the DVR (CH1, one known day):

| Step | Result |
|---|---|
| Login (31) + client info (439) + start-up queries (890/611, 890/610, 211/502, 626) | OK. Session key changes per login. Acks match VMS (0, 1, 0, 1). The full firmware string `SRV8.1.0-20211216` is in the login reply |
| Calendar (111/102) for the month | Same days as VMS |
| Search (112/101) for the day | 16 records, matching the VMS session (same times, sizes and locators). Searching again from just after the last record found nothing new, so 16 was not a page limit this time |
| Download (131) of the record VMS downloaded | 462 frames, 39 keyframes, 2560×1944, about 12 fps. Wire bytes 30,225,247, identical to VMS. Output is valid H.264 Annex-B (SPS/PPS/SEI/IDR). **The owner confirmed in VLC that the footage matches the VMS recording** |
| Replay (121 + 122/121) from a record start | 150 frames read, 2560×1944 |

Not yet established: whether 439 and the start-up queries are required (they were added while
diagnosing the download offset bug), paging under load, the meaning of the type bytes, seek, and the
replay's two extra connections.

## What this means for M0

The mechanism is **identified**: authenticated archive search (calendar and per-day records),
time-based replay with seek by reopen, and record download all exist over port 9000, with
H.264 inside RSFm frames. Next is task 3.5: a read-only Rust probe that reproduces
login → 111 → 112 → 121/131 for one known day and compares the results with VMS.
