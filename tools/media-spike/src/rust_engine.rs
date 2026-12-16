//! Engine "rust": retina (RTSP, Digest auth) + OpenH264, all in-process.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use futures::StreamExt;
use retina::client::{Credentials, PlayOptions, SessionOptions, SetupOptions};
use retina::codec::{CodecItem, ParametersRef};

use crate::{h264, StreamSpec, Tile};

pub fn start(spec: StreamSpec, tile: Arc<Tile>) -> Box<dyn FnOnce() + Send> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let handle = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        if let Err(e) = rt.block_on(run(spec, tile.clone(), stop2)) {
            tile.fail(e);
        }
    });
    Box::new(move || {
        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    })
}

async fn run(spec: StreamSpec, tile: Arc<Tile>, stop: Arc<AtomicBool>) -> Result<(), String> {
    let url = url::Url::parse(&spec.url()).map_err(|e| e.to_string())?;
    let opts = SessionOptions::default()
        .creds(Some(Credentials {
            username: spec.user.clone(),
            password: spec.password.clone(),
        }))
        .user_agent("swann-dvr-viewer media-spike".into());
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
    let mut dec = openh264::decoder::Decoder::new().map_err(|e| e.to_string())?;
    let mut config = Vec::new();
    let mut buf = Vec::new();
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
                }
            }
            buf.clear();
            if f.is_random_access_point() {
                buf.extend_from_slice(&config);
            }
            let nals = h264::avcc_to_annexb(f.data(), &mut buf);
            tile.note_access_unit(&f, nals);
            let (mut pictures, mut errors) = (0, 0);
            let rgba = h264::decode_rgba(&mut dec, &buf, &mut pictures, &mut errors);
            tile.pictures.fetch_add(pictures, Ordering::Relaxed);
            tile.decode_errors.fetch_add(errors, Ordering::Relaxed);
            if let Some(rgba) = rgba {
                tile.publish(rgba, Some(received));
            }
        }
    }
    Ok(())
}
