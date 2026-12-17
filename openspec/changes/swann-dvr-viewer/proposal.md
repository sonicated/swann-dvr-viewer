## Why

The Swann DVR8-4980 can only be browsed with the Windows-only Swann Security VMS, which needs a vendor client, and offers no Linux option. Live RTSP already works for all four connected cameras, but nothing open can search or play the recordings on the DVR's hard drive. We want one lightweight native viewer for live video and existing footage on Windows and Linux, with no vendor client, cloud login or recording server.

## What Changes

- New Rust desktop application (Cargo workspace) that connects to one DVR on the LAN with the user's own credentials.
- **Live View**: simultaneous live streams from 1–8 selected channels (2×2 default, other layouts, enlarge and fullscreen), with per-tile state, bounded-backoff reconnection and main/sub stream selection.
- **Recordings**: search the DVR's real archive by camera and time range, merge results into one chronological list, and browse the whole retained archive with a cancellable traversal that never claims completeness it has not proven.
- **Playback**: play a selected historical recording in-app (direct stream, or protected temporary-file retrieval if streaming is not possible). Never substitute live video.
- **Download**: save a selected recording to a chosen folder as MP4 (correct timing, no re-encoding) or as the original H.264 stream.
- **Protocol discovery (M0)**: the DVR's archive search/replay interface is unverified. A gated investigation, a read-only probe CLI and documented findings come before any production backend. UI work may use a clearly labelled mock backend, but release is blocked until the real backend passes hardware acceptance tests.
- Security and reliability: read-only DVR access, opt-in protected password storage, redacted logs, no telemetry, bounded timeouts, memory and concurrency.
- Portable Windows ZIP and Linux tar.gz/AppImage, README, checksums, licence notices, and CI (fmt, clippy, tests) on both platforms.

Out of scope: recording a second copy of streams, any DVR configuration/deletion/formatting/firmware/user changes, cloud or internet access, video analytics, replicating the VMS UI.

## Capabilities

### New Capabilities
- `recorder-connection`: connection profile, authentication, identity/capability reporting, channel configuration, time zone, and secure credential handling.
- `live-view`: multi-camera live grid, enlargement/fullscreen, stream quality selection, stale/error state and per-channel reconnection.
- `recording-search`: archive queries by channel and time, paging/window traversal, merge/dedup/sort, completeness reporting, and result-state distinctions.
- `recording-playback`: in-app playback of historical recordings, transport controls and seek, session lifecycle, temporary-file retrieval and cleanup, unavailable-footage handling, and downloading recordings to files.
- `protocol-discovery`: the M0 gate that establishes and documents a verified archive search and replay mechanism, or reports a blocker.
- `distribution`: portable packaging, documentation, checksums/licences and cross-platform CI.

### Modified Capabilities
<!-- None: greenfield project, no existing specs. -->

## Impact

- New code: workspace with `apps/viewer`, `crates/recorder-core`, `crates/swann`, `crates/media`, `crates/test-support`, `tools/probe`, and `docs/protocol`.
- Dependencies: egui/eframe, Tokio, reqwest, serde, chrono/chrono-tz, tracing, an OS credential-store crate, an MP4 muxer, and a media engine (libVLC or FFmpeg, chosen by spike). Redistribution licences must be reviewed.
- External systems: the Swann DVR8-4980 (RTSP 554, HTTP 85, client port 9000, all configurable) and, for M0 only, the owner's VMS client on a test PC.
- No change to DVR state. Captures, credentials and footage must never be committed.
