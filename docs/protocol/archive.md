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
u32 flags}`, one per day **with** recordings. The meaning of `flags` is unknown: values vary
from day to day (for example `0x01000000`, `0x01000028`) with the top byte always `0x01` so far.
A range with no recordings is answered with **ack 1**, not an empty list (see "Empty results").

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

- **No paging.** One request returns every matching record: 81 records for one busy channel-day
  and 175 for a multi-day range, equal to the union of the per-day searches (task 3.6). There is no
  cursor; a client that wants bounded requests splits by day itself.
- **Overlap, inclusive at both ends.** A record is returned if `[rec.start, rec.end]` intersects
  `[start, end]`, counting touching seconds: `[rec.start, rec.start]` and `[rec.end, rec.end + 60 s]`
  both return it, `[rec.end + 1 s, …]` does not. A record spanning a day boundary therefore appears
  in both days' searches; deduplicate on (channel, start, locator).
- **Type mask (offset 20).** Only `0xFFFFFFFF` and bit 2 (`0x4`) were accepted; every other single
  bit was rejected with ack 1. Bit 2 returned the same records as all-ones, and every record seen has
  type bytes `00 00 01 00`. That fits "motion" (the owner's recorder records on motion) but it is not
  proven, so the app shows the type as **Unknown** and offers no type filter on this firmware.
- All observed records were clips of about 40 s.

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
- **Seek = a new 121 request** with a new start time, on new connections. Verified: replay from
  a record's start + 15 s delivers a first frame 15.0 s into the record.
- Replay started in a gap (no recording at that time) skips to the start of the next record.
- VMS opened **three** connections per playback: one empty (opened and closed), one that received
  about 13 KB, and one that received the stream (about 23 MB over 20 s). The roles of the first two are unknown.
- **`122/121` (no payload) on the media connection starts the flow.** Verified: without it the
  recorder acks the 121 and then sends nothing. VMS also sent `122/122` and `122/121` again
  during playback, probably pause and resume (not needed by the app, which can stop and reopen).
- Closing the connections ends the session: 12 replays opened and closed in a row and 2 replays
  at once all succeeded, with no sign of leaked sessions on the recorder.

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
- `RSFm` header (40 bytes, LE): byte 4 frame kind (`'I'` keyframe, `'P'` delta), u32 payload
  length at 12, **u64 timestamp in µs at 16**, u16 width at 32, u16 height at 34. Other fields unknown.
- Chunk prefix: `u16 flags` (0 replay/download, 1 live), `u16 chunk_count`, `u32 frame_no`,
  `u16 chunk_index`, `u16 len`. Chunks are 1400 bytes for replay/download, 8192 for live.
  A chunk with `len = 0` ends the stream.

### Timestamps

The RSFm timestamp counts µs from the Unix epoch but holds the recorder's **local wall clock read as
UTC**: a frame from a record that search reports as starting at 10:00:00 local carries
10:00:00 "UTC" (measured offset +0.9 s, the first frame after the start second). Search times are
local too. So both are converted with the configured recorder time zone (`RecorderClock`), never
treated as UTC.

## Observations to follow up

1. **Recorder clock:** the live frame clock read **+3601 s** against the PC clock (task 3.6). In
   December the UK is on GMT, so the recorder's wall clock appears to be one hour ahead: probably a
   DST or time-zone setting on the DVR. The owner confirms the recorder clock is an hour ahead and
   was never changed by them, so this is the recorder's own setting (factory time zone or DST rule).
   The app must not assume the PC and recorder agree: it shows recorder wall-clock time, which is
   what the DVR's own screen and VMS show, and should warn when the measured skew is large. Recheck
   after the March BST change to see whether the offset follows DST.
2. 439, 626 and the 890 status replies are not decoded and **not required** (below). 890/611
   contains channel names and is likely the per-channel status (video loss), which would fix
   live.md finding 1. To be decoded with live view work.
3. Still open: calendar `flags`, the type bytes, and the roles of the extra replay connections.

## Empty results

Search and calendar answer "nothing found" with **ack 1** and no payload, the same ack that a
rejected type mask gets. The client returns an empty list for ack 1 and an error for any other
non-zero ack. A channel with no camera (CH5–8 on the test recorder) searches as empty.

## Probe verification (task 3.5), 2026-12-16

`tools/probe archive`, run against the DVR (CH1, one known day):

| Step | Result |
|---|---|
| Login (31) + client info (439) + start-up queries (890/611, 890/610, 211/502, 626) | OK. Session key changes per login. Acks match VMS (0, 1, 0, 1). The full firmware string `SRV8.1.0-20211216` is in the login reply |
| Calendar (111/102) for the month | Same days as VMS |
| Search (112/101) for the day | 16 records, matching the VMS session (same times, sizes and locators). Searching again from just after the last record found nothing new, so 16 was not a page limit this time |
| Download (131) of the record VMS downloaded | 462 frames, 39 keyframes, 2560×1944, about 12 fps. Wire bytes 30,225,247, identical to VMS. Output is valid H.264 Annex-B (SPS/PPS/SEI/IDR). **The owner confirmed in VLC that the footage matches the VMS recording** |
| Replay (121 + 122/121) from a record start | 150 frames read, 2560×1944 |

## Validation (task 3.6), 2026-12-16

`tools/probe investigate`, read-only, against the same recorder:

| Question | Finding |
|---|---|
| Paging | None. Up to 175 records in one reply; multi-day result = union of per-day results; a day-by-day traversal never repeated a record or stalled |
| Boundaries | Overlap test, inclusive at both ends (Search section) |
| Empty result | Ack 1, not an empty list |
| Record kinds | Only one type seen; bit 2 is the only single-bit mask accepted. Shown as Unknown |
| Calendar | Days only for channels with recordings; flags vary, meaning unknown |
| Codec / container | H.264 Annex-B in RSFm frames, main 2560×1944 at about 10–12 fps, sub 704×480 |
| Timestamps | Local wall clock encoded as UTC (Timestamps section) |
| Seek | By reopening at a time: verified to the second. From a gap, playback starts at the next record |
| Session cleanup | Closing connections is enough; 12 sequential and 2 concurrent replays all OK |
| Start-up queries | **Not required**: login alone, then search and replay, works. The client now logs in without 439 and the 890/211/626 queries by default |

Synthetic fixtures for these behaviours are unit tests in `crates/swann` (`client.rs`, `msg.rs`,
`media.rs`); no captured bytes are committed.

## What this means for M0

The mechanism is **identified**: authenticated archive search (calendar and per-day records),
time-based replay with seek by reopen, and record download all exist over port 9000, with
H.264 inside RSFm frames. Tasks 3.5 and 3.6 reproduced and validated it from Rust; the M0 archive
exit criterion is met for firmware 8.1.0-20211216.

## Test Connection (task 5.4), 2026-12-16

`tools/probe connect` runs the viewer's Test Connection checks (`recorder_core::connection`)
through the real backend (`swann::backend::SwannBackend`), read-only, against the same recorder:

| Case | Result |
|---|---|
| Correct credentials | Signed in; firmware `8.1.0-20211216` read from the login reply and matched to the verified list. Live (RTSP DESCRIBE on CH1 sub, Digest auth), search (last 24 h on CH1) and replay (first frame of a found record) each **available**, checked separately. 1.1 s; no handles left open |
| Wrong password | Login ack → `InvalidCredentials`, no automatic retry. A correct login straight afterwards still worked (no lockout after one attempt) |
| Closed port (`--port 9`) | `Unreachable` (connection refused), 0.1 s |
| No such host on the LAN | `Unreachable` (no route to host), 3 s, within the 5 s connect timeout |

Not reproducible on this recorder and covered by unit and mock tests instead: permission errors
(IP/MAC filter, disabled account, RTSP 403), unsupported login protocol and unverified firmware
(search and replay then reported unavailable with the reason).

## Archive bounds (task 7.6), 2026-12-16

`SwannBackend::get_archive_bounds` walks the calendar (111/102) back one month per request, as
verified above, starting a couple of days past the PC's date (the DVR clock ran about an hour
ahead of the PC on 2026-12-16), and stops after three empty months once footage is found (at most
60 months). Bounds are the first day with recordings, from local midnight, to the end of the last
such day. `cargo test -p swann --test dvr_archive -- --ignored` on the test recorder: bounds
14–16 Dec 2026 (recorder days), found in under 0.1 s; a search of the week before the first day
returned nothing, the first and last days returned 100 and 167 records. "All retained footage"
searches from the first day to whichever is later, the last day or the PC's current time.

## Session keepalive and replay sessions, 2026-12-16

Found when a seek during playback failed with "ack 1 for message type 121". Read-only experiments
against the test recorder (firmware 8.1.0-20211216):

| Case | Result |
|---|---|
| Replay from start, 24 s, 33 s and at the end of a 34 s record | All OK |
| Second replay on the **same** sign-in while the first is open | OK |
| Replay on a sign-in idle (no heartbeat) for 5 s | OK |
| Replay on a sign-in idle for 20, 40 or 70 s | **Refused, ack 1** |
| Heartbeat (32) every 5 s for 45 s, then replay | OK; each heartbeat answered (ack 0) in 4–34 ms |
| Replay on a **second** sign-in while another sign-in is replaying | **Refused, ack 322** |
| The same, after the first sign-in's replay has closed | OK |

Consequences, implemented:

- A sign-in expires somewhere between 5 and 20 s without a heartbeat, and media requests on it are
  then refused with ack 1. `SwannBackend::connect` starts a keepalive thread that sends a
  heartbeat every 5 s (`Session::keepalive`, which reads the reply) for as long as anything still
  holds the session, including a playing `ReplaySource`.
- Only one sign-in can replay at a time. The viewer opens every replay over one shared sign-in,
  re-established once if a replay is refused. Ack 322 is reported as "the recorder is already
  playing back for another sign-in", which can also be another client such as the Swann app.
- Hardware regression tests: `cargo test -p swann --test dvr_archive -- --ignored`
  (`seek_after_a_long_pause_still_works`) and `cargo test -p viewer -- --ignored
  dvr_playback_opener`.
