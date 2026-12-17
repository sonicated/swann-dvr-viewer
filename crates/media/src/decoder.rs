//! Video decoding behind a trait: OpenH264 (software), and a fallback
//! wrapper that switches a stream from a hardware decoder to OpenH264.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;

use crate::{AccessUnit, Frame, MediaError, Picture};

/// Largest picture accepted (well above the DVR's 2560×1944 main stream);
/// the stream is untrusted, so the RGBA allocation is bounded.
pub const MAX_PIXELS: usize = 4096 * 4096;

pub trait VideoDecoder: Send {
    /// Decode one access unit; returns a picture when one completes.
    fn decode(&mut self, unit: &AccessUnit) -> Result<Option<Picture>, MediaError>;
    /// Discard all decoding state, e.g. after a seek.
    fn reset(&mut self) -> Result<(), MediaError>;
    /// Decode one access unit into a frame to present. Software decoders
    /// return their pictures; a hardware decoder overrides this to keep
    /// frames in its own buffers.
    fn decode_frame(&mut self, unit: &AccessUnit) -> Result<Option<Frame>, MediaError> {
        Ok(self.decode(unit)?.map(Frame::Picture))
    }
    /// After the source ended: the next picture still held by the decoder,
    /// until `None`. A seek ([`VideoDecoder::reset`]) starts afresh.
    fn drain(&mut self) -> Result<Option<Frame>, MediaError> {
        Ok(None)
    }
}

pub struct OpenH264Decoder {
    inner: Decoder,
}

impl OpenH264Decoder {
    pub fn new() -> Result<Self, MediaError> {
        Ok(Self {
            inner: Decoder::new().map_err(decoder_error)?,
        })
    }
}

fn decoder_error(e: openh264::Error) -> MediaError {
    MediaError::Decoder(e.to_string())
}

impl VideoDecoder for OpenH264Decoder {
    fn decode(&mut self, unit: &AccessUnit) -> Result<Option<Picture>, MediaError> {
        let mut out = None;
        for nal in openh264::nal_units(&unit.data) {
            if let Some(yuv) = self.inner.decode(nal).map_err(decoder_error)? {
                let (width, height) = yuv.dimensions();
                let pixels = width
                    .checked_mul(height)
                    .filter(|&n| n <= MAX_PIXELS)
                    .ok_or(MediaError::TooLarge(width, height))?;
                let mut rgba = vec![0u8; pixels * 4];
                yuv.write_rgba8(&mut rgba);
                out = Some(Picture {
                    width,
                    height,
                    rgba,
                    pts: unit.pts,
                });
            }
        }
        Ok(out)
    }

    fn reset(&mut self) -> Result<(), MediaError> {
        self.inner = Decoder::new().map_err(decoder_error)?;
        Ok(())
    }
}

/// How long a keyframe may go without a picture before the primary
/// decoder is given up.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(2);

/// A primary (hardware) decoder with OpenH264 as the automatic fallback for
/// this stream: taken when the primary fails to configure, reports an error,
/// or gives no picture for a keyframe within [`STALL_TIMEOUT`]. Software
/// decoding starts at the next keyframe; the switch is logged.
pub struct FallbackDecoder {
    primary: Option<Box<dyn VideoDecoder>>,
    software: Option<OpenH264Decoder>,
    label: String,
    stall_timeout: Duration,
    /// When the primary was given a keyframe it has not answered yet.
    waiting_since: Option<Instant>,
    need_keyframe: bool,
    fell_back: Arc<AtomicBool>,
}

impl FallbackDecoder {
    /// `label` names the stream in the log, e.g. `"CH2 sub"`.
    pub fn new(primary: Box<dyn VideoDecoder>, label: impl Into<String>) -> Self {
        Self {
            primary: Some(primary),
            software: None,
            label: label.into(),
            stall_timeout: STALL_TIMEOUT,
            waiting_since: None,
            need_keyframe: false,
            fell_back: Arc::default(),
        }
    }

    pub fn with_stall_timeout(mut self, timeout: Duration) -> Self {
        self.stall_timeout = timeout;
        self
    }

    /// Becomes `true` when this stream switched to software decoding.
    pub fn fell_back(&self) -> Arc<AtomicBool> {
        self.fell_back.clone()
    }

    fn fall_back(&mut self, why: &str) {
        tracing::warn!(
            "{}: hardware decoding failed ({why}); decoding this stream in software",
            self.label
        );
        // Dropping the primary releases its codec and frees the surface.
        self.primary = None;
        self.waiting_since = None;
        self.need_keyframe = true;
        self.fell_back.store(true, Ordering::SeqCst);
    }

    fn software(&mut self, unit: &AccessUnit) -> Result<Option<Picture>, MediaError> {
        if self.need_keyframe && !unit.keyframe {
            return Ok(None);
        }
        self.need_keyframe = false;
        let decoder = match &mut self.software {
            Some(d) => d,
            None => self.software.insert(OpenH264Decoder::new()?),
        };
        decoder.decode(unit)
    }
}

impl VideoDecoder for FallbackDecoder {
    fn decode(&mut self, unit: &AccessUnit) -> Result<Option<Picture>, MediaError> {
        match self.decode_frame(unit)? {
            Some(Frame::Picture(p)) => Ok(Some(p)),
            Some(Frame::Pending(_)) => Err(MediaError::Unsupported("RGBA pictures")),
            None => Ok(None),
        }
    }

    fn decode_frame(&mut self, unit: &AccessUnit) -> Result<Option<Frame>, MediaError> {
        if let Some(primary) = &mut self.primary {
            match primary.decode_frame(unit) {
                Ok(Some(frame)) => {
                    self.waiting_since = None;
                    return Ok(Some(frame));
                }
                Ok(None) => {
                    if unit.keyframe && self.waiting_since.is_none() {
                        self.waiting_since = Some(Instant::now());
                    }
                    let stalled = self
                        .waiting_since
                        .is_some_and(|t| t.elapsed() >= self.stall_timeout);
                    if !stalled {
                        return Ok(None);
                    }
                    let secs = self.stall_timeout.as_secs_f32();
                    self.fall_back(&format!("no picture {secs:.1} s after a keyframe"));
                }
                Err(e) => self.fall_back(&e.to_string()),
            }
        }
        Ok(self.software(unit)?.map(Frame::Picture))
    }

    fn reset(&mut self) -> Result<(), MediaError> {
        self.waiting_since = None;
        match (&mut self.primary, &mut self.software) {
            (Some(p), _) => p.reset(),
            (None, Some(s)) => s.reset(),
            (None, None) => Ok(()),
        }
    }

    fn drain(&mut self) -> Result<Option<Frame>, MediaError> {
        match &mut self.primary {
            Some(p) => p.drain(),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::{frame_index, stream, H, W};

    #[test]
    fn decodes_every_frame_of_a_local_stream() {
        let units = stream(24, 8, Duration::from_millis(100));
        let mut dec = OpenH264Decoder::new().expect("decoder");
        for (i, u) in units.iter().enumerate() {
            let p = dec.decode(u).expect("decode").expect("picture");
            assert_eq!((p.width, p.height, p.rgba.len()), (W, H, W * H * 4));
            assert_eq!(p.pts, u.pts);
            assert_eq!(frame_index(&p), i);
        }
    }

    #[test]
    fn reset_then_keyframe_decodes() {
        let units = stream(16, 8, Duration::from_millis(100));
        let mut dec = OpenH264Decoder::new().expect("decoder");
        for u in &units[..5] {
            dec.decode(u).expect("decode");
        }
        dec.reset().expect("reset");
        let p = dec.decode(&units[8]).expect("decode").expect("picture");
        assert_eq!(frame_index(&p), 8);
    }

    /// Stands in for a hardware decoder: frames for the first `ok` units,
    /// then an error (`fail`) or silence.
    struct Primary {
        ok: usize,
        fail: bool,
    }
    impl VideoDecoder for Primary {
        fn decode(&mut self, _: &AccessUnit) -> Result<Option<Picture>, MediaError> {
            if self.ok == 0 {
                return if self.fail {
                    Err(MediaError::Decoder("codec error".into()))
                } else {
                    Ok(None)
                };
            }
            self.ok -= 1;
            Ok(Some(Picture {
                width: 1,
                height: 1,
                rgba: vec![0; 4],
                pts: None,
            }))
        }
        fn reset(&mut self) -> Result<(), MediaError> {
            Ok(())
        }
    }

    /// Feed `units`, returning (pictures from the primary, frame indexes
    /// decoded in software).
    fn run(dec: &mut FallbackDecoder, units: &[AccessUnit]) -> (usize, Vec<usize>) {
        let (mut hw, mut sw) = (0, Vec::new());
        for u in units {
            match dec.decode_frame(u).expect("decode") {
                Some(Frame::Picture(p)) if p.width == 1 => hw += 1,
                Some(Frame::Picture(p)) => sw.push(frame_index(&p)),
                _ => {}
            }
        }
        (hw, sw)
    }

    #[test]
    fn a_failing_primary_switches_the_stream_to_software_at_a_keyframe() {
        let units = stream(24, 8, Duration::from_millis(100));
        let mut dec = FallbackDecoder::new(Box::new(Primary { ok: 3, fail: true }), "CH1 sub");
        let flag = dec.fell_back();
        let (hw, sw) = run(&mut dec, &units);
        assert_eq!(hw, 3);
        assert_eq!(
            sw,
            (8..24).collect::<Vec<_>>(),
            "software from the next keyframe"
        );
        assert!(flag.load(Ordering::SeqCst));

        let mut fine = FallbackDecoder::new(Box::new(Primary { ok: 99, fail: true }), "CH2");
        assert_eq!(run(&mut fine, &units), (24, vec![]));
        assert!(!fine.fell_back().load(Ordering::SeqCst));
    }

    #[test]
    fn a_silent_primary_is_given_up_after_the_stall_timeout() {
        let units = stream(24, 8, Duration::from_millis(100));
        let mut dec = FallbackDecoder::new(Box::new(Primary { ok: 0, fail: false }), "CH3")
            .with_stall_timeout(Duration::from_millis(50));
        let (hw, sw) = run(&mut dec, &units[..8]);
        assert_eq!((hw, sw.len()), (0, 0), "waiting within the timeout");
        std::thread::sleep(Duration::from_millis(60));
        let (_, sw) = run(&mut dec, &units[8..]);
        assert_eq!(
            sw.first(),
            Some(&8),
            "the stalled keyframe decodes in software"
        );
        assert!(dec.fell_back().load(Ordering::SeqCst));
    }

    #[test]
    fn garbage_does_not_produce_a_picture() {
        let mut dec = OpenH264Decoder::new().expect("decoder");
        let junk = AccessUnit {
            data: vec![0, 0, 0, 1, 0x41, 0xff, 0x00, 0x12, 0x34],
            keyframe: false,
            pts: None,
        };
        assert!(matches!(
            dec.decode(&junk),
            Ok(None) | Err(MediaError::Decoder(_))
        ));
    }
}
