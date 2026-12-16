# Media engine spike (tasks 4.1/4.2): interim notes

Work in progress, 2026-12-16. Development machine: a Windows 11 x64 laptop.
Spike code: `tools/media-spike` (not shipped).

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
| rust (retina + OpenH264) | 23.5% | **3.9** | 0.4–2.1 s | Pipeline 2.6 ms. Rate is far below VLC's: frames are being lost, see open issues |
| vlc (libVLC 3, callbacks) | 88.7% | 12.5 | 2.0–2.5 s | network-caching 300 ms; BGRA swap copy in callback |
| ffmpeg (retina → ffmpeg pipe) | 27.5% | **0** after first frame | 1.7–2.4 s | Spike bug: the pipe stalls after the first frame |

Texture upload is about 1–1.5 ms per 704×480 frame. Stopping all four streams takes about 0.5 s.

So the sub stream runs at about 12.5 fps (VLC). The rust and ffmpeg numbers are spike bugs,
not engine limits.

## Open issues (next steps)

1. **rust engine at 3.9 fps:** probably `decode_rgba` feeding OpenH264 a whole access unit per
   call and only keeping the last picture, or retina frames with `loss` being dropped. Count
   frames received vs decoded to find out.
2. **ffmpeg pipe stalls:** probably ffmpeg buffering its input or output; try
   `-flush_packets 1`, `-avioflags direct` or reading with a frame-size-independent loop. The real
   candidate is in-process FFmpeg bindings (`ffmpeg-next`), which need LLVM/libclang plus an FFmpeg
   shared dev build installed; not installed on this machine yet.
3. Latency: only in-app pipeline delay is measured. For relative latency run
   `media-spike --compare` (CH1 through all three engines side by side) and compare the DVR's
   on-screen clock in each tile; for absolute, compare with the DVR's own monitor.
4. Still to do for 4.2: seek on archive footage, audio (none advertised), portable packaging and
   licences (libVLC LGPL-2.1+, FFmpeg LGPL if built without GPL parts, OpenH264 BSD-2 source build).

## Running the spike

Needs `probe.local.toml` (git-ignored) with the DVR password, VLC 3 installed at the default
path for the vlc engine, and `ffmpeg` on PATH for the ffmpeg engine.

```
cargo build --release -p media-spike
target/release/media-spike --engine rust --streams 4 --stream 1 --seconds 30
target/release/decode_bench <file.h264>
```
