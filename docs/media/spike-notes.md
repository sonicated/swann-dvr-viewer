# Media engine spike (tasks 4.1/4.2)

Work in progress, 2026-12-16. Development machine: a Windows 11 x64 laptop.
Spike code: `tools/media-spike` (not shipped).

## Decision (task 4.2): in-process Rust pipeline, retina + OpenH264

Decided 2026-12-16 by the owner on the evidence below. Live RTSP uses the `retina` client;
recordings use our own port-9000 client; both feed H.264 access units to an OpenH264 decoder
behind the `media` crate API.

| Criterion | rust (retina + OpenH264) | libVLC 3 | FFmpeg |
|---|---|---|---|
| Live latency | No visible lag | About 3 s behind (needs 1.5 s caching or it freezes) | No visible lag (pipe) |
| CPU, 4 × sub | 21% of one core | 106% | 24% (pipe) |
| Recordings (raw access units) | Native | Needs memory-input callbacks | Native |
| Seek | Reopen the 121 replay at the new time (verified on the DVR, see `docs/protocol/archive.md`) and decode from its first keyframe; archive footage decodes with 0 errors | Same reopen, plus restarting the media player | Same reopen |
| Audio | None advertised by the DVR, none needed; no audio decoder included | Yes | Yes |
| Packaging | Statically linked into the executable; nothing to bundle | The libVLC runtime and its plugin directory beside the exe | FFmpeg shared libraries beside the exe; bindings need libclang to build |
| Licence | OpenH264 BSD-2-Clause, `openh264` crate BSD-2-Clause, retina MIT/Apache-2.0 | LGPL-2.1+ (dynamic linking, notices, source offer) | LGPL-2.1+ only if built without GPL parts |
| Hardware decode | No | Yes | Yes (QSV, D3D11VA, CUDA) |

Consequences:

- Software decode only. The main stream costs about 22 ms per frame (about 26% of one core at
  12 fps) and is only decoded for an enlarged tile or playback; eight sub streams extrapolate to
  about 42%. Hardware decode is not needed for the first release. The decoder sits behind a
  trait so FFmpeg with hardware acceleration can be added later if it is.
- Patents: Cisco's H.264 patent licence covers only Cisco's prebuilt OpenH264 binaries. The
  `openh264` crate compiles the source by default, which that licence does not cover. Before
  release, decide between this and the crate's `libloading` mode, which loads Cisco's binary
  at run time (the app would download it from Cisco on first use).
- The minimum Rust version for crates using `retina` and `eframe` 0.33 is 1.88 (as in the
  spike), above the workspace's 1.82.
- libVLC and the ffmpeg pipe are dropped. The spike keeps them only for comparison.

A requirement found while planning: **recordings arrive as raw H.264 access units from our own
port-9000 client**, not as a URL. The chosen engine must decode packets we hand it as well as
live RTSP. FFmpeg and OpenH264 do this naturally; libVLC needs its memory-input callbacks.

## Decode cost on real footage (main stream, 2560×1944 High@5.0, 462 frames)

| Decoder | Result |
|---|---|
| FFmpeg 9.1 software, 1 thread | 4.15 s, about 9 ms/frame (about 11% of one core at 12 fps) |
| FFmpeg software, multi-thread | 1.08 s wall |
| FFmpeg `-hwaccel qsv` (Intel) | 0.99 s wall, very low CPU |
| FFmpeg `-hwaccel d3d11va` / `cuda` | Work; 3.1 s / 1.9 s wall including copy-back |
| OpenH264 0.9 (`decode_bench`) | 0 errors, 22 ms/frame decode + 1.6 ms RGB convert |

## Live, 4 × sub stream (704×480) into egui textures, 30 s runs

`media-spike --engine <e> --streams 4 --stream 1`, CPU measured externally (process + children).

| Engine | CPU (one core = 100%) | Frames/s per stream | First frame | Notes |
|---|---|---|---|---|
| rust (retina + OpenH264) | 23.5% | **3.9** | 0.4–2.1 s | Pipeline 2.6 ms. This is the real stream rate (see correction below) |
| vlc (libVLC 3, callbacks) | 88.7% | 12.5 callbacks, 1 distinct picture | 2.0–2.5 s | network-caching 300 ms froze it (see correction); BGRA swap copy in callback |
| ffmpeg (retina → ffmpeg pipe) | 27.5% | **0** after first frame | 1.7–2.4 s | Spike bug: the pipe stalled after the first frame (fixed, see correction) |

Texture upload is about 1–1.5 ms per 704×480 frame. Stopping all four streams takes about 0.5 s.
The CPU figures above predate the fixes; see the re-measured table below.

**Correction (diagnostic counters added later the same day):** the sub stream really runs at
about **4 fps**. Over both TCP and UDP, retina receives about 4.1 access units per second of
RTP media time, with media time matching wall time, no RTP loss, no decode errors, and every
picture distinct. The main stream on CH1 runs at 12.0 fps the same way. VLC's 12.5 "fps" is
libVLC 3 redisplaying the last picture about every 80 ms: across about 240 display callbacks
per stream, only **1 distinct picture** was seen. The libVLC log (`--vlc-log`) shows why:
"picture is too late to be displayed (missing about 1200 ms)", then "more than 5 seconds of
late video -> dropping frame". With 300 ms network caching every picture of the 4 fps stream
is judged late and dropped. `:no-drop-late-frames :no-skip-frames` did not help;
**`:network-caching=1500` fixes it** and is now the spike default.

| Engine (4 × sub) | Distinct pictures/s | Pipeline delay | Notes |
|---|---|---|---|
| rust (retina + OpenH264) | 3.9 | 1.9 ms | Matches the stream rate; not a bug |
| ffmpeg pipe, `-fps_mode passthrough` | 3.5 | about 1.5 s | Stall fixed; about 6 frames held back, cause open (`-threads 1` made no difference) |
| vlc, network-caching 300 ms | 0.05 (1 picture) | n/a | Frozen; 12 callbacks/s are repeats |
| vlc, network-caching 1500 ms | 3.6 | at least 1.5 s (buffer) | Works; frames change (first-vs-newest pixel difference 2–13 on 0–255) |

So VLC needs a buffer of at least about 1.5 s on this DVR, which adds that much latency.

### CPU re-measured after the fixes (4 × sub, 30 s, spike process plus ffmpeg children)

| Engine | CPU (one core = 100%) | Working set | Distinct pictures/s per stream | First frame |
|---|---|---|---|---|
| rust (retina + OpenH264) | 21.0% | 145 MB | 3.9 | 1.0–1.4 s |
| ffmpeg pipe | 24.4% (18.2% spike + 6.4% ffmpeg) | 121 MB + children | 3.7 | 2.1–2.4 s |
| vlc, network-caching 1500 ms | 105.6% | 325 MB | 3.5 | 2.2–2.8 s |

All engines now include diagnostic overhead (a hash and two frame copies per published
picture). VLC pays it about 14 times a second per stream because libVLC 3 redisplays the last
picture, and its callback also clones and swizzles each one, so its figure is inflated. Even
allowing for that, VLC costs several times more CPU than the other two.

### Latency observed side by side (`--compare`, CH1 sub, all three engines at once)

Watched by eye against the DVR's on-screen clock in each tile:

| Engine | Observed lag |
|---|---|
| rust (retina + OpenH264) | No visible lag (reference) |
| ffmpeg pipe | No visible lag relative to rust |
| vlc, network-caching 1500 ms | Constantly about **3 s** behind |

The ffmpeg result does not match its measured 1.5 s pipeline delay. That figure may be a
measurement artefact in the spike (how sent access units are paired with returned pictures);
it was not investigated further because the in-process FFmpeg bindings would replace the pipe.

## OpenH264 on Android (add-android-app task 2.4), 2026-12-17

The `openh264` crate's build script cross-compiles OpenH264 from source with the NDK's clang
(NDK r30, `cargo ndk -t arm64-v8a -t x86_64 -P 26`) without patches; `media` builds for
`aarch64-linux-android` and `x86_64-linux-android`. The software-fallback risk in the Android
design does not apply.

- All 28 `media` unit tests (encode, decode, player, MP4, RTSP) pass on an Android 12 x86_64
  emulator, built with `cargo ndk -t x86_64 test -p media --lib --no-run` and run over `adb`.
- Ten seconds of CH1 from the DVR8-4980 decode on the same emulator without errors: sub
  stream 704×480, 47/47 pictures, 1.0 ms each; main stream 2560×1944, 141/141 pictures,
  26.5 ms each (host: 0.5 and 20.4 ms). The arm64-v8a build links but was not run (no arm64
  device yet).
- OpenH264 is C++, so binaries link `libc++_shared.so`: the APK must ship it in `jniLibs`
  (`cargo ndk --link-libcxx-shared`).
- `media`'s `eframe` dev-dependency (desktop example only) is now non-Android, because
  eframe needs Android activity glue to build its tests there.

## MediaCodec into a surface (add-android-app task 2.2), 2026-12-17

`MediaCodecDecoder` (Android only) configures `video/avc` from the in-band SPS (size parsed with
cropping by `h264::sps_dimensions`), renders each picture into an `ANativeWindow` when the
player presents it, and re-targets the output with `AMediaCodec_setOutputSurface`. Results on
the Android 12 x86_64 emulator (`c2.goldfish.h264.decoder`, the host-GPU-backed decoder),
surfaces from `AImageReader`:

- Generated stream through `Player` and a rendering sink: 120/120 pictures, 0 decode errors;
  re-targeted after 10 pictures, the rest went to the second surface without reopening.
- DVR8-4980 CH1 samples (opt-in `decodes_a_recorded_sample`, `MEDIA_SAMPLE=<file>`): sub
  stream 704×480, 49/49 pictures, 8.7 ms per unit; main stream 2560×1944, 149/149 pictures,
  32.7 ms per unit, each at the SPS size.
- The codec holds its last pictures until end of stream is queued, so `VideoDecoder::drain`
  hands them out when a recording ends (otherwise the last ~0.3 s were lost).
- Not yet run on an arm64 phone (acceptance task 8.1).

Software fallback (task 2.3): `FallbackDecoder` wraps the hardware decoder per stream and
switches to OpenH264 when MediaCodec fails to configure, reports an error, or gives no picture
for a keyframe within 2 s (`STALL_TIMEOUT`), logging a warning; software decoding starts at
the next keyframe. The stream's `SurfaceHandle` is also the player's sink and copies software
pictures into the same window as RGBA_8888. On the emulator, a MediaCodec forced to fail after
10 pictures, and one that never answers, both continue in software on the same surface (the
picture content read back through an RGBA `AImageReader` matches, up to the last frame).

## Open issues (next steps)

1. ~~rust engine at 3.9 fps~~: not a bug, the sub stream is configured at about 4 fps (see
   above). The DVR's sub-stream frame rate could be raised in its own settings, but the viewer
   must not change DVR configuration.
2. ~~ffmpeg pipe stalls~~: fixed with `-fps_mode passthrough`. FFmpeg's default constant-rate
   output dropped the frames of a raw stream with no reliable rate. About 1.5 s delay remains.
   The real candidate is still in-process FFmpeg bindings (`ffmpeg-next`), which need
   LLVM/libclang plus an FFmpeg shared dev build installed; not installed on this machine yet.
5. ~~vlc engine frozen after the first picture~~: fixed with `:network-caching=1500` (late
   picture dropping, see above). Cost: at least 1.5 s latency.
3. ~~Latency~~: measured side by side with `media-spike --compare` (see above). VLC is about
   3 s behind; rust and ffmpeg show no visible lag.
4. ~~Still to do for 4.2~~: done, see the decision at the top.

## Running the spike

Needs `probe.local.toml` (git-ignored) with the DVR password, VLC 3 installed at the default
path for the vlc engine, and `ffmpeg` on PATH for the ffmpeg engine.

On Linux, Debian and Ubuntu build VLC with `--disable-live555`, so the system libVLC cannot
play `rtsp://` (it falls through to the `satip` module, which cannot talk to the DVR, and the
vlc tile stays blank). Install the VLC Flatpak and run the spike through
`tools/media-spike/with-flatpak-vlc.sh`, which loads the Flatpak's libVLC and plugins:

```
tools/media-spike/with-flatpak-vlc.sh target/release/media-spike --compare --seconds 60
```

```
cargo build --release -p media-spike
target/release/media-spike --engine rust --streams 4 --stream 1 --seconds 30 [--transport udp]
target/release/media-spike --engine vlc --vlc-log [--vlc-opt :network-caching=1500]
target/release/decode_bench <file.h264>
```
