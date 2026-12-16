# Vendor documentation and pyswann review (task 3.2)

- **Date:** 2026-12-16
- **Recorder under test:** DVR8-4980, firmware 8.1.0-20211216 (see [live.md](live.md))
- **Status:** complete. pyswann and the four Swann support articles have been reviewed.

## pyswann 0.0.29

Source: the PyPI sdist `pyswann-0.0.29.tar.gz`, read in a scratch directory outside
the repository. None of its code is copied here.

### Licence and reuse decision

- **MIT** (`License-Expression: MIT`, copyright 2026 Brendan), so it is compatible with this
  project's MIT/Apache-2.0 licence.
- **Decision:** use it as **reference only**. The specs forbid a Python runtime
  dependency, and pyswann has no playback support to reuse anyway. If we later port
  any non-trivial logic (for example the port-9000 framing or cipher), we keep the MIT notice
  in `THIRD_PARTY_NOTICES` and cite the source file.

### What it says about the hardware

- Swann V8 recorders are **RaySharp** OEM hardware. pyswann was validated on **one**
  recorder: a DVR8-4580RN on firmware V8.2.2-20240820. Our DVR8-4980 on 8.1.0 is a different
  model and an older firmware, so **nothing below is verified on our recorder yet**.
- **HTTP API on port 85** (the "web API", pyswann's default transport):
  - JSON over `POST /API/<Area>/<Item>/<Verb>?<YYYY-MM-DD@HH:MM:SS>`, body
    `{"version":"1.0","data":{...}}`, reply `{"result":"success","data":{...}}`.
  - Login is `POST /API/Web/Login` with **HTTP Digest** authentication. The reply carries an
    `X-csrftoken` header and a `session` cookie, and both are sent on later calls.
    `POST /API/Login/Heartbeat` keeps the session alive and `POST /API/Web/Logout` ends it.
  - Read-only endpoints it uses: `SystemInfo/Base/Get` (model, firmware, ports),
    `SystemInfo/Channel/Get` (alias, enabled state and per-channel stream URLs),
    `SystemInfo/Record/Get` (per-channel recording state, resolution, fps, bitrate),
    `StorageConfig/Disk/Get`, `NetworkConfig/NetBase/Get` (including an `rtsp_url` template),
    `AlarmConfig/...` and `Event/Check` (motion and other event push).
- **Native client service on port 9000:** a binary protocol obfuscated with
  a bit-permutation cipher ("ysf"). It handles login, heartbeat, status, motion events and
  remote snapshot capture.
- **No archive search, playback or download.** pyswann implements none of them, on
  either transport. That confirms the spec's warning: there is no open
  implementation of historical playback to lean on.

### Relevance to our open questions

| Question | What pyswann suggests | Status on our DVR |
|---|---|---|
| Firmware/model via API | `SystemInfo/Base/Get` | To verify |
| Camera actually connected (see live.md finding 1) | `SystemInfo/Channel/Get` `state`, plus video-loss state from events | To verify. This is the most promising source |
| Channel names | `SystemInfo/Channel/Get` `alias` | To verify |
| RTSP path | Its recorder reports `/rtsp/streaming?channel=01&subtype=0`; ours serves `/ch01/0` | Shows that firmware differs, which is why the template stays configurable |
| Archive search/replay | Not covered | Unknown |

## Swann support articles

The site returns HTTP 403 to automated fetches, so the owner pasted the article text on 2026-12-16.
None of the pasted pages included the "Applies to the listed products" model list, so
**whether the DVR8-4980 is officially listed is unconfirmed**.

### 4715764125337: Playback and export with Swann Security (PC/Mac)

How the official client presents the archive. This is UI behavior, **not** wire protocol:

- **Playback → Basic tab:** tick one or more channels and pick a date. **Dates that have
  recordings are marked**, then **Search**.
- After a search the user either **clicks a point on a timeline** to play from that time, or
  clicks **Play** to play "the first file".
- **Export:** a Download icon opens a **list of recordings (files)**. The user ticks files and chooses
  **AVI or MP4**, and the client saves them to a local "Video Saved Path".

What this implies, still to verify on the wire in 3.4 and 3.5:

1. Some query reports which days have recordings (a calendar or month map). That makes
   archive-bounds and calendar features (FR-12) plausible.
2. Search returns **discrete recording files** per channel and time range, which matches our
   `Recording` model better than a pure timeline.
3. Playback can start **at an arbitrary time** (timeline click). That suggests seek works
   by time, either through a replay stream opened at a time or by reopening.
4. **Download of whole files exists.** The AVI/MP4 choice is probably a client-side remux of the
   recorder's native stream, so the native container is still unknown. This supports the
   spec's temporary-file fallback if streaming replay proves hard.

### 24432542245273: Media/client port

- The default media/client port for firmware 7 and 8 is **9000**.
- On firmware 8 the port is shown at **Menu → Network → Port Configuration → Internal/External
  port**. This confirms that port 9000 (pyswann's RaySharp client service) is the
  port Swann's own apps use, so VMS playback very likely runs over 9000 rather than
  HTTP 85. To confirm in 3.4.

### 60259789314713: RTSP

- RTSP is "officially supported" only where the product manual documents it. It is intended
  for a trusted LAN, and Swann does not support third-party RTSP use. The per-device
  instructions sit behind an interactive selector that the paste did not capture.
- It says nothing about **recorded** footage over RTSP. Live RTSP works on our DVR
  (live.md), but whether it is official for the DVR8-4980 depends on its manual.
  Recommendation: check the DVR8-4980 manual for RTSP; this is not a blocker.

### 4715708219673: Swann Security setup (PC/Mac)

- No protocol detail. Minimum requirements for the official client: Windows 10+ /
  macOS 15, quad-core 3 GHz, 16 GB RAM, dedicated GPU. Useful only as a contrast with this
  project's lightweight target.
- It refers to a separate "Swann Security (VMX)" client. That is not reviewed and may be a
  newer client with the same protocol.

### Not mentioned anywhere

ONVIF, HTTP API, browser playback, archive limits, concurrent-user limits.

## Leads for 3.3 and 3.4

1. The DVR serves its **own web client on port 85** (`GET /` returns 200). A RaySharp web UI
   usually includes in-browser playback, so its JavaScript (fetched read-only from
   our own device) may name the HTTP archive search and playback endpoints. This is a lower-impact
   source than capturing VMS traffic.
2. If the web UI has no playback, characterize the VMS traffic as described in 3.4. The
   VMS playback flow above (date marks → search → file list or timeline → play or download)
   gives the narrow owner-driven steps to capture: one channel, one marked day, one play,
   one timeline seek and one download. It most likely runs over port 9000.
3. Check ONVIF (3.3) independently. Neither pyswann nor Swann's articles mention it.
