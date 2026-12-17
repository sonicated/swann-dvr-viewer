## Why

The viewer only runs on a Windows or Linux PC, but the most common moment to check a camera or a recording is away from the desk: from a phone on the home Wi-Fi. The hard part of the project, the verified port-9000 archive protocol, the search planner, the honest live-tile state machine and the RTSP/replay sources, is already isolated in UI-independent Rust crates, so an Android app can reuse it instead of re-implementing and re-verifying it.

## What Changes

- Add a native Android app (`apps/android`, Kotlin + Jetpack Compose) with the same features as the desktop viewer: setup and Test Connection, live grid with enlarge, recording search, playback with seek and previous/next, and download as MP4 or original H.264.
- Add a Rust FFI crate (`crates/mobile-ffi`) that exposes a coarse, UI-independent façade over `recorder-core`, `swann` and `media` to Kotlin through UniFFI-generated bindings. Kotlin never sees the wire protocol.
- Move the UI-independent viewer logic that currently lives in `apps/viewer` (search driving, playback session handling, download writer and file naming) into a shared crate (`crates/viewer-core`) used by both the desktop app and the FFI crate, so the two apps cannot drift in behaviour.
- Add a hardware decoding path in `media` for Android: Android MediaCodec (NDK) rendering straight to the app's `Surface`, with the existing OpenH264 decoder as a software fallback that draws into the same `Surface`. The `Player`'s pacing, seek and frame-dropping logic stays shared.
- Store the opt-in saved password with an Android Keystore key, never in plain text, and exclude app data from cloud and device-transfer backups.
- Adapt the interaction model to touch and the Android lifecycle: tap to enlarge, back to return, immersive landscape fullscreen, adaptive grids for phones and tablets, and all streams closed when the app leaves the foreground.
- Build signed APKs (arm64-v8a, x86_64) in CI and attach them, with checksums, to GitHub releases. No Play Store listing.
- Add an Android demo build flavour backed by the existing synthetic cameras so the UI can be tested on an emulator without a DVR.

## Capabilities

### New Capabilities
- `android-app`: Behaviour specific to the Android app: touch navigation and adaptive layouts, lifecycle handling, LAN-only operation, video decoding on the device, Android password storage and backups, download destinations, permissions, and the demo flavour. The existing live-view, recording-search, recording-playback and recorder-connection requirements apply to the Android app unchanged except where this capability gives the touch or platform equivalent.

### Modified Capabilities
- `distribution`: Portable builds, release documentation and CI now include an Android APK, its signing, its checksum, and Android build and test jobs.
- `recorder-connection`: Credential protection names the Android Keystore as the platform credential store and forbids saved passwords from leaving the device in backups.

## Impact

- **New code**: `apps/android` (Gradle project, Kotlin, Compose), `crates/mobile-ffi` (UniFFI, `cdylib`), `crates/viewer-core`.
- **Refactor**: `apps/viewer/src/recordings/{search,download}.rs` and the non-egui half of `playback.rs` move to `crates/viewer-core`; the desktop app's behaviour must not change.
- **`media`**: a render-to-surface decoder path behind a feature/target gate (`ndk` crate, Android only); the desktop RGBA path is untouched.
- **Dependencies**: `uniffi`, `ndk` (Android target only), Android Gradle Plugin, Kotlin, Jetpack Compose, `cargo-ndk`; NDK toolchain for building OpenH264 for Android.
- **CI/release**: new Android job (Rust cross-compile, Gradle build, unit tests, emulator UI tests on the demo flavour) and release signing with a keystore held in repository secrets.
- **Docs**: README section for Android install and limitations; `docs/acceptance.md` gains an Android device run.
- **Unchanged**: the DVR protocol, the read-only guarantee, the desktop packages.
