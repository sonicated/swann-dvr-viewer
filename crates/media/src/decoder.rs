//! Video decoding behind a trait, with OpenH264 (software) as the decoder.

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;

use crate::{AccessUnit, MediaError, Picture};

/// Largest picture accepted (well above the DVR's 2560×1944 main stream);
/// the stream is untrusted, so the RGBA allocation is bounded.
pub const MAX_PIXELS: usize = 4096 * 4096;

pub trait VideoDecoder: Send {
    /// Decode one access unit; returns a picture when one completes.
    fn decode(&mut self, unit: &AccessUnit) -> Result<Option<Picture>, MediaError>;
    /// Discard all decoding state, e.g. after a seek.
    fn reset(&mut self) -> Result<(), MediaError>;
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
