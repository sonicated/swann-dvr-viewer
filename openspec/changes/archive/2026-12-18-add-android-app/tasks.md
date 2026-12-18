## 1. Extract shared viewer logic (`viewer-core`)

- [x] 1.1 Create `crates/viewer-core` in the workspace and move `apps/viewer/src/recordings/download.rs` (writer, file naming, `.part` handling) into it with its tests; verify `cargo test --workspace` passes and the desktop download still produces a playable MP4
- [x] 1.2 Move the planner-driving part of `recordings/search.rs` into `viewer-core` behind a UI-independent update channel; verify the existing search tests pass and the desktop Recordings tab searches as before
- [x] 1.3 Split `recordings/playback.rs` into a UI-independent playback session in `viewer-core` (opener, shared kept-alive sign-in, seek, previous/next, open-session counter) and the egui view; verify the playback tests pass and a desktop download alongside playback still works on one sign-in
- [x] 1.4 Move the live tile driver (staggered start, bounded concurrency, `TileMachine` ticks, sub/main switching on enlarge) out of `apps/viewer/src/live` into `viewer-core`; verify the live tests pass and the desktop grid, enlarge and reconnect behave as before
- [x] 1.5 Move the demo backend and synthetic encoder from `apps/viewer/src/demo.rs` into `viewer-core` behind a `demo` feature; verify `cargo test -p viewer --features demo demo` passes and `SWANN_VIEWER_DEMO_SHOTS` still produces the four screenshots
- [x] 1.6 Run the desktop acceptance checks from `docs/acceptance.md` that do not need new hardware against the DVR; verify no behaviour change and record the run

## 2. Surface rendering in `media`

- [x] 2.1 Introduce a decoded-frame type and a `FrameSink` so the `Player` presents frames through a sink, with today's newest-picture slot as the desktop sink; verify all `media` tests pass unchanged and desktop CPU use per sub stream is unchanged
- [x] 2.2 Add an Android-only (`cfg(target_os = "android")`) `MediaCodecDecoder` using the `ndk` crate that renders to an `ANativeWindow` and supports re-targeting the output surface; verify `cargo ndk -t arm64-v8a check -p media` builds and a device test decodes a recorded sample stream
- [x] 2.3 Add the OpenH264-to-`ANativeWindow` software sink and the automatic per-stream fallback (configure failure, codec error, no output for a keyframe within a timeout), logged when taken; verify a device test that forces a MediaCodec failure still shows pictures
- [x] 2.4 Cross-build OpenH264 for `aarch64-linux-android` and `x86_64-linux-android` with the NDK as an early spike; verify the `.so` links and decodes the sample stream on an emulator, or record the blocker against the design risk

## 3. FFI crate (`mobile-ffi`)

- [x] 3.1 Create `crates/mobile-ffi` (`cdylib`, UniFFI proc-macros) with `Core::new(config_dir, log_dir, secret_store)`, the Tokio runtime and the `CoreError` enum mapped from `BackendError`; verify host unit tests construct `Core` and every `BackendError` variant maps to a distinct `CoreError`
- [x] 3.2 Add the `SecretStore` callback interface wired to `PasswordVault`, and profile load/save at a caller-given path; verify host tests with a fake store cover opt-in save, store failure to session-only, and that no API returns the password
- [x] 3.3 Add `test_connection`, `connect` and `disconnect` reporting live, search and replay separately; verify host tests against the mock backend reproduce the recorder-connection scenarios (invalid credentials, insufficient permission, live only)
- [x] 3.4 Add `LiveTile` (open, attach/detach surface, close, state listener) on the `viewer-core` live driver; verify host tests with the mock backend see Connecting → Live → Stale and that `close()` and drop both leave zero open handles
- [x] 3.5 Add `Search` (listener with `Complete`/`Partial` pages, cancel) and `Playback` (play, pause, seek, position, surface, close); verify host tests cover cancel mid-search, seek, and that opening a second playback closes the first
- [x] 3.6 Add `Download` taking a file descriptor, format and listener, with cancel; verify host tests write an MP4 and an `.h264` to a temp file descriptor and that cancel leaves the caller to delete a partial document
- [x] 3.7 Add the logging setup (daily rotation, seven days, redaction layer, logcat in debug only); verify a test that logs a connection finds no password or authenticated URL in the file
- [x] 3.8 Add the `demo` feature selecting the `viewer-core` demo backend; verify host tests list demo recordings and open demo live tiles without network access

## 4. Android project and build

- [x] 4.1 Create `apps/android` (Gradle Kotlin DSL, version catalog, committed wrapper, `minSdk 26`, current `targetSdk`, flavours `real` and `demo`, application ID settled per the design's open question); verify `./gradlew assembleRealDebug` builds an empty app
- [x] 4.2 Add the Gradle task that runs `cargo ndk` for arm64-v8a and x86_64 into `jniLibs` and UniFFI library-mode bindgen into generated sources, passing `--features demo` for the demo flavour; verify a clean build produces both ABIs and the app calls `Core::new` on a physical Android device
- [x] 4.3 Add `versionName`/`versionCode` derived from the workspace version and an About screen with licences and `NOTICE.md`; verify the About screen shows the workspace version and notices

## 5. Android platform services

- [x] 5.1 Implement `KeystoreSecretStore` (AES-256-GCM, non-exportable key, StrongBox when available, ciphertext in `noBackupFilesDir`, invalidation mapped to `Unavailable`); verify instrumented tests for save, load, delete and a deleted key leading to a password prompt
- [x] 5.2 Set `allowBackup="false"` and backup/data-extraction rules excluding all app data, `usesCleartextTraffic="false"`, and only the permissions in the design, including AndroidX's internal signature permission; verify `aapt dump permissions` lists no others and a `bmgr` backup test contains no app data
- [x] 5.3 Implement `CoreRepository`/`AppContainer` holding the single `Core`, and a `ProcessLifecycleOwner` observer that closes live and playback handles on `ON_STOP`; verify an instrumented test that backgrounds the app sees zero open sessions within 5 s
- [x] 5.4 Implement the network check before connecting and the local-network permission request where the platform defines one; verify that with Wi-Fi off the setup screen shows the unreachable message mentioning the local network
- [x] 5.5 Implement SAF downloads: persisted folder grant, automatic name with suffix, `.part` document with detached descriptor, rename on success, delete on cancel or failure, temp-file fallback for non-seekable providers; verify instrumented tests for success, existing name and cancel leaving no partial document
- [x] 5.6 Implement `DownloadService` (foreground, `dataSync`) with progress notification and cancel action, asking for notification permission only on first download; verify a download started then backgrounded completes and cancel from the notification removes the partial file
- [x] 5.7 Implement Share logs (zip into `cacheDir`, `FileProvider`, share sheet); verify the shared zip opens and contains redacted logs only

## 6. Android screens

- [x] 6.1 Setup and Settings screens (address, account, save password, channels and names, advanced ports, time zone, Test Connection with separate live/search/replay results); verify Compose tests on the demo flavour and a manual run against the DVR showing each result
- [x] 6.2 App navigation (persistent Live/Recordings control, back handling) and adaptive scaffolding by window size class; verify Compose tests for navigation and back from enlarged tile, fullscreen and player
- [x] 6.3 Live View: adaptive grid (one or two columns on narrow portrait, 1×1/2×2/3×3/4×2 on wider windows), a `SurfaceView` per visible tile attached to its `LiveTile`, state badges and LIVE indicator, tap to enlarge on the main stream, immersive landscape fullscreen; verify demo-flavour tests for four tiles visible in phone portrait, enlarge/back closing the main stream, and rotation not reopening streams
- [x] 6.4 Recordings: camera and date-range selection, search with Partial/Complete status, a lazy list sorted newest first with column sorting, unsupported-firmware message; verify demo-flavour tests with 10,000 rows scroll smoothly and keep position after returning from the player
- [x] 6.5 Player: play/pause, scrubber with seek, elapsed/duration, previous/next, fullscreen in landscape, download action with format choice; verify demo-flavour tests for seek, previous/next, rotation keeping position, and background/return restoring the position paused
- [x] 6.6 Map every `CoreError` to the same user messages as the desktop (credentials, permission, unreachable, firmware, unavailable footage) with retry where the specs require it; verify unit tests for the message mapping

## 7. CI, release and documentation

- [x] 7.1 Add the `android` job to `ci.yml` (NDK, Rust Android targets, `cargo-ndk`, clippy for `aarch64-linux-android`, Gradle lint, unit tests, `assembleRealRelease`, emulator tests on the demo flavour); verify the job passes on a branch and fails when a demo-flavour test is broken on purpose
- [ ] 7.2 Add APK signing to `release.yml` with the keystore from repository secrets, `apksigner verify`, the APK added to `SHA256SUMS.txt` and the draft release, and only the certificate fingerprint printed; verify a test tag produces a signed APK whose checksum and fingerprint match
- [ ] 7.3 Update the README (Android install by sideloading, signer fingerprint, permissions, limitations, building the app) and the Layout table; verify the README instructions install the APK on a clean phone
- [x] 7.4 Add an Android section to `docs/acceptance.md`; verify it lists each `android-app` scenario and the relevant live-view, search and playback scenarios

## 8. Device acceptance

- [ ] 8.1 Run the Android acceptance on the connected current phone against the DVR8-4980 (live grid, enlarge, reconnect, search, playback, seek, download, background closing, rotation, saved password, hardware and software decoding); verify results recorded in `docs/acceptance.md` with decode CPU and any fallback seen. Low-end-phone testing is out of scope, so compatibility remains unverified.
- [ ] 8.2 Check that the same day's search results and a downloaded MP4 match between desktop and Android for one camera; verify the comparison is recorded
- [ ] 8.3 Install the release APK over the previous release on a device and on a fresh device restored from backup; verify the upgrade keeps settings and the restored device starts at setup with no saved password
