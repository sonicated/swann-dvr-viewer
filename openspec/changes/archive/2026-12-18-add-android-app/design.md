## Context

The workspace already separates the recorder from the UI (archived design, decisions 1 and 3):

- `recorder-core`: the backend trait, models, search planner, live-tile state machine (`TileMachine`), profile, password policy (`PasswordVault` over a `SecretStore` trait), redaction, time zones. No UI, no protocol.
- `swann`: the verified port-9000 client and `SwannBackend`, plus the replay `Source`.
- `media`: `Source` (Annex-B access units from RTSP via retina, or DVR replay), `VideoDecoder` (OpenH264 to RGBA `Picture`), `Player` (its own thread; play, pause, seek, pacing, newest-picture hand-off), MP4 remux.
- `apps/viewer`: egui UI, but also UI-independent logic that a second app needs: `recordings/search.rs` (drives the planner), `recordings/download.rs` (no egui at all: writer, file naming, `.part` handling), and the session half of `recordings/playback.rs` (shared kept-alive playback sign-in, open/seek/prev/next; the recorder allows only one sign-in to replay at a time).

Constraints carried over: read-only recorder access, credentials never in URLs, logs or arguments, bounded queues, untrusted stream data, LAN only, no telemetry. See proposal.md for motivation and `specs/android-app` for behaviour.

## Goals / Non-Goals

**Goals:**
- One implementation of everything that touches the recorder, shared by desktop and Android; Kotlin holds only UI, Android platform services and lifecycle.
- Video frames never cross the Rust/Kotlin boundary: Kotlin hands Rust a `Surface`, Rust decodes and renders into it.
- The desktop app keeps working unchanged after the extraction (same tests, same behaviour).
- Leave room for an iOS app later without designing for it now (UniFFI also generates Swift).

**Non-Goals:**
- Google Play distribution, AAB, Play policy work.
- Picture-in-picture, background live view, motion notifications, push of any kind.
- Audio (the DVR advertises none), pinch-to-zoom, Android TV and Wear layouts.
- Remote access from outside the LAN, multiple recorders.

## Decisions

### 1. Layering

```
┌──────────────────────── apps/android (Kotlin) ────────────────────────┐
│ Compose screens: Setup/Settings · Live · Recordings · Player · About  │
│ ViewModels (StateFlow)  ·  Navigation  ·  ProcessLifecycle observer   │
│ Platform services: KeystoreSecretStore · SAF downloads +              │
│   DownloadService (foreground, dataSync) · log sharing (FileProvider) │
│ SurfaceView per tile / player  ──── Surface ────┐                     │
└────────────────────────────┬────────────────────┼─────────────────────┘
                 UniFFI-generated Kotlin bindings │ (JNI, ANativeWindow)
┌────────────────────────────┴─ crates/mobile-ffi ┴─────────────────────┐
│ Core (Tokio runtime, logging) · LiveTile · Search · Playback ·        │
│ Download handles · callback interfaces for state/progress/secrets     │
└────────────────────────────┬──────────────────────────────────────────┘
┌────────────────────────────┴─ crates/viewer-core ─────────────────────┐
│ live tile driver · search driver · playback session (shared sign-in) │
│ download writer + naming · (demo backend, feature-gated)             │
└──────────┬──────────────────────┬──────────────────────┬──────────────┘
   recorder-core               swann                    media
 (model, planner,        (port-9000 client,     (RTSP/replay Source, Player,
  TileMachine, vault)     SwannBackend)          OpenH264 + MediaCodec, MP4)
```

`apps/viewer` depends on `viewer-core` too, so both apps call the same drivers.

### 2. Extract `viewer-core` before writing any Android code

Move `download.rs` as is, the planner-driving part of `search.rs`, and the non-egui session logic of `playback.rs` (opener, shared sign-in, prev/next, seek, the open-session counter) into `crates/viewer-core`; the live tile driver (staggered start, bounded concurrency, `TileMachine` ticks, stream switching for enlarge) moves there from `apps/viewer/src/live`. The egui code keeps only drawing and input. The desktop's existing tests move with the code and must pass unchanged.

*Alternatives:* put the logic directly in `mobile-ffi` (two diverging copies of the playback and download rules); keep it in `apps/viewer` and depend on the binary crate (not possible cleanly, and drags egui into Android).

### 3. FFI with UniFFI, coarse handles, Rust owns the threads

`crates/mobile-ffi` is a `cdylib` using UniFFI proc-macros. Its API is a handful of objects rather than the backend trait:

- `Core::new(config_dir, log_dir, secret_store)`: owns the Tokio runtime, the `PasswordVault`, the logging subscriber and the one `SwannSession` (and its shared playback sign-in).
- `Core.load_profile / save_profile / test_connection / connect / disconnect`.
- `Core.open_live(channel, quality, listener) -> LiveTile` with `attach_surface(surface)`, `detach_surface()`, `close()`; `listener` receives `TileState` changes.
- `Core.search(request, listener) -> Search` with `cancel()`; the listener gets pages tagged `Complete` or `Partial(reason)`.
- `Core.open_playback(recording, listener) -> Playback` with `play / pause / seek / position / attach_surface / close`.
- `Core.download(recording, format, target_fd, listener) -> Download` with `cancel()`.

Long operations are UniFFI `async` functions or return handles at once and report through callback interfaces, which Kotlin wraps as `Flow`/`StateFlow`. Every handle has an explicit `close()`; Kotlin calls it from `ViewModel.onCleared` and the lifecycle observer, and Rust also closes on drop as a backstop. Errors cross as one `CoreError` enum mirroring `BackendError` (credentials, permission, unreachable, timeout, unsupported firmware, unavailable footage), so Kotlin can show the same distinct messages as the desktop. Passwords cross only inbound, in `Credentials`, and are never returned to Kotlin.

*Alternatives:* hand-written JNI (more unsafe glue, no async, no generated types); exposing `RecorderBackend` directly (pushes orchestration into Kotlin and duplicates the drivers); a local HTTP/WebSocket server in Rust (extra attack surface, frame copies).

### 4. Decode and render in Rust into the app's `Surface`

`media` gains an output abstraction so the `Player` no longer assumes RGBA:

- The decoder returns a decoded frame that is either an RGBA `Picture` (desktop) or a pending hardware output buffer, and the `Player` calls a `FrameSink::present(frame)` when the frame is due (immediately for `Pacing::Live`, at its timestamp for `Pacing::Realtime`). The desktop sink is today's newest-picture slot; frame counting, stale detection, seek and frame dropping stay in the `Player` for both.
- On Android (`cfg(target_os = "android")`, `ndk` crate) a `MediaCodecDecoder` configures `video/avc` from the in-band SPS/PPS, queues access units, and its sink releases output buffers with render=true into an `ANativeWindow` obtained from the Kotlin `Surface`. Rotation or a recreated `SurfaceView` re-targets the codec with `AMediaCodec_setOutputSurface` (API 23+), so the stream is not reopened.
- The software fallback is the existing `OpenH264Decoder` with a sink that locks the `ANativeWindow` (RGBA_8888) and copies the picture in. The player switches a stream to it when MediaCodec fails to configure, reports an error, or produces no output for a keyframe within a timeout; the switch is logged.

*Alternatives:* Kotlin `MediaCodec` fed access units over FFI (one FFI call per frame and a second copy of pacing and seek logic); ExoPlayer/Media3 (has RTSP but cannot play the proprietary port-9000 replay, and its error/stall states do not map to the honest tile states); OpenH264 only (a 2560×1944 main stream is heavy on phone CPUs and drains the battery).

### 5. Kotlin app structure

Single activity, Jetpack Compose, Navigation Compose, one ViewModel per screen, Material 3 with window size classes for the phone/tablet layouts (`specs/android-app`, Adaptive layouts). A process-wide `CoreRepository` holds the one `Core` so the download service and the screens share the recorder sign-in. Sessions belong to ViewModels, which survive rotation; only the `Surface` is detached and re-attached. A `ProcessLifecycleOwner` observer closes every live and playback handle on `ON_STOP` (Android already delays this event across configuration changes) and the visible screen reopens what it needs on `ON_START`, the player restoring its position paused. Dependency injection is manual (a small `AppContainer`) to keep the build simple; Hilt is not needed at this size.

### 6. Password storage

Kotlin implements the `SecretStore` callback interface from `recorder-core`, so the vault's policy (opt-in, session-only on failure, no plaintext fallback) is the shared Rust code. The Kotlin store keeps an AES-256-GCM key in the Android Keystore (non-exportable, StrongBox when present) and writes the IV and ciphertext to a file under `noBackupFilesDir`. `KeyPermanentlyInvalidatedException` or any decrypt failure maps to `SecretError::Unavailable`, which the vault already turns into a prompt. The manifest sets `allowBackup="false"` and `dataExtractionRules`/`fullBackupContent` that exclude everything, so neither the profile nor the ciphertext is backed up or transferred.

*Alternatives:* `EncryptedSharedPreferences` (deprecated in Jetpack Security); requiring biometric unlock per use (stronger, but asks on every launch; can be added later as an option).

### 7. Profile and files

The existing `Profile` JSON is loaded and saved by Rust at a path Kotlin passes (`filesDir/profile.json`), since `directories` has no Android mapping. Log files go to `filesDir/logs` with the desktop's daily rotation, seven-day retention and redaction layer; debug builds also log to logcat through the same redacting layer. "Share logs" zips the files into `cacheDir` and shares them through a `FileProvider`.

### 8. Downloads through the Storage Access Framework

The user picks a folder once with `OpenDocumentTree` (the grant is persisted) or a single file with `CreateDocument`. For a folder, Kotlin computes the automatic name with `viewer-core`'s naming function, adds the numeric suffix if a child exists, creates `<name>.part`, opens it `"rw"` and passes the detached file descriptor to Rust, which writes it as an ordinary `File` (the MP4 writer needs `Seek`). On success Kotlin renames the document to its final name; on cancel or failure it deletes it. If the provider cannot give a seekable descriptor, the writer goes to a bounded temporary file in `cacheDir` and Kotlin copies it into the document. Downloads run in a `DownloadService` (foreground service, type `dataSync`) with a progress notification and a cancel action; the notification permission is asked only when the user first downloads, and a refusal does not block the download.

### 9. Networking and permissions

Manifest permissions: `INTERNET`, `ACCESS_NETWORK_STATE`, `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC`, `POST_NOTIFICATIONS`, and the local-network permission on Android versions that enforce one for LAN connections. AndroidX also declares an app-specific, signature-protected `DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION` for internal broadcast receiver compatibility; it grants no access to user data or devices. No cleartext HTTP is used (RTSP and port 9000 are raw sockets), so `usesCleartextTraffic="false"`. Before connecting, Kotlin checks `ConnectivityManager`; with no Wi-Fi or Ethernet the unreachable message mentions the local network (`specs/android-app`, Local network operation). Timeouts are the shared 5/15 s defaults.

### 10. Build

- `apps/android` is a Gradle project (Kotlin DSL, version catalog, committed wrapper), `minSdk 26`, current stable `targetSdk`.
- A Gradle task runs `cargo ndk -t arm64-v8a -t x86_64 build --release -p mobile-ffi` into `jniLibs`, then UniFFI's bindgen in library mode generates the Kotlin bindings from the built `.so`, so Kotlin and Rust cannot drift.
- One APK containing both ABIs; `versionName` from the workspace version, `versionCode` derived from it.
- OpenH264 is built from source for Android by the `openh264` crate's build script with the NDK's clang.
- Flavours `real` and `demo`; `demo` builds `mobile-ffi` with the `demo` feature, which uses the synthetic cameras and recordings moved from `apps/viewer/src/demo.rs` into `viewer-core` behind the same feature.

### 11. CI and release

A new `android` job in `ci.yml`: install the NDK, Rust Android targets and `cargo-ndk`; `cargo clippy` for `aarch64-linux-android`; Gradle `lint`, `testRealDebugUnitTest`, `assembleRealRelease` (unsigned) and `connectedDemoDebugAndroidTest` on an x86_64 emulator. `release.yml` adds a job that decodes the keystore from repository secrets, builds and signs the APK with `apksigner`, adds it to `SHA256SUMS.txt` and the draft release, and prints only the certificate fingerprint.

## Risks / Trade-offs

- [MediaCodec quirks: some decoders reject the DVR's stream or the 2560×1944 main stream exceeds the device's limits] → Check `MediaCodecInfo` limits before choosing, automatic OpenH264 fallback per stream, and acceptance on the connected current phone. Low-end-device compatibility remains unverified.
- [Software decoding of eight tiles on a phone is hot and battery-hungry] → Sub streams only in grids, hidden tiles never decode, streams close in the background; log decode CPU in the acceptance run.
- [OpenH264 cross-build for the NDK fails or needs patching] → Build it in the first Android task as a spike; if it fails, ship hardware-only decoding with a clear error and keep fallback as a follow-up (specs would need amending).
- [The extraction changes desktop behaviour] → Extract first, in its own commits, with the existing tests and the desktop acceptance checks before any Android code depends on it.
- [UniFFI async plus cancellation leaks recorder sessions] → Explicit `close()` on every handle, drop backstop, and the existing open-handle counters asserted in Android instrumented tests.
- [Android's local-network permission changes how LAN connections are granted] → Declare and request it where the platform defines it; the acceptance run covers the newest Android version available.
- [Cloud document providers give non-seekable descriptors] → The temporary-file path in decision 8.
- [Losing the release keystore blocks upgrades] → Keep an offline backup of the keystore outside the repository; document the recovery (users would have to uninstall).
- [H.264 patent position differs for a source-built OpenH264] → Same as the desktop build; reuse `docs/packaging/NOTICE.md` in the About screen; hardware decoding uses the device's own licensed codec.

## Migration Plan

No data migration: the desktop app's files are untouched and the Android app starts from its setup screen. Delivery order: extract `viewer-core` and switch the desktop app to it; add the `media` output abstraction; build `mobile-ffi` with host tests; then the Android app, demo flavour, CI and release signing. Rollback is not publishing the APK; desktop releases are independent.

## Open Questions

- ~~The Android application ID~~ Settled: `io.github.sonicated.swanndvrviewer` (the demo flavour adds `.demo`, so both install side by side). It cannot change after the first signed release.
- Whether to also publish per-ABI APKs to save download size; the universal APK is enough for the first release.
