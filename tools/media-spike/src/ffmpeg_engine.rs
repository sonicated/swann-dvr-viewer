//! Engine "ffmpeg": retina receives RTSP in-process and pipes Annex-B H.264
//! into an `ffmpeg` child that decodes to raw RGBA on stdout. A stand-in for
//! in-process FFmpeg bindings (which need LLVM to build): same decoder, and
//! no credentials ever reach the child's arguments.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use futures::StreamExt;
use retina::client::{Credentials, PlayOptions, SessionOptions, SetupOptions};
use retina::codec::{CodecItem, ParametersRef};

use crate::{h264, Rgba, StreamSpec, Tile};

pub fn start(spec: StreamSpec, tile: Arc<Tile>) -> Box<dyn FnOnce() + Send> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    // ffmpeg gets no credentials, so its log holds no secrets.
    let log_path =
        std::env::temp_dir().join(format!("media-spike-ffmpeg-ch{:02}.log", spec.channel));
    let stderr = std::fs::File::create(&log_path)
        .map(Stdio::from)
        .unwrap_or_else(|_| Stdio::null());
    let mut cmd = Command::new("ffmpeg");
    // with-flatpak-vlc.sh puts the Flatpak's FFmpeg libraries first; give
    // ffmpeg back the host's library path.
    match std::env::var_os("MEDIA_SPIKE_HOST_LD_LIBRARY_PATH") {
        Some(p) if p.is_empty() => {
            cmd.env_remove("LD_LIBRARY_PATH");
        }
        Some(p) => {
            cmd.env("LD_LIBRARY_PATH", p);
        }
        None => {}
    }
    let child = cmd
        .args([
            "-hide_banner",
            "-loglevel",
            "warning",
            "-fflags",
            "nobuffer",
            "-flags",
            "low_delay",
            "-probesize",
            "32",
            "-analyzeduration",
            "0",
            "-f",
            "h264",
            // Frame threading holds back one frame per thread; at 4 fps
            // that is seconds of delay.
            "-threads",
            "1",
            "-i",
            "pipe:0",
            // Emit every decoded frame; the raw input has no reliable rate.
            "-fps_mode",
            "passthrough",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(stderr)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            tile.fail(format!("spawn ffmpeg: {e}"));
            return Box::new(|| {});
        }
    };
    let stdin = child.stdin.take().expect("stdin");
    let mut stdout = child.stdout.take().expect("stdout");
    // Arrival times of access units, matched to decoded frames in order.
    let arrivals: Arc<Mutex<std::collections::VecDeque<Instant>>> = Arc::default();
    let dims: Arc<Mutex<Option<(usize, usize)>>> = Arc::default();

    let (tile_r, arrivals_r, dims_r) = (tile.clone(), arrivals.clone(), dims.clone());
    let reader = std::thread::spawn(move || loop {
        let d = *dims_r.lock().expect("dims");
        let Some((w, h)) = d else {
            std::thread::sleep(std::time::Duration::from_millis(20));
            continue;
        };
        let mut data = vec![0u8; w * h * 4];
        if stdout.read_exact(&mut data).is_err() {
            return;
        }
        let received = arrivals_r.lock().expect("arrivals").pop_front();
        tile_r.publish(
            Rgba {
                width: w,
                height: h,
                data,
            },
            received,
        );
    });

    let tile_n = tile.clone();
    let net = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        if let Err(e) = rt.block_on(run(spec, stdin, arrivals, dims, stop2, tile_n.clone())) {
            tile_n.fail(e);
        }
    });
    Box::new(move || {
        stop.store(true, Ordering::Relaxed);
        let _ = net.join();
        let _ = child.kill();
        let _ = child.wait();
        let _ = reader.join();
    })
}

async fn run(
    spec: StreamSpec,
    mut stdin: std::process::ChildStdin,
    arrivals: Arc<Mutex<std::collections::VecDeque<Instant>>>,
    dims: Arc<Mutex<Option<(usize, usize)>>>,
    stop: Arc<AtomicBool>,
    tile: Arc<Tile>,
) -> Result<(), String> {
    let url = url::Url::parse(&spec.url()).map_err(|e| e.to_string())?;
    let opts = SessionOptions::default().creds(Some(Credentials {
        username: spec.user.clone(),
        password: spec.password.clone(),
    }));
    let mut session = retina::client::Session::describe(url, opts)
        .await
        .map_err(|e| format!("describe: {e}"))?;
    let vi = session
        .streams()
        .iter()
        .position(|s| s.media() == "video" && s.encoding_name() == "h264")
        .ok_or("no H.264 video stream")?;
    session
        .setup(
            vi,
            SetupOptions::default().transport(spec.transport.clone()),
        )
        .await
        .map_err(|e| format!("setup: {e}"))?;
    let mut demuxed = session
        .play(PlayOptions::default())
        .await
        .map_err(|e| format!("play: {e}"))?
        .demuxed()
        .map_err(|e| format!("demux: {e}"))?;
    let mut config = Vec::new();
    let mut buf = Vec::new();
    let mut started = false;
    while !stop.load(Ordering::Relaxed) {
        let item =
            tokio::time::timeout(std::time::Duration::from_millis(500), demuxed.next()).await;
        let item = match item {
            Err(_) => continue,
            Ok(None) => return Err("stream ended".into()),
            Ok(Some(i)) => i.map_err(|e| format!("rtsp: {e}"))?,
        };
        if let CodecItem::VideoFrame(f) = item {
            let received = Instant::now();
            if f.has_new_parameters() || config.is_empty() {
                if let Some(ParametersRef::Video(v)) = demuxed.streams()[vi].parameters() {
                    config = h264::avcc_config_to_annexb(v.extra_data());
                    let (w, h) = v.pixel_dimensions();
                    *dims.lock().expect("dims") = Some((w as usize, h as usize));
                }
            }
            if !started && !f.is_random_access_point() {
                continue;
            }
            started = true;
            buf.clear();
            if f.is_random_access_point() {
                buf.extend_from_slice(&config);
            }
            let nals = h264::avcc_to_annexb(f.data(), &mut buf);
            tile.note_access_unit(&f, nals);
            arrivals.lock().expect("arrivals").push_back(received);
            stdin
                .write_all(&buf)
                .map_err(|e| format!("pipe to ffmpeg: {e}"))?;
            let _ = stdin.flush();
        }
    }
    Ok(())
}
