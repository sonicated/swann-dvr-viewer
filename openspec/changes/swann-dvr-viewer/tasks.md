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
- [ ] 4.3 Implement the `media` crate API (open, play, pause, seek, stop, frame handoff, OpenH264 software decode behind a decoder trait that allows a hardware decoder later); verify unit/integration tests with a local sample stream and that stop releases all resources

## 5. Connection, settings and security

- [ ] 5.1 Implement profile config (address, ports, RTSP template, timezone, channel selection/names) with non-secret persistence; verify a restart restores settings
- [ ] 5.2 Implement opt-in keyring password storage with per-session prompt fallback and no plaintext fallback; verify tests with a stubbed keyring failure
- [ ] 5.3 Implement tracing with redaction and log rotation; verify a test asserts passwords and authenticated URLs never appear in captured logs
- [ ] 5.4 Implement Test Connection with distinct outcomes (auth, permission, unreachable, unsupported firmware) and separate live/search/replay capability reporting; verify each case against the mock and, manually, against the DVR

## 6. Live View

- [ ] 6.1 Implement the live RTSP source with credentials kept out of URLs and timeouts (5/15 s); verify a live tile shows channel 1 from the DVR
- [x] 6.2 Implement the per-tile state machine, stale-frame detection and bounded backoff with terminal auth errors; verify unit tests for transitions and retry limits
- [ ] 6.3 Implement grid layouts (1×1, 2×2, 3×3, 4×2), empty tiles, names/state labels and LIVE indicator; verify layout tests for 1–8 tiles
- [ ] 6.4 Implement enlarge, Escape, fullscreen and main/sub switching limited to verified variants; verify on Windows and Linux that superseded sessions are closed
- [ ] 6.5 Implement staggered stream start, closure of hidden streams on layout/tab change and default muting with single-channel audio; verify no leaked sessions after 100 tab/layout toggles
- [ ] 6.6 Verify device acceptance tests 11–14 (four cameras, eight-channel layout, enlarge, single-camera interruption), marking eight-stream hardware validation outstanding if unavailable

## 7. Recording search

- [ ] 7.1 Implement the query planner (windowing, channel partitioning, concurrency limit 1–2, retry with backoff); verify unit tests for splitting and cancellation
- [x] 7.2 Implement dedup, repeated-cursor detection, boundary handling, merge/sort and Complete/Partial tracking; verify tests including overlap and midnight cases
- [ ] 7.3 Implement All-retained traversal with archive bounds or required range, incremental results and cancel; verify completeness is not shown after cancel or failure
- [ ] 7.4 Implement the virtualized, sortable recordings table and state banners (empty, partial, failed, offline); verify a 10,000-row mock list stays responsive
- [ ] 7.5 Implement the left filter panel (camera checklist, Select All/Clear, date range, quick ranges, type filter, refresh) and tab-switch state preservation; verify a test that tab round trips preserve filters, results and scroll
- [ ] 7.6 Implement the real `swann` search against the verified protocol; verify device acceptance tests 2–4 against the official VMS (blocked until 3.6 passes)

## 8. Recording playback

- [ ] 8.1 Implement the playback panel (video surface, transport controls, scrubber, info, fullscreen) with disabled-with-reason controls; verify mock-backed UI state tests
- [ ] 8.2 Implement the single-session lifecycle, previous/next navigation and stopping live sessions on playback; verify only one playback session exists after rapid switching
- [ ] 8.3 Implement the temp-file retrieval path (protected dir, size cap, progress, cancel, delete on close, startup sweep, disk-full handling); verify tests including simulated crash and disk-full
- [ ] 8.4 Implement unavailable/overwritten footage and network-loss handling with retry; verify mock error-injection tests
- [ ] 8.5 Implement the real `swann` replay/retrieval per M0 findings; verify device acceptance tests 5–8 (known motion/continuous clips match VMS, pause/resume/stop, seek or disabled)
- [ ] 8.6 (Optional, M4) Implement explicit export; verify the exported file opens in VLC with correct timing and the DVR is unchanged

## 9. Packaging, documentation and release validation

- [ ] 9.1 Add parser robustness tests (malformed, oversized, truncated) and fuzz targets for the `swann` crate; verify they run in CI
- [ ] 9.2 Build portable Windows ZIP and Linux tar.gz/AppImage with bundled media libraries and licence notices; verify launch on clean Windows and Linux machines without admin rights
- [ ] 9.3 Write README (setup, ports, channels, limitations, firmware, troubleshooting, Linux requirements), SHA-256 checksums and build instructions; verify a reviewer can set up from the README alone
- [ ] 9.4 Run full device acceptance tests 1–16 on Windows and Linux, including the one-hour four-camera soak with resource and DVR-recording checks; verify results are recorded and release stays blocked on any failure
