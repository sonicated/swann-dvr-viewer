## Context

Greenfield repository; no existing code or specs. Live RTSP is confirmed on `rtsp://<host>:554/ch01/0` for four channels. The DVR's archive search/replay interface is unverified: the official Swann VMS 2.15.0 (Windows) can do it, the Swann V8 firmware uses a proprietary client interface (client port 9000, HTTP 85), and pyswann research on related hardware is unproven for the DVR8-4980. See proposal.md for motivation and the specs for requirements.

## Goals / Non-Goals

**Goals:**
- Ship live viewing early and independently of archive work.
- Isolate everything recorder-specific behind a backend trait so the unverified archive protocol cannot leak into UI or media code.
- Make "not yet verified" a first-class, visible state rather than faked success.

**Non-Goals:**
- Committing to a wire protocol before M0 evidence exists.
- Multi-recorder support, remote/internet access.

## Decisions

1. **Cargo workspace with a backend trait (`recorder-core`)** mirroring the conceptual `RecorderBackend` contract; `swann` implements it, `test-support` provides a labelled mock. Alternative: one crate with modules, rejected because the protocol layer needs fuzz/fixture testing and a hard dependency boundary from the GUI.
2. **Two-track delivery**: Track A (live RTSP viewer, mock-backed Recordings UI) proceeds in parallel with Track B (M0 discovery → probe CLI → real `swann` backend). A hard gate: M2 sign-off and release require Track B's hardware acceptance. Alternative: serial delivery, rejected because live is already known to work and gives early value.
3. **GUI: egui/eframe; async: Tokio.** Backend calls run on Tokio tasks with deadlines and cancellation tokens and report to the UI through channels; the UI thread never blocks. Alternative: Tauri/Qt, rejected for footprint and packaging weight.
4. **Media engine decided by spike, behind the `media` crate API** (open source, play/pause/seek, frame/texture handoff, stop). Candidates: libVLC, FFmpeg (bindings or a piped process), and an in-process Rust pipeline (retina RTSP client + OpenH264 decoder, BSD-licensed, no native media runtime to bundle). Recordings from the port-9000 client arrive as raw H.264 access units, so the engine must also accept packets rather than only URLs. Criteria: RTSP latency, embedding into egui (texture upload), seek on DVR footage, audio, portable packaging and licence (LGPL redistribution). An external player process is allowed only as a proof of concept and must not receive credentials in arguments. **Outcome (spike, 2026-12-16):** the in-process Rust pipeline (retina + OpenH264) was chosen for lowest latency and CPU, native packet input and no bundled runtime; see `docs/media/spike-notes.md`. Decoding is software only, behind a decoder trait so a hardware decoder can be added later.
5. **Live pipeline**: one independent decoder/stream state per tile, bounded frame queues that drop stale frames, no decoding of hidden tiles, staggered start with bounded concurrency, per-tile state machine (Connecting → Live → Stale → Reconnecting → Offline/Error) with exponential backoff, and auth/permission errors as terminal states. Sub stream `/1` is assumed only until verified in M0 step 1; auto quality selection stays disabled for any variant not verified.
6. **Credentials passed out-of-band**: RTSP descriptors keep credentials separate from the URL and the media layer injects them in-process. If the engine can only take userinfo URLs, they are built in memory, never logged or persisted, and log redaction is enforced by a tracing layer plus tests. Secrets use the OS keyring crate, opt-in, no plaintext fallback.
7. **Search orchestration in `recorder-core`**, independent of protocol: a query planner splits channel × time into windows sized from verified limits, runs one or two concurrent requests, dedups by backend ID (composite fallback documented per firmware), detects repeated cursors, and tags every page `Complete` or `Partial(reason)`. Completeness is computed, never assumed. Results live in an in-memory store feeding a virtualized table; time is stored as UTC with the recorder zone (chrono-tz) kept for display and DST disambiguation.
8. **Playback source abstraction**: `PlaybackSource` is either a replay stream or a bounded byte stream / temp file. The temp-file path uses a protected per-user directory, size cap, progress and cancel, deletion on close, and startup sweep. Which variant applies is decided by M0.
9. **Protocol discovery workflow** follows the ordered steps in the protocol-discovery spec. Captures are kept outside the repo (git-ignored directory and pre-commit check), only sanitized synthetic fixtures are committed, and findings land in `docs/protocol` with a firmware matrix. Parsers use checked arithmetic, length caps and fuzz/truncation tests because all DVR data is untrusted. Reuse of pyswann code is gated on a licence review.
10. **Distribution**: portable ZIP/tar.gz built in CI matrix (Windows, Linux) with fmt, clippy and tests, and licence notices. With the Rust pipeline there are no media libraries to bundle (OpenH264 is compiled in) and the Windows C runtime is linked statically, so a package is the executable plus notices (`scripts/package.sh`, `release.yml`).
11. **Download**: reads the recording by replay (121) over the shared, kept-alive playback sign-in, because the recorder lets only one sign-in replay at a time; replay of a recorded range arrives at LAN speed (a 50 s event in under 2 s). The record download (131), verified in task 3.5, returned empty files on 2026-12-17 and is not used until that is understood. MP4 is a remux of the H.264 access units with timestamps from the RSFm frame headers, without re-encoding; the original-stream option writes the Annex-B H.264 unchanged. Output goes to `<name>.part` in the chosen folder, renamed when complete and deleted on cancel, failure or a full disk. File names come from the camera name and recorder-local start time, made safe for Windows and Linux, with a numeric suffix instead of overwriting.

## Risks / Trade-offs

- [Archive interface proves unreachable or proprietary-only] → M0 reports the blocker; Live View ships; Recordings stays mock-labelled and release is blocked, per the spec.
- [Eight simultaneous streams exceed DVR or CPU limits] → Verify capacity in M0; bound concurrency; software decode of sub streams (measured about 5% of one core each), with a decoder trait leaving room for hardware decode; physical eight-stream test marked outstanding if hardware is absent.
- [Media engine integration into egui is awkward (frame copy cost)] → Early spike with 4×sub-stream load; reuse textures; fall back to the alternative engine.
- [LGPL/GPL redistribution obligations] → Licence review before choosing; dynamic linking with notices.
- [Time-zone/DST errors misplace clips] → UTC internal model, explicit ambiguity handling, fixtures around BST transitions, hardware test 4.
- [Firmware variation] → Capability probing and a documented firmware matrix; unsupported firmware yields a distinct message.

## Migration Plan

Not applicable (new application). Rollback is not deploying releases; the application never modifies the DVR.

## Open Questions

- Exact firmware version and archive transport (resolved by M0; shapes only the `swann` crate, not the specs).
- Whether event metadata, seek and archive bounds are exposed (the specs already require honest degradation).
- Windows code-signing certificate availability.
- Why the record download (131) now returns no frames (it worked in task 3.5). Downloads alongside playback were verified on 2026-12-17 (two replays on one sign-in).
