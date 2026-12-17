//! Hardware H.264 decoding on Android (design decision 4): the device's
//! `MediaCodec` decodes access units and renders straight into the app's
//! surface, so pictures never pass through Rust or Kotlin as pixels.
//!
//! [`MediaCodecDecoder`] configures `video/avc` from the stream's in-band SPS
//! when the first keyframe arrives. Each decoded picture stays in the codec
//! as a [`Frame::Pending`] until the player presents it (rendered to the
//! surface) or drops it (released unshown).
//!
//! A [`SurfaceHandle`] is the stream's surface: the decoder renders into it,
//! it is the player's [`FrameSink`] (software pictures from a
//! [`FallbackDecoder`](crate::FallbackDecoder) are copied in as RGBA), and it
//! moves the output to another surface without reopening the stream, e.g.
//! after a rotation recreated the `SurfaceView`.

use std::collections::VecDeque;
use std::ffi::CString;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ndk::hardware_buffer_format::HardwareBufferFormat;
use ndk::media::image_reader::{ImageFormat, ImageReader};
use ndk::media::media_format::MediaFormat;
use ndk::native_window::NativeWindow;
use ndk_sys as ffi;

use crate::{h264, AccessUnit, Frame, FrameSink, MediaError, PendingFrame, Picture, VideoDecoder};

const MIME: &str = "video/avc";
/// How long one access unit may wait for a free input buffer.
const INPUT_WAIT: Duration = Duration::from_millis(500);
/// How long to wait for a picture after queueing its access unit; keeps
/// live latency at one picture without blocking the player for long.
const OUTPUT_WAIT: Duration = Duration::from_millis(20);
/// Decoded pictures held for the player before the oldest are dropped.
const MAX_READY: usize = 4;
/// Access units awaiting output before their timestamps are forgotten.
const MAX_IN_FLIGHT: usize = 64;
/// How long the codec may take to give up the pictures it holds at the end.
const DRAIN_WAIT: Duration = Duration::from_millis(500);
const END_OF_STREAM: u32 = ffi::AMEDIACODEC_BUFFER_FLAG_END_OF_STREAM;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn status(what: &str, s: ffi::media_status_t) -> Result<(), MediaError> {
    if s == ffi::media_status_t::AMEDIA_OK {
        Ok(())
    } else {
        Err(MediaError::Decoder(format!(
            "MediaCodec {what}: status {}",
            s.0
        )))
    }
}

/// One started `AMediaCodec`. Calls are serialised by `lock`: the player's
/// thread decodes and renders while the UI may re-target the surface.
struct Codec {
    ptr: *mut ffi::AMediaCodec,
    lock: Mutex<()>,
    /// Bumped by every flush: buffer indexes from before are invalid.
    generation: AtomicU64,
}

// SAFETY: `ptr` is owned by this value and only used under `lock`; the NDK
// codec may be called from any thread.
unsafe impl Send for Codec {}
// SAFETY: as above, all access to `ptr` is serialised by `lock`.
unsafe impl Sync for Codec {}

impl Codec {
    fn open(format: &MediaFormat, window: &NativeWindow) -> Result<Self, MediaError> {
        let mime = CString::new(MIME).map_err(|e| MediaError::Decoder(e.to_string()))?;
        // SAFETY: `mime` is a valid C string for the duration of the call.
        let ptr = unsafe { ffi::AMediaCodec_createDecoderByType(mime.as_ptr()) };
        if ptr.is_null() {
            return Err(MediaError::Decoder(
                "no H.264 decoder on this device".into(),
            ));
        }
        let codec = Self {
            ptr,
            lock: Mutex::new(()),
            generation: AtomicU64::new(0),
        };
        // SAFETY: `ptr` is a live codec; `format` and `window` outlive the call
        // (the codec takes its own reference to the window).
        status("configure", unsafe {
            ffi::AMediaCodec_configure(
                codec.ptr,
                format.as_ptr(),
                window.ptr().as_ptr(),
                std::ptr::null_mut(),
                0,
            )
        })?;
        // SAFETY: `ptr` is a live, configured codec.
        status("start", unsafe { ffi::AMediaCodec_start(codec.ptr) })?;
        Ok(codec)
    }

    /// Queue `data` with timestamp `time_us`; `Ok(false)` if no input buffer
    /// was free within `wait`.
    fn queue(
        &self,
        data: &[u8],
        time_us: u64,
        flags: u32,
        wait: Duration,
    ) -> Result<bool, MediaError> {
        let _g = lock(&self.lock);
        let timeout = i64::try_from(wait.as_micros()).unwrap_or(i64::MAX);
        // SAFETY: `ptr` is a live codec.
        let index = unsafe { ffi::AMediaCodec_dequeueInputBuffer(self.ptr, timeout) };
        if index == ffi::AMEDIACODEC_INFO_TRY_AGAIN_LATER as isize {
            return Ok(false);
        }
        let index = usize::try_from(index)
            .map_err(|_| MediaError::Decoder(format!("MediaCodec input: status {index}")))?;
        let mut size = 0usize;
        // SAFETY: `index` was just dequeued; the buffer stays valid until queued.
        let buf = unsafe { ffi::AMediaCodec_getInputBuffer(self.ptr, index, &mut size) };
        let fits = !buf.is_null() && data.len() <= size;
        if fits {
            // SAFETY: `buf` holds `size` >= `data.len()` writable bytes.
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), buf, data.len()) };
        }
        let len = if fits { data.len() } else { 0 };
        // SAFETY: returns the dequeued buffer (empty if the unit did not fit).
        status("queue", unsafe {
            ffi::AMediaCodec_queueInputBuffer(self.ptr, index, 0, len, time_us, flags)
        })?;
        if fits {
            Ok(true)
        } else {
            Err(MediaError::TooLarge(data.len(), size))
        }
    }

    /// The next output buffer's index, timestamp and flags, if one is ready
    /// within `wait`.
    fn dequeue(&self, wait: Duration) -> Result<Option<(usize, u64, u32)>, MediaError> {
        let _g = lock(&self.lock);
        let timeout = i64::try_from(wait.as_micros()).unwrap_or(i64::MAX);
        loop {
            let mut info = ffi::AMediaCodecBufferInfo {
                offset: 0,
                size: 0,
                presentationTimeUs: 0,
                flags: 0,
            };
            // SAFETY: `ptr` is a live codec and `info` is writable.
            let r = unsafe { ffi::AMediaCodec_dequeueOutputBuffer(self.ptr, &mut info, timeout) };
            match r {
                r if r == ffi::AMEDIACODEC_INFO_TRY_AGAIN_LATER as isize => return Ok(None),
                r if r == ffi::AMEDIACODEC_INFO_OUTPUT_FORMAT_CHANGED as isize
                    || r == ffi::AMEDIACODEC_INFO_OUTPUT_BUFFERS_CHANGED as isize =>
                {
                    continue
                }
                r if r < 0 => {
                    return Err(MediaError::Decoder(format!(
                        "MediaCodec output: status {r}"
                    )))
                }
                index => {
                    let time = u64::try_from(info.presentationTimeUs).unwrap_or(0);
                    return Ok(Some((index as usize, time, info.flags)));
                }
            }
        }
    }

    fn release(&self, index: usize, generation: u64, render: bool) -> Result<(), MediaError> {
        let _g = lock(&self.lock);
        if self.generation.load(Ordering::SeqCst) != generation {
            return Ok(()); // flushed meanwhile: the buffer is no longer ours
        }
        // SAFETY: `index` is an output buffer of this generation not yet released.
        status("release", unsafe {
            ffi::AMediaCodec_releaseOutputBuffer(self.ptr, index, render)
        })
    }

    fn flush(&self) -> Result<(), MediaError> {
        let _g = lock(&self.lock);
        self.generation.fetch_add(1, Ordering::SeqCst);
        // SAFETY: `ptr` is a live codec.
        status("flush", unsafe { ffi::AMediaCodec_flush(self.ptr) })
    }

    fn set_surface(&self, window: &NativeWindow) -> Result<(), MediaError> {
        let _g = lock(&self.lock);
        // SAFETY: `ptr` is a live codec; the codec takes its own reference.
        status("set surface", unsafe {
            ffi::AMediaCodec_setOutputSurface(self.ptr, window.ptr().as_ptr())
        })
    }
}

impl Drop for Codec {
    fn drop(&mut self) {
        // SAFETY: last owner; nothing else can use `ptr` any more.
        unsafe {
            ffi::AMediaCodec_stop(self.ptr);
            ffi::AMediaCodec_delete(self.ptr);
        }
    }
}

/// The surface the decoder renders into, shared with whoever re-targets it.
struct Target {
    /// The app's surface; `None` while detached.
    window: Mutex<Option<NativeWindow>>,
    /// Where the codec renders while detached (created when first needed).
    placeholder: Mutex<Option<Placeholder>>,
    codec: Mutex<Option<Arc<Codec>>>,
    /// Buffer size set for software pictures in the current window.
    geometry: Mutex<Option<(usize, usize)>>,
}

/// A surface nobody shows: every picture rendered into it is discarded.
/// Used while the app has no surface, e.g. during a rotation, so the codec
/// never renders into a destroyed surface and the stream keeps running.
struct Placeholder(ImageReader);

// SAFETY: the reader is only created, asked for its window and dropped, each
// under `Target::placeholder`'s lock; its listener runs on the reader's own
// thread and only touches the reader passed to it.
unsafe impl Send for Placeholder {}

impl Placeholder {
    fn new() -> Result<Self, MediaError> {
        let err =
            |e: ndk::media_error::MediaError| MediaError::Decoder(format!("placeholder: {e}"));
        let mut reader = ImageReader::new(16, 16, ImageFormat::YUV_420_888, 3).map_err(err)?;
        reader
            .set_image_listener(Box::new(|r| {
                // Dropping the image returns its buffer to the codec.
                let _ = r.acquire_next_image();
            }))
            .map_err(err)?;
        Ok(Self(reader))
    }
}

/// A stream's output surface; clones share it.
#[derive(Clone)]
pub struct SurfaceHandle(Arc<Target>);

impl SurfaceHandle {
    pub fn new(window: NativeWindow) -> Self {
        let handle = Self::detached();
        *lock(&handle.0.window) = Some(window);
        handle
    }

    /// A surface not shown yet: pictures are discarded until
    /// [`SurfaceHandle::set_surface`].
    pub fn detached() -> Self {
        Self(Arc::new(Target {
            window: Mutex::new(None),
            placeholder: Mutex::new(None),
            codec: Mutex::new(None),
            geometry: Mutex::new(None),
        }))
    }

    /// Render into `window` from the next picture on, without reopening the
    /// stream (`AMediaCodec_setOutputSurface`, API 23).
    pub fn set_surface(&self, window: NativeWindow) -> Result<(), MediaError> {
        // Lock order: codec, then window and placeholder (as `configure`).
        let codec = lock(&self.0.codec);
        if let Some(c) = codec.as_ref() {
            c.set_surface(&window)?;
        }
        *lock(&self.0.window) = Some(window);
        *lock(&self.0.geometry) = None;
        Ok(())
    }

    /// Stop showing pictures (the surface is going away); the stream keeps
    /// decoding until a surface is set again.
    pub fn detach(&self) -> Result<(), MediaError> {
        let codec = lock(&self.0.codec);
        if let Some(c) = codec.as_ref() {
            c.set_surface(&self.placeholder_window()?)?;
        }
        *lock(&self.0.window) = None;
        *lock(&self.0.geometry) = None;
        Ok(())
    }

    pub fn is_attached(&self) -> bool {
        lock(&self.0.window).is_some()
    }

    fn placeholder_window(&self) -> Result<NativeWindow, MediaError> {
        let mut p = lock(&self.0.placeholder);
        let reader = match &mut *p {
            Some(r) => r,
            None => p.insert(Placeholder::new()?),
        };
        reader
            .0
            .window()
            .map_err(|e| MediaError::Decoder(format!("placeholder: {e}")))
    }

    /// Where a codec created now should render.
    fn current_window(&self) -> Result<NativeWindow, MediaError> {
        match &*lock(&self.0.window) {
            Some(w) => Ok(w.clone()),
            None => self.placeholder_window(),
        }
    }

    /// Copy a software-decoded picture into the window, if there is one.
    fn draw(&self, p: &Picture) -> Result<(), MediaError> {
        let guard = lock(&self.0.window);
        let Some(window) = guard.as_ref() else {
            return Ok(()); // detached: nothing to show it in
        };
        let io = |e: std::io::Error| MediaError::Decoder(format!("surface: {e}"));
        let mut geometry = lock(&self.0.geometry);
        if *geometry != Some((p.width, p.height)) {
            let (w, h) = (i32::try_from(p.width), i32::try_from(p.height));
            let (Ok(w), Ok(h)) = (w, h) else {
                return Err(MediaError::TooLarge(p.width, p.height));
            };
            window
                .set_buffers_geometry(w, h, Some(HardwareBufferFormat::R8G8B8A8_UNORM))
                .map_err(io)?;
            *geometry = Some((p.width, p.height));
        }
        let mut buffer = window.lock(None).map_err(io)?;
        let row = p.width * 4;
        let lines = buffer
            .lines()
            .ok_or_else(|| MediaError::Decoder("surface: not an RGBA buffer".into()))?;
        for (line, src) in lines.zip(p.rgba.chunks_exact(row)) {
            let n = line.len().min(src.len());
            // SAFETY: `line` holds at least `n` writable bytes; u8 has no invalid values.
            unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), line.as_mut_ptr().cast(), n) };
        }
        Ok(()) // posted when `buffer` is dropped
    }
}

impl FrameSink for SurfaceHandle {
    fn present(&self, frame: Frame) -> Result<bool, MediaError> {
        match frame {
            Frame::Pending(f) => f.render()?,
            Frame::Picture(p) => self.draw(&p)?,
        }
        Ok(false)
    }
}

/// A decoded picture held in the codec until it is rendered or dropped.
struct HardwareFrame {
    codec: Arc<Codec>,
    index: Option<usize>,
    generation: u64,
    pts: Option<Duration>,
}

impl PendingFrame for HardwareFrame {
    fn pts(&self) -> Option<Duration> {
        self.pts
    }

    fn render(mut self: Box<Self>) -> Result<(), MediaError> {
        match self.index.take() {
            Some(i) => self.codec.release(i, self.generation, true),
            None => Ok(()),
        }
    }
}

impl Drop for HardwareFrame {
    fn drop(&mut self) {
        if let Some(i) = self.index.take() {
            let _ = self.codec.release(i, self.generation, false);
        }
    }
}

/// H.264 through the device's `MediaCodec`, rendering into a surface.
pub struct MediaCodecDecoder {
    target: Arc<Target>,
    codec: Option<Arc<Codec>>,
    size: Option<(usize, usize)>,
    ready: VecDeque<HardwareFrame>,
    /// Codec timestamps of queued units and the stream time they stand for.
    in_flight: VecDeque<(u64, Option<Duration>)>,
    next_time: u64,
    /// End of stream was queued; the codec needs a flush before more input.
    ending: bool,
    /// The end-of-stream buffer came out: nothing more to drain.
    drained: bool,
}

impl MediaCodecDecoder {
    /// A decoder rendering into `surface`. The codec itself is created when
    /// the first keyframe arrives.
    pub fn new(surface: SurfaceHandle) -> Self {
        Self {
            target: surface.0,
            codec: None,
            size: None,
            ready: VecDeque::new(),
            in_flight: VecDeque::new(),
            next_time: 0,
            ending: false,
            drained: false,
        }
    }

    /// Create the codec for the keyframe's SPS, or keep the current one if
    /// the picture size is unchanged.
    fn configure(&mut self, unit: &AccessUnit) -> Result<(), MediaError> {
        let size = h264::nal_units(&unit.data)
            .into_iter()
            .find(|n| h264::nal_type(n) == Some(h264::NAL_SPS))
            .and_then(h264::sps_dimensions);
        let Some((width, height)) = size.or(self.size) else {
            return Err(MediaError::Decoder("keyframe without a usable SPS".into()));
        };
        if self.codec.is_some() && self.size == Some((width, height)) {
            return Ok(());
        }
        self.close();
        let mut format = MediaFormat::new();
        format.set_str("mime", MIME);
        format.set_i32("width", i32::try_from(width).unwrap_or(i32::MAX));
        format.set_i32("height", i32::try_from(height).unwrap_or(i32::MAX));
        // Ask for low-latency output where supported (Android 11+); ignored elsewhere.
        format.set_i32("low-latency", 1);
        // Hold the slot while creating, so a concurrent re-target either
        // happens before (and is used here) or after (and reaches the codec).
        let mut slot = lock(&self.target.codec);
        let window = SurfaceHandle(self.target.clone()).current_window()?;
        let codec = Arc::new(Codec::open(&format, &window)?);
        *lock(&self.target.geometry) = None;
        *slot = Some(codec.clone());
        drop(slot);
        self.codec = Some(codec);
        self.size = Some((width, height));
        tracing::info!("MediaCodec decoding {width}x{height} H.264");
        Ok(())
    }

    fn close(&mut self) {
        self.ending = false;
        self.drained = false;
        self.ready.clear();
        self.in_flight.clear();
        *lock(&self.target.codec) = None;
        self.codec = None;
    }

    /// Move every picture the codec has finished into `ready`; `true` once
    /// the end-of-stream buffer came out.
    fn collect(&mut self, mut wait: Duration) -> Result<bool, MediaError> {
        let Some(codec) = self.codec.clone() else {
            return Ok(true);
        };
        while let Some((index, time, flags)) = codec.dequeue(wait)? {
            wait = Duration::ZERO;
            if flags & END_OF_STREAM != 0 {
                codec.release(index, codec.generation.load(Ordering::SeqCst), false)?;
                return Ok(true);
            }
            let pts = match self.in_flight.iter().position(|(t, _)| *t == time) {
                Some(i) => self.in_flight.remove(i).and_then(|(_, p)| p),
                None => None,
            };
            self.ready.push_back(HardwareFrame {
                codec: codec.clone(),
                index: Some(index),
                generation: codec.generation.load(Ordering::SeqCst),
                pts,
            });
            while self.ready.len() > MAX_READY {
                self.ready.pop_front(); // released unshown
            }
        }
        Ok(false)
    }
}

impl VideoDecoder for MediaCodecDecoder {
    fn decode(&mut self, _unit: &AccessUnit) -> Result<Option<Picture>, MediaError> {
        Err(MediaError::Unsupported("RGBA pictures from MediaCodec"))
    }

    fn decode_frame(&mut self, unit: &AccessUnit) -> Result<Option<Frame>, MediaError> {
        if self.ending {
            self.reset()?;
        }
        if unit.keyframe {
            self.configure(unit)?;
        }
        let Some(codec) = self.codec.clone() else {
            return Ok(None); // nothing decodable before the first keyframe
        };
        // Codec timestamps must increase; stream time may be missing.
        let time = match unit.pts {
            Some(p) => u64::try_from(p.as_micros())
                .unwrap_or(u64::MAX)
                .max(self.next_time),
            None => self.next_time,
        };
        self.next_time = time.saturating_add(1);
        let deadline = Instant::now() + INPUT_WAIT;
        while !codec.queue(&unit.data, time, 0, Duration::from_millis(10))? {
            self.collect(Duration::ZERO)?;
            if Instant::now() >= deadline {
                return Err(MediaError::Decoder(
                    "MediaCodec accepts no more input".into(),
                ));
            }
        }
        self.in_flight.push_back((time, unit.pts));
        while self.in_flight.len() > MAX_IN_FLIGHT {
            self.in_flight.pop_front();
        }
        self.collect(OUTPUT_WAIT)?;
        Ok(self.ready.pop_front().map(|f| Frame::Pending(Box::new(f))))
    }

    fn drain(&mut self) -> Result<Option<Frame>, MediaError> {
        let Some(codec) = self.codec.clone() else {
            return Ok(None);
        };
        if !self.ending {
            self.ending = true;
            let deadline = Instant::now() + DRAIN_WAIT;
            while !codec.queue(
                &[],
                self.next_time,
                END_OF_STREAM,
                Duration::from_millis(10),
            )? {
                self.collect(Duration::ZERO)?;
                if Instant::now() >= deadline {
                    break;
                }
            }
        }
        let deadline = Instant::now() + DRAIN_WAIT;
        while self.ready.is_empty() && !self.drained && Instant::now() < deadline {
            self.drained = self.collect(Duration::from_millis(20))?;
        }
        Ok(self.ready.pop_front().map(|f| Frame::Pending(Box::new(f))))
    }

    fn reset(&mut self) -> Result<(), MediaError> {
        self.ending = false;
        self.drained = false;
        self.ready.clear();
        self.in_flight.clear();
        match &self.codec {
            Some(c) => c.flush(),
            None => Ok(()),
        }
    }
}

impl Drop for MediaCodecDecoder {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use ndk::media::image_reader::{AcquireResult, ImageFormat, ImageReader};

    use super::*;
    use crate::testing::{stream, H, W};
    use crate::{FallbackDecoder, MemorySource, Pacing, Player, PlayerOptions, PlayerState};

    /// A surface that counts the pictures rendered into it. RGBA screens
    /// also read back the frame index drawn by `testing::stream`.
    struct Screen {
        reader: ImageReader,
        shown: Arc<AtomicUsize>,
        size: Arc<Mutex<Option<(i32, i32)>>>,
        last_index: Arc<Mutex<Option<usize>>>,
    }

    impl Screen {
        fn new(w: usize, h: usize) -> Self {
            Self::with_format(w, h, ImageFormat::YUV_420_888)
        }

        fn with_format(w: usize, h: usize, format: ImageFormat) -> Self {
            let mut reader = ImageReader::new(w as i32, h as i32, format, 4).expect("image reader");
            let shown = Arc::new(AtomicUsize::new(0));
            let size = Arc::new(Mutex::new(None));
            let last_index = Arc::new(Mutex::new(None));
            let (count, seen, index) = (shown.clone(), size.clone(), last_index.clone());
            reader
                .set_image_listener(Box::new(move |r| {
                    if let Ok(AcquireResult::Image(image)) = r.acquire_next_image() {
                        *lock(&seen) = image.width().ok().zip(image.height().ok());
                        if format == ImageFormat::RGBA_8888 {
                            *lock(&index) = rgba_frame_index(&image);
                        }
                        count.fetch_add(1, Ordering::SeqCst);
                    }
                }))
                .expect("listener");
            Self {
                reader,
                shown,
                size,
                last_index,
            }
        }

        fn window(&self) -> NativeWindow {
            self.reader.window().expect("window")
        }

        fn shown(&self) -> usize {
            self.shown.load(Ordering::SeqCst)
        }
    }

    /// The stripes `testing::stream` draws, read from an RGBA image.
    fn rgba_frame_index(image: &ndk::media::image_reader::Image) -> Option<usize> {
        let data = image.plane_data(0).ok()?;
        let stride = usize::try_from(image.plane_row_stride(0).ok()?).ok()?;
        let width = usize::try_from(image.width().ok()?).ok()?;
        let height = usize::try_from(image.height().ok()?).ok()?;
        let stripe = width / 8;
        let row = &data[(height / 2) * stride..];
        Some(
            (0..8)
                .filter(|b| {
                    row.get((b * stripe + stripe / 2) * 4)
                        .is_some_and(|&v| v > 128)
                })
                .map(|b| 1 << b)
                .sum(),
        )
    }

    /// Delivers units at the stream's frame rate, as a camera would.
    struct Paced(MemorySource);
    impl crate::Source for Paced {
        fn next(&mut self, timeout: Duration) -> Result<crate::Next, MediaError> {
            std::thread::sleep(STEP.min(timeout));
            self.0.next(timeout)
        }
    }

    const STEP: Duration = Duration::from_millis(25);

    fn play(decoder: Box<dyn VideoDecoder>, surface: SurfaceHandle, frames: usize) -> Player {
        Player::open_with_sink(
            Box::new(Paced(MemorySource::new(stream(frames, 8, STEP)))),
            decoder,
            PlayerOptions {
                pacing: Pacing::Realtime,
                on_frame: None,
            },
            Arc::new(surface),
        )
        .expect("player")
    }

    fn wait_for(what: &str, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn plays_into_a_surface_and_follows_it_when_retargeted() {
        let (first, second) = (Screen::new(W, H), Screen::new(W, H));
        let surface = SurfaceHandle::new(first.window());
        let decoder = MediaCodecDecoder::new(surface.clone());
        let player = play(Box::new(decoder), surface.clone(), 120);
        wait_for("pictures on the first surface", || first.shown() >= 10);
        surface.set_surface(second.window()).expect("retarget");
        let before = first.shown();
        wait_for("the end", || player.state() == PlayerState::Ended);
        wait_for("pictures on the second surface", || second.shown() >= 10);
        assert!(
            first.shown() <= before + 2,
            "the first surface stopped receiving ({before} -> {})",
            first.shown()
        );
        assert_eq!(*lock(&first.size), Some((W as i32, H as i32)));
        let s = player.stats();
        assert_eq!(s.decode_errors, 0);
        assert_eq!(
            s.published, 120,
            "the codec gave up every picture at the end"
        );
        eprintln!(
            "published {}, first surface {}, second {}",
            s.published,
            first.shown(),
            second.shown()
        );
        player.stop();
    }

    #[test]
    fn a_detached_surface_keeps_the_stream_running_until_one_is_attached() {
        let screen = Screen::new(W, H);
        let surface = SurfaceHandle::detached();
        let decoder = MediaCodecDecoder::new(surface.clone());
        let player = play(Box::new(decoder), surface.clone(), 160);
        // Decoding into the placeholder while no surface is attached.
        wait_for("pictures while detached", || player.stats().published >= 20);
        assert_eq!(screen.shown(), 0);
        surface.set_surface(screen.window()).expect("attach");
        wait_for("pictures on the attached surface", || screen.shown() >= 10);
        surface
            .detach()
            .expect("detach, as when a rotation destroys it");
        let shown = screen.shown();
        let published = player.stats().published;
        wait_for("more pictures while detached", || {
            player.stats().published >= published + 10
        });
        assert!(
            screen.shown() <= shown + 2,
            "nothing more on the old surface"
        );
        let again = Screen::new(W, H);
        surface.set_surface(again.window()).expect("re-attach");
        wait_for("the end", || player.state() == PlayerState::Ended);
        wait_for("pictures after re-attaching", || again.shown() >= 5);
        let s = player.stats();
        assert_eq!(
            (s.published, s.decode_errors),
            (160, 0),
            "one stream throughout"
        );
        player.stop();
    }

    /// MediaCodec made to fail after `ok` pictures, or (`ok == usize::MAX`)
    /// never to answer.
    struct Faulty {
        inner: MediaCodecDecoder,
        ok: usize,
        silent: bool,
    }
    impl VideoDecoder for Faulty {
        fn decode(&mut self, u: &AccessUnit) -> Result<Option<Picture>, MediaError> {
            self.inner.decode(u)
        }
        fn decode_frame(&mut self, u: &AccessUnit) -> Result<Option<Frame>, MediaError> {
            if self.silent {
                return Ok(None);
            }
            if self.ok == 0 {
                return Err(MediaError::Decoder("forced MediaCodec failure".into()));
            }
            let f = self.inner.decode_frame(u)?;
            self.ok -= usize::from(f.is_some());
            Ok(f)
        }
        fn reset(&mut self) -> Result<(), MediaError> {
            self.inner.reset()
        }
    }

    fn falls_back_and_keeps_showing_pictures(silent: bool) {
        let screen = Screen::with_format(W, H, ImageFormat::RGBA_8888);
        let surface = SurfaceHandle::new(screen.window());
        let faulty = Faulty {
            inner: MediaCodecDecoder::new(surface.clone()),
            ok: 10,
            silent,
        };
        let decoder = FallbackDecoder::new(Box::new(faulty), "test")
            .with_stall_timeout(Duration::from_millis(300));
        let fell_back = decoder.fell_back();
        let player = play(Box::new(decoder), surface, 120);
        wait_for("the end", || player.state() == PlayerState::Ended);
        wait_for("software pictures", || screen.shown() >= 60);
        assert!(fell_back.load(Ordering::SeqCst));
        assert_eq!(*lock(&screen.size), Some((W as i32, H as i32)));
        let last = *lock(&screen.last_index);
        assert!(
            last.is_some_and(|i| i >= 112),
            "last picture shown: {last:?}"
        );
        eprintln!(
            "silent={silent}: {} pictures shown, last frame {last:?}, published {}",
            screen.shown(),
            player.stats().published
        );
        player.stop();
    }

    #[test]
    fn a_failing_mediacodec_falls_back_to_software_on_the_same_surface() {
        falls_back_and_keeps_showing_pictures(false);
    }

    #[test]
    fn a_silent_mediacodec_falls_back_after_the_stall_timeout() {
        falls_back_and_keeps_showing_pictures(true);
    }

    /// Access units of an Annex-B recording: a new unit starts at parameter
    /// sets or at a slice with `first_mb_in_slice == 0`.
    fn access_units(data: &[u8]) -> Vec<AccessUnit> {
        let mut out: Vec<AccessUnit> = Vec::new();
        let mut current: Vec<u8> = Vec::new();
        let mut has_slice = false;
        for nal in h264::nal_units(data) {
            let t = h264::nal_type(nal).unwrap_or(0);
            let starts_picture = matches!(t, 6..=9)
                || (matches!(t, 1 | 5) && nal.get(1).is_some_and(|b| b & 0x80 != 0));
            if starts_picture && has_slice {
                let data = std::mem::take(&mut current);
                out.push(AccessUnit {
                    keyframe: h264::is_keyframe(&data),
                    data,
                    pts: None,
                });
                has_slice = false;
            }
            current.extend_from_slice(&[0, 0, 0, 1]);
            current.extend_from_slice(nal);
            has_slice |= matches!(t, 1 | 5);
        }
        if has_slice {
            out.push(AccessUnit {
                keyframe: h264::is_keyframe(&current),
                data: current,
                pts: None,
            });
        }
        out
    }

    /// Opt-in, on a device: `MEDIA_SAMPLE=<file.h264>` recorded from the DVR.
    #[test]
    #[ignore = "needs a recorded sample stream"]
    fn decodes_a_recorded_sample() {
        let path = std::env::var("MEDIA_SAMPLE").expect("MEDIA_SAMPLE");
        let units = access_units(&std::fs::read(path).expect("read"));
        let size = units
            .iter()
            .flat_map(|u| h264::nal_units(&u.data))
            .find(|n| h264::nal_type(n) == Some(h264::NAL_SPS))
            .and_then(h264::sps_dimensions)
            .expect("SPS");
        let screen = Screen::new(size.0, size.1);
        let mut decoder = MediaCodecDecoder::new(SurfaceHandle::new(screen.window()));
        let t0 = Instant::now();
        let mut frames = 0;
        for u in &units {
            if let Some(Frame::Pending(f)) = decoder.decode_frame(u).expect("decode") {
                f.render().expect("render");
                frames += 1;
            }
        }
        while let Some(Frame::Pending(f)) = decoder.drain().expect("drain") {
            f.render().expect("render");
            frames += 1;
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0 / units.len().max(1) as f64;
        wait_for("rendered pictures", || screen.shown() + 2 >= frames);
        eprintln!(
            "{} units {}x{}: {frames} frames out, {} shown, {ms:.1} ms/unit",
            units.len(),
            size.0,
            size.1,
            screen.shown()
        );
        assert_eq!(frames, units.len(), "every picture comes out");
        assert_eq!(*lock(&screen.size), Some((size.0 as i32, size.1 as i32)));
    }
}
