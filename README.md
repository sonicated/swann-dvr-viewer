<p align="center"><img src="assets/icon.svg" width="112" alt="Swann DVR Viewer icon"></p>

<h1 align="center">Swann DVR Viewer</h1>

Swann's viewer did not work on Linux, so I built my own.

Swann DVR Viewer is a desktop and Android client for the DVR8-4980. It connects directly to one
recorder over an available network route—on the local network or through a VPN—to show live
video, search and play recordings stored on the DVR, and download clips. It does not change
recorder settings or send data to a cloud service.

**Status: pre-release.** Hardware validation is incomplete; some desktop and Android scenarios
remain outstanding, and low-end Android compatibility has not been tested. See the
[acceptance results](docs/acceptance.md) and the
[VPN routing change task list](openspec/changes/allow-vpn-and-cellular-access/tasks.md).

This is an independent project, not affiliated with or endorsed by Swann.

## Functionality

- **Connection and profile:** Configure the recorder address, account, ports, RTSP path and
  time zone. Test Connection checks authentication, live view, search and playback separately.
  Profiles store camera selection and names. The viewer uses read-only recorder access.
- **Live video:** View selected channels in 1×1, 2×2, 3×3 or 4×2 desktop layouts. Desktop tiles
  use the sub stream; opening a tile switches to its main stream. Each tile reports connection
  state and reconnects independently. Android adapts the grid to the available screen width.
  Tap an Android tile for its main stream; landscape fits the enlarged video to the available
  screen without cropping. Rotation keeps the selected camera, and Back returns to the grid.
- **Recordings:** Search the DVR archive by camera and date range. Results are combined and
  sorted by start time, and can be sorted by column. Playback supports pause, seek, previous and
  next recording, and fullscreen. The recorder's own clock is used for displayed times.
- **Downloads:** Save a recording as MP4 or the original H.264 stream. Android uses the system
  file picker for the destination and can continue a download in the background with a
  progress/cancel notification.
- **Privacy and diagnostics:** Connections go directly to the configured recorder on the local
  network or through a VPN that routes to it. There is no cloud account, remote-access service,
  analytics or crash reporting.
  Password saving is opt-in and uses the operating system credential store (Android Keystore on
  Android); logs redact passwords and authenticated addresses.

## Screenshots

![Desktop Live View showing eight cameras in a 4×2 grid](docs/images/live-grid.png)

| Enlarged camera | Recordings: search, play and download |
|---|---|
| ![One camera enlarged to the main stream](docs/images/live-single.png) | ![Recordings tab playing a clip, with the search results below](docs/images/recordings.png) |

<p align="center"><img src="docs/images/settings.png" width="420" alt="Settings: recorder address, account and camera names"></p>

Android screens:

| Live View | Recording search | Playback |
|---|---|---|
| <img src="docs/images/android-live.png" width="220" alt="Android Live View with synthetic camera tiles"> | <img src="docs/images/android-recordings.png" width="220" alt="Android recording search results"> | <img src="docs/images/android-playback.png" width="220" alt="Android playback with seek and download controls"> |

*Desktop screenshots use desktop demo mode (`--features demo`); Android screenshots were
captured from the Android demo variant on an emulator. Their camera scenes and recordings are
synthetic, not DVR footage.*

## Download and run

Portable packages need no installer and no administrator rights. Each release has:

| Platform | File |
|---|---|
| Windows 10/11 x86-64 | `swann-dvr-viewer-<version>-x86_64-pc-windows-msvc.zip` |
| Linux x86-64 | `swann-dvr-viewer-<version>-x86_64-unknown-linux-gnu.tar.gz` |
| Android 8.0+ (arm64-v8a and x86_64) | `swann-dvr-viewer.apk` |
| All platforms | `SHA256SUMS.txt` |

Check the download before running it:

```powershell
Get-FileHash .\swann-dvr-viewer-0.1.5-x86_64-pc-windows-msvc.zip -Algorithm SHA256
```

```sh
sha256sum -c SHA256SUMS.txt --ignore-missing
```

The hash must match the line in `SHA256SUMS.txt`. Then unpack the archive anywhere and run
`swann-dvr-viewer.exe` (Windows) or `./swann-dvr-viewer` (Linux). The Windows build is not
code-signed yet, so SmartScreen may ask for confirmation ("More info" → "Run anyway").

Each package contains the executable, this README, the licences (`LICENSE-MIT`,
`LICENSE-APACHE`), `THIRD-PARTY-LICENSES.html` and `NOTICE.md` (patent and trademark notes).
On Linux it also contains a `.desktop` file and the icon (`swann-dvr-viewer.svg` and `.png`)
for the application menu; the comments in the `.desktop` file say where to copy them.

### Linux requirements

A desktop session (X11 or Wayland) with OpenGL 3 or OpenGL ES 3 drivers, which any current
distribution provides. Saving the password needs a Secret Service provider (GNOME Keyring or
KWallet); without one the viewer asks for the password each session. Nothing else: video
decoding is built into the executable.

### Android (sideload)

Download `swann-dvr-viewer.apk` and `SHA256SUMS.txt` from a GitHub release. The universal APK
supports 64-bit ARM and x86-64 devices running Android 8.0 or later; there is no Play Store
listing.

1. Verify the APK against `SHA256SUMS.txt` with `sha256sum -c SHA256SUMS.txt --ignore-missing`
   (or compare its SHA-256 hash with the matching line in the file).
2. Open the APK on the device. If Android asks, allow installs from that browser or file
   manager, then confirm **Install**.
3. Open Swann DVR Viewer and enter the recorder's address and account. The phone must be on the
   recorder's local network or connected to a VPN that routes the recorder address. A VPN
   configured on the phone can provide that route over another Wi-Fi network or cellular data;
   the viewer does not configure the VPN.

**Release signing certificate SHA-256:** `f7c36e19b978aa6589798eca17f61e0c2d696239fbc93e316b3a7082b027d32e`.
Before installing a release, compare its certificate fingerprint (from
`apksigner verify --print-certs swann-dvr-viewer.apk`) with the fingerprint published here and
in the release notes.

The app contacts only the configured recorder address, using the local network or the device's
existing VPN route; it does not set up a VPN or provide a remote-access service, analytics or
crash reporting. Its Android permissions are `INTERNET`, `ACCESS_NETWORK_STATE` and
`ACCESS_LOCAL_NETWORK` for recorder connectivity, `FOREGROUND_SERVICE` and
`FOREGROUND_SERVICE_DATA_SYNC` for a download that continues in the background, and
`POST_NOTIFICATIONS` for optional download progress notifications (requested when first needed).
It does not request location, camera, microphone, contacts or storage-wide access. Downloads
are saved to a folder chosen through Android's file picker.

Saved passwords are opt-in and encrypted with a non-exportable Android Keystore key. App data
is excluded from cloud and device-transfer backups. Live streams and playback close when the
app leaves the foreground; downloads may continue. Unsupported recorder firmware is not
enabled for search or playback. Android playback has no audio, and software-decoding fallback
can use more battery and CPU than hardware decoding. Physical-phone acceptance remains
incomplete; see [docs/acceptance.md](docs/acceptance.md) for completed and outstanding checks.

## First run

The viewer opens a setup screen:

1. **Recorder address**: the DVR's IP address on your network (find it in the DVR's network
   menu or your router). A DHCP address can change; give the DVR a fixed address or reserve it
   in the router.
2. **Username and password**: your own DVR account. A viewing-only account with live and
   playback permission is enough and is recommended.
3. **Save password** (optional): stores it in Windows Credential Manager or the Linux Secret
   Service. It is never written to a file. Without it you are asked once per session.
4. **Cameras**: tick the channels that have cameras (CH1–CH4 by default) and optionally name
   them. Names you leave blank use the recorder's label.
5. **Test connection** signs in and separately checks live view, recording search and recording
   playback, each by actually using it. A working live view alone does not mean playback works.
6. **Save and connect** opens Live View.

Everything can be changed later with **Settings** (top right), including the **Advanced**
options below.

### Ports and advanced settings

| Setting | Default | Used for |
|---|---|---|
| Client port | 9000 | Recording search, playback and download (the DVR's client/media port) |
| RTSP port | 554 | Live video |
| HTTP port | 85 | Not needed for viewing; kept for other firmware |
| RTSP path template | `/{channel}/{stream}` | `{channel}` becomes `ch01`–`ch08`, `{stream}` `0` (main) or `1` (sub) |
| Recorder time zone | `Europe/London` | How the recorder's clock times are converted |

The viewer connects to the configured recorder address on the local network or through a VPN
that routes to it. Do not forward DVR ports directly to the internet.

## Using the viewer

- **Live View**: 1×1, 2×2, 3×3 or 4×2 grids of the selected cameras using the low-bandwidth sub
  stream. Double-click a tile to enlarge it (switches to the full-resolution main stream);
  double-click again or press Escape to go back. F11 toggles fullscreen. Each tile shows its
  state (connecting, live, stale, reconnecting, error) and reconnects on its own.
- **Recordings**: choose cameras, a date range (Today, Yesterday, Last 7 days, Last 30 days,
  All retained footage) and Search. Results from all selected cameras are merged, newest first;
  sort by any column. Double-click a recording to play it. Pause, seek, previous/next and
  fullscreen are in the playback panel. Recordings can be downloaded as MP4 or as the original
  H.264 stream.
- Switching between the tabs keeps your search, results and position; live streams close while
  Recordings is shown.
- **Android controls**: the bottom navigation bar (or navigation rail on wider screens) switches
  between Live and Recordings. Tap a live tile to enlarge it; use system Back to return. The
  portrait grid uses one or two columns, while wider layouts offer 1×1, 2×2, 3×3 and 4×2
  presets. Rotation preserves the current view and playback position. Live and playback
  sessions close when the app leaves the foreground; an active download may continue.

Times are shown as the recorder's own clock, which is what the DVR's screen and the Swann app
show. If the recorder's clock is wrong, the viewer shows the same wrong time.

## Supported recorders and limitations

| Model | Firmware | Status |
|---|---|---|
| Swann DVR8-4980 | 8.1.0-20211216 | Live, search, playback, seek and download verified |

Other firmware is refused for search and playback with a message; live view may still work.
See [docs/protocol/README.md](docs/protocol/README.md) for the firmware matrix.

Known limitations:

- **Empty channels look live.** The DVR streams a black "no video" placeholder for channels
  without a camera and does not report camera presence, so such tiles show as LIVE. Untick
  them in Settings.
- **Recording type is shown as Unknown.** This firmware reports one type for every recording
  and does not say whether it is motion, continuous or manual, so there is no type filter.
- **No audio.** The DVR advertises no audio track.
- **Software video decoding.** An enlarged main stream uses roughly a quarter of one CPU core;
  very old PCs may struggle with fullscreen main-stream playback.
- **No ONVIF.** The recorder offers no standard (ONVIF) interface, so the viewer uses the
  recorder's own protocol, verified only on the firmware above.

## Troubleshooting

| Message or symptom | What to check |
|---|---|
| "rejected the username or password" | Typing, and that the account is enabled on the DVR. The viewer does not retry, so a lockout is not triggered by it |
| "not allowed to use …" | The account lacks live or playback permission on the DVR |
| "Cannot reach the recorder" | Address, whether the device can reach the DVR through its current network or VPN, ports 9000 and 554, and any firewall in between |
| "firmware is not supported" | Search and playback are only enabled on verified firmware (above) |
| A tile stays black but LIVE | That channel has no camera (see limitations) |
| Times are an hour out | The recorder's own clock or time-zone setting; check it in the DVR menu |
| Password asked every time | Saving was not ticked, or no credential store is available (Linux: install GNOME Keyring or KWallet) |

Logs are in `%LOCALAPPDATA%\swann-dvr-viewer\data\logs` (Windows) or
`~/.local/share/swann-dvr-viewer/logs` (Linux). They are redacted (no passwords or
authenticated addresses), rotate daily and are kept for seven days. Settings are in
`profile.json` in `%APPDATA%\swann-dvr-viewer\config` (Windows) or
`~/.config/swann-dvr-viewer` (Linux); deleting it brings back the setup screen.

## Layout

| Path | Contents |
|---|---|
| `apps/viewer` | The desktop application (egui/eframe) |
| `apps/android` | Native Kotlin/Compose Android app, with real and demo build variants |
| `crates/recorder-core` | Backend-independent model: channels, time, search, live sessions |
| `crates/swann` | Swann DVR client (port-9000 archive protocol); parser fuzz targets in `fuzz/` |
| `crates/media` | H.264 decoding (OpenH264) and frame hand-off to the UI |
| `crates/viewer-core` | UI-independent viewer logic shared by the apps: live tiles, search, playback and downloads |
| `crates/mobile-ffi` | The Android app's Rust core: a UniFFI façade over `viewer-core` for Kotlin |
| `crates/test-support` | Shared test helpers |
| `tools/probe` | Read-only diagnostic CLI used for protocol discovery |
| `tools/media-spike` | Media engine comparison spike (development only, not shipped) |
| `docs/protocol` | Documented DVR protocols (live RTSP, archive search and replay) |
| `docs/media` | Media engine spike results and decision |
| `docs/packaging` | Notices shipped in the packages |
| `assets` | Application icon: `icon.svg` (source), PNGs and the Windows `icon.ico` |
| `packaging` | Platform files for the packages (Linux `.desktop`) |
| `scripts` | Packaging, pre-commit and sensitive-file checks |
| `openspec` | Main specs (`openspec/specs`) and the archived change with its design and task list |

## Building from source

Needs a recent stable Rust toolchain (the locked `retina` and `eframe` need Rust 1.96 or newer,
above the `rust-version` declared in the manifests) and a C++ compiler for OpenH264: Visual
Studio Build Tools with "Desktop development with C++" on Windows, `build-essential` on
Debian/Ubuntu.

```sh
rustup update stable
cargo build --workspace
cargo test --workspace
cargo run --release -p viewer
```

Windows builds link the C runtime statically (`.cargo/config.toml`), so the executable needs no
Visual C++ Redistributable.

### Android development

Building the Android app requires JDK 17, Android SDK 37.1 and the NDK, `cargo-ndk`,
`cargo-about`, and the `aarch64-linux-android` and `x86_64-linux-android` Rust targets. From
`apps/android`, run:

```sh
./gradlew assembleRealDebug
./gradlew assembleDemoDebug
./gradlew assembleRealRelease
```

The first command builds the real development app, the second builds the synthetic backend, and
the third produces an unsigned release APK. Both variants generate dependency notices; demo
builds are not attached to releases. The release workflow signs the real APK using
repository-held signing secrets. Android builds currently require a stable
`major.minor.patch` workspace version.

On a memory-constrained machine, limit concurrency, for example:

```sh
CARGO_BUILD_JOBS=1 ./gradlew --no-daemon --max-workers=1 \
  -Pkotlin.compiler.execution.strategy=in-process \
  '-Dorg.gradle.jvmargs=-Xmx1536m -Dfile.encoding=UTF-8' assembleRealDebug
```

### Packaging

```sh
cargo install cargo-about --locked --features cli
scripts/package.sh
```

This builds the release viewer and writes `dist/swann-dvr-viewer-<version>-<target>.zip`
(Windows) or `.tar.gz` (Linux) with the licence notices and a `.sha256` file. Pushing a `v*`
tag runs [release.yml](.github/workflows/release.yml), which packages both platforms and
attaches them with `SHA256SUMS.txt` to a draft GitHub release.

Fuzz targets for the protocol parsers are in `crates/swann/fuzz` (nightly Rust and
`cargo install cargo-fuzz`), for example `cd crates/swann && cargo +nightly fuzz run message`.
CI runs each for 30 seconds.

## Development setup

Enable the pre-commit hook, which blocks credentials, captures and footage from being
committed:

```sh
scripts/install-hooks.sh
```

The development tools take the DVR password from the `SWANN_PASSWORD` environment variable;
otherwise the probe prompts for it and the media spike reads `probe.local.toml` (git-ignored;
copy [probe.local.toml.example](probe.local.toml.example)). Never commit either.

The viewer keeps its settings in `profile.json` in the per-user config directory
(`~/.config/swann-dvr-viewer` on Linux) and never writes the password there; saving it is opt-in
and uses the OS credential store. Logs go to `~/.local/share/swann-dvr-viewer/logs` on Linux
(`%LOCALAPPDATA%\swann-dvr-viewer\data\logs` on Windows), rotate daily, keep seven days and are
redacted. Set `SWANN_VIEWER_LOG` (e.g. `debug`) to change the log level.

### Running the viewer

```sh
cargo run --release -p viewer
```

It opens the setup screen when there is no profile yet, otherwise signs in and opens Live
View. Debug builds only also
accept `SWANN_PASSWORD` (used for the session, never saved) and `SWANN_VIEWER_SCREENSHOT=out.ppm`
(saves the viewer's own window after 10 s), `SWANN_VIEWER_PROFILE=path` (another profile file)
`SWANN_VIEWER_TAB=recordings` (start on that tab) and `SWANN_VIEWER_PLAY_FIRST=1|yesterday`
(play the first result, optionally searching yesterday; `yesterday-fullscreen` also enters video fullscreen) for unattended checks.

### Demo mode

```sh
cargo run --release -p viewer --features demo
```

Opens straight into Live View with eight synthetic cameras and three days of made-up
recordings, without a recorder. The pictures are drawn and encoded to H.264 on the fly, so
they go through the same decoder, player and UI as real video. Use it to try the interface or
to make screenshots: `SWANN_VIEWER_DEMO_SHOTS=<folder>` walks through Live View, an enlarged
camera, Recordings and Settings, saves each as a PPM image of the viewer's window and quits.
The demo build never connects to a recorder and is not part of release packages.

### Probe

```sh
cargo run -p probe -- live --host <dvr-ip> --channels 1-4
cargo run -p probe -- archive --host <dvr-ip> --channel 1
cargo run -p probe -- connect --host <dvr-ip>     # the viewer's Test Connection checks
```

### Live tile and hardware tests

```sh
cargo run --release -p media --example live_tile -- [--channel 1] [--main]
cargo test -p media --test dvr_live -- --ignored     # opt-in: needs the DVR
cargo test -p viewer -- --ignored os_store_round_trip   # opt-in: uses the desktop keyring
```

Both read the password like the media spike and are skipped in CI.

### Media spike

```sh
cargo build --release -p media-spike
target/release/media-spike --engine rust --streams 4 --stream 1 --seconds 30
target/release/media-spike --compare --seconds 60   # rust, VLC and ffmpeg side by side
```

The ffmpeg engine needs `ffmpeg` on `PATH`. The VLC engine needs libVLC 3 with RTSP support.
On Debian and Ubuntu the packaged VLC is built without live555 and cannot play `rtsp://`, so
use the VLC Flatpak through the wrapper script:

```sh
flatpak install flathub org.videolan.VLC
tools/media-spike/with-flatpak-vlc.sh target/release/media-spike --compare --seconds 60
```

The script puts the Flatpak's libVLC and plugins on the library path for the spike only
(the ffmpeg child keeps the host libraries). See
[docs/media/spike-notes.md](docs/media/spike-notes.md) for results.

## Licence

Licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Third-party notices, including the H.264 patent note for the built-in OpenH264 decoder, are in
[docs/packaging/NOTICE.md](docs/packaging/NOTICE.md) and, in packages,
`THIRD-PARTY-LICENSES.html`.
