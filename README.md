# Swann DVR Viewer

A lightweight native desktop viewer for the Swann DVR8-4980 on Windows and Linux: live video
and the recordings on the DVR's own disk, with no vendor client, cloud login or recording
server. It connects to one DVR on the LAN with your own credentials and never changes the
DVR's configuration.

**Status: early development.** The viewer app is not usable yet. Protocol discovery, the
core search model and the media engine choice are done; see
[openspec/changes/swann-dvr-viewer/tasks.md](openspec/changes/swann-dvr-viewer/tasks.md) for
progress and [proposal.md](openspec/changes/swann-dvr-viewer/proposal.md) for scope.

## Layout

| Path | Contents |
|---|---|
| `apps/viewer` | The desktop application (egui/eframe) |
| `crates/recorder-core` | Backend-independent model: channels, time, search, live sessions |
| `crates/swann` | Swann DVR client (port-9000 archive protocol) |
| `crates/media` | H.264 decoding (OpenH264) and frame hand-off to the UI |
| `crates/test-support` | Shared test helpers |
| `tools/probe` | Read-only diagnostic CLI used for protocol discovery |
| `tools/media-spike` | Media engine comparison spike (development only, not shipped) |
| `docs/protocol` | Documented DVR protocols (live RTSP, archive search and replay) |
| `docs/media` | Media engine spike results and decision |
| `openspec` | Specs, design and task list |

## Building

Needs a recent stable Rust toolchain. The locked dependencies (`retina`, `eframe`) currently
need Rust 1.96 or newer, above the `rust-version` declared in the manifests:

```sh
rustup update stable
cargo build --workspace
cargo test --workspace
```

Linux builds of the egui-based tools also need the usual X11/Wayland development libraries.

## Development setup

Enable the pre-commit hook, which blocks credentials, captures and footage from being
committed:

```sh
scripts/install-hooks.sh
```

The development tools take the DVR password from the `SWANN_PASSWORD` environment variable;
otherwise the probe prompts for it and the media spike reads `probe.local.toml` (git-ignored;
copy [probe.local.toml.example](probe.local.toml.example)). Never commit either.

### Probe

```sh
cargo run -p probe -- live --host <dvr-ip> --channels 1-4
cargo run -p probe -- archive --host <dvr-ip> --channel 1
```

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

MIT OR Apache-2.0.
