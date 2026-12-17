## 1. Workspace and tooling

- [x] 1.1 Create the Cargo workspace (`apps/viewer`, `crates/recorder-core`, `crates/swann`, `crates/media`, `crates/test-support`, `tools/probe`, `docs/protocol`) with locked dependencies; verify `cargo build --workspace` succeeds
- [x] 1.2 Add `.gitignore` entries and a pre-commit/CI check blocking captures, credentials and footage; verify a test file in the capture directory is rejected
- [x] 1.3 Add CI matrix (Windows, Linux) running `cargo fmt --check`, `clippy -D warnings` and `cargo test`; verify both jobs pass on a clean branch

## 2. Core models and backend trait

- [x] 2.1 Implement models (`Channel`, `RecordingQuery`, `Recording`, `RecordingPage`, `LiveSource`, `PlaybackSource`, `Capabilities`) and the `RecorderBackend` trait; verify serde round-trip unit tests pass
- [x] 2.2 Implement UTC/recorder-timezone conversion with DST ambiguity handling; verify tests cover BST start/end and midnight-spanning ranges
- [x] 2.3 Implement the mock backend with synthetic archive data and a persistent "MOCK" marker; verify it can produce 10,000+ recordings and paging/error scenarios in tests

## 3. M0 protocol discovery (gate)

- [x] 3.1 Record exact DVR model, firmware and ports and verify live RTSP per channel (main/sub, codec, auth, 4 concurrent); verify results written to `docs/protocol/live.md`
- [x] 3.2 Review Swann docs and pyswann source and licence; verify written notes on applicable mechanisms and reuse decision in `docs/protocol`
- [x] 3.3 Check ONVIF Profile G and other standard interfaces on the DVR; verify outcome (supported or not) is documented
- [x] 3.4 If needed, characterize owner-authorized VMS search/play traffic on a test PC (redacted, private captures); verify a sanitized protocol note and synthetic fixtures exist and no raw capture is committed
- [x] 3.5 Build the `tools/probe` CLI: authenticate, list one channel's recordings for a known day, retrieve or play one clip by returned ID; verify output matches the official VMS for that day
- [x] 3.6 Validate paging/time limits, recording kinds, container/codec, session cleanup and seek support; verify the firmware matrix in `docs/protocol` is complete, or a blocker report is written and Track B is paused

## 4. Media engine spike

- [x] 4.1 Prototype libVLC, FFmpeg-based and Rust (retina + OpenH264) pipelines rendering RTSP into egui textures; verify measured latency, CPU and four-stream behavior are recorded for each
- [x] 4.2 Check seek, audio, portable packaging and redistribution licence of each candidate; verify a decision record names the chosen engine
- [x] 4.3 Implement the `media` crate API (open, play, pause, seek, stop, frame handoff, OpenH264 software decode behind a decoder trait that allows a hardware decoder later); verify unit/integration tests with a local sample stream and that stop releases all resources

## 5. Connection, settings and security

- [x] 5.1 Implement profile config (address, ports, RTSP template, timezone, channel selection/names) with non-secret persistence; verify a restart restores settings
- [x] 5.2 Implement opt-in keyring password storage with per-session prompt fallback and no plaintext fallback; verify tests with a stubbed keyring failure
- [x] 5.3 Implement tracing with redaction and log rotation; verify a test asserts passwords and authenticated URLs never appear in captured logs
- [x] 5.4 Implement Test Connection with distinct outcomes (auth, permission, unreachable, unsupported firmware) and separate live/search/replay capability reporting; verify each case against the mock and, manually, against the DVR
  - 2026-12-17: the viewer had no screen for 5.1/5.4 (settings only in `profile.json`, Test Connection only in `probe connect`). Added `apps/viewer/src/settings.rs`: first-run setup and Settings (address, username, password, save-password, advanced ports/RTSP template/time zone, channel selection and names with recorder labels as hints, Test Connection with live/search/replay reported separately). Opening it pauses live streams; saving reconnects.

## 6. Live View

- [x] 6.1 Implement the live RTSP source with credentials kept out of URLs and timeouts (5/15 s); verify a live tile shows channel 1 from the DVR
- [x] 6.2 Implement the per-tile state machine, stale-frame detection and bounded backoff with terminal auth errors; verify unit tests for transitions and retry limits
- [x] 6.3 Implement grid layouts (1×1, 2×2, 3×3, 4×2), empty tiles, names/state labels and LIVE indicator; verify layout tests for 1–8 tiles
- [x] 6.4 Implement enlarge, Escape, fullscreen and main/sub switching limited to verified variants; verify on Windows and Linux that superseded sessions are closed
  - Implemented; Linux verified on the DVR 2026-12-16 (`cargo test -p viewer -- --ignored dvr_enlarge`: 4 sub → 1 main → 4 sub, superseded sessions closed). Windows verified on the DVR 2026-12-17 with the same test. It first failed there: egui asserted on a 2560×1944 texture against the headless 2048 limit. Fixed by downscaling pictures that exceed the GPU's `max_texture_side` (`apps/viewer/src/texture.rs`, live and playback); the test now sets a real GPU limit.
- [x] 6.5 Implement staggered stream start, closure of hidden streams on layout/tab change and default muting with single-channel audio; verify no leaked sessions after 100 tab/layout toggles
- [ ] 6.6 Verify device acceptance tests 11–14 (four cameras, eight-channel layout, enlarge, single-camera interruption), marking eight-stream hardware validation outstanding if unavailable
  - Linux 2026-12-16 (`docs/acceptance.md`): 11 and 13 pass; 12 partial (empty channels show the DVR placeholder as LIVE, as in the official VMS; camera presence not reported); 14 and Windows outstanding; eight real cameras unavailable.
  - Windows 2026-12-17: 11 passes (owner confirmed four live cameras in the release viewer); 13 passes at test level (`dvr_enlarge`); 12 not run; 14 outstanding.

## 7. Recording search

- [x] 7.1 Implement the query planner (windowing, channel partitioning, concurrency limit 1–2, retry with backoff); verify unit tests for splitting and cancellation
- [x] 7.2 Implement dedup, repeated-cursor detection, boundary handling, merge/sort and Complete/Partial tracking; verify tests including overlap and midnight cases
- [x] 7.3 Implement All-retained traversal with archive bounds or required range, incremental results and cancel; verify completeness is not shown after cancel or failure
- [x] 7.4 Implement the virtualized, sortable recordings table and state banners (empty, partial, failed, offline); verify a 10,000-row mock list stays responsive
- [x] 7.5 Implement the left filter panel (camera checklist, Select All/Clear, date range, quick ranges, type filter, refresh) and tab-switch state preservation; verify a test that tab round trips preserve filters, results and scroll
- [ ] 7.6 Implement the real `swann` search against the verified protocol; verify device acceptance tests 2–4 against the official VMS (blocked until 3.6 passes)
  - Search, archive bounds (calendar) and the Recordings tab work against the DVR (`cargo test -p swann --test dvr_archive -- --ignored`). **Outstanding: acceptance tests 2–4 compared with the official VMS.**

## 8. Recording playback

- [x] 8.1 Implement the playback panel (video surface, transport controls, scrubber, info, fullscreen) with disabled-with-reason controls; verify mock-backed UI state tests
- [x] 8.2 Implement the single-session lifecycle, previous/next navigation and stopping live sessions on playback; verify only one playback session exists after rapid switching
- [x] 8.3 Implement the temp-file retrieval path (protected dir, size cap, progress, cancel, delete on close, startup sweep, disk-full handling); verify tests including simulated crash and disk-full
  - **Not applicable on verified firmware** (2026-12-17). The spec requires this fallback only "if direct streaming is not possible"; M0 verified direct replay streaming with seek (121 + 122/121, design decision 8), so no temporary files are written. `PlaybackSource::TempFile` stays in the model for firmware that may need it.
- [x] 8.4 Implement unavailable/overwritten footage and network-loss handling with retry; verify mock error-injection tests
- [ ] 8.5 Implement the real `swann` replay/retrieval per M0 findings; verify device acceptance tests 5–8 (known motion/continuous clips match VMS, pause/resume/stop, seek or disabled)
  - Replay source (`swann::replay`), seek by reopen and the playback panel work against the DVR (`cargo test -p swann --test dvr_archive -- --ignored`: first picture 1.1 s, seek to 19.5 s landed at 19.5 s). **Outstanding: acceptance tests 5–8 compared with the official VMS.**
- [x] 8.6 Implement recording download: the verified 131 download over the shared sign-in; MP4 remux without re-encoding, plus the original-stream option; folder choice with automatic, collision-free, safe file names; progress and cancel; the `.part` file removed on cancel, failure or a full disk. Verify:
  - the MP4 opens in VLC with the correct duration;
  - the original-stream file matches the DVR's bytes;
  - a cancelled download leaves no file;
  - downloading alongside playback works or is refused with a stated reason;
  - the DVR is unchanged.
  - Done 2026-12-17 (`cargo test -p viewer -- --ignored dvr_download`): MP4 38.55 s for a 38 s recording, decodes cleanly in ffmpeg; original stream written as received; downloads run alongside playback on the shared sign-in; cancel, failure and a full disk leave no file (unit tests); read-only replay, so the DVR is unchanged. **Deviation:** uses replay (121) instead of the 131 download, which returned empty files on 2026-12-17 (see design decision 11).

## 9. Packaging, documentation and release validation

- [ ] 9.1 Add parser robustness tests (malformed, oversized, truncated) and fuzz targets for the `swann` crate; verify they run in CI
  - Done 2026-12-17: `crates/swann/tests/robustness.rs` (12 tests: every truncation, seeded random and mutated input, lying length fields, size limits, for messages, headers, ysf, search/calendar replies, login reply, RSFm frames, the chunked media stream and SDP) runs with `cargo test`; no parser changes were needed. Fuzz targets `message`, `replies`, `media_stream`, `ysf` in `crates/swann/fuzz` and a CI `fuzz` job (nightly, 30 s each). **Outstanding: confirm the fuzz job passes on GitHub.**
- [ ] 9.2 Build portable Windows ZIP and Linux tar.gz/AppImage with bundled media libraries and licence notices; verify launch on clean Windows and Linux machines without admin rights
  - Done 2026-12-17: `scripts/package.sh` (ZIP on Windows, tar.gz on Linux, `.sha256`), `.github/workflows/release.yml` (both platforms on a `v*` tag, draft release with `SHA256SUMS.txt`). No media libraries to bundle: OpenH264 is compiled in, and the Windows C runtime is linked statically (`.cargo/config.toml`), so the exe imports only Windows system DLLs. Licence notices: `LICENSE-MIT`, `LICENSE-APACHE`, `THIRD-PARTY-LICENSES.html` (cargo-about, `about.toml`), `NOTICE.md` (H.264 patent and trademark notes). Windows package built and launched from the unpacked folder on the development PC. No AppImage (tar.gz plus a `.desktop` file instead). **Outstanding: launch on clean Windows and Linux machines; the release workflow's first run; code signing (not set up); the H.264 patent decision in `docs/media/spike-notes.md` before a public release.**
- [ ] 9.3 Write README (setup, ports, channels, limitations, firmware, troubleshooting, Linux requirements), SHA-256 checksums and build instructions; verify a reviewer can set up from the README alone
  - Done 2026-12-17: README user guide (download and checksum verification, first run, ports and advanced settings, using the viewer, supported firmware, limitations, troubleshooting, log and settings locations, Linux requirements) and build/packaging instructions. **Outstanding: a reviewer setting up from the README alone.**
- [ ] 9.4 Run full device acceptance tests 1–16 on Windows and Linux, including the one-hour four-camera soak with resource and DVR-recording checks; verify results are recorded and release stays blocked on any failure
