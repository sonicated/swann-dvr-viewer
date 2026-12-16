//! Test-only H.264 streams, encoded locally with OpenH264 so tests need no
//! fixtures or network. Each frame shows its index as 8 black/white stripes.

use std::time::Duration;

use openh264::encoder::{Encoder, EncoderConfig};
use openh264::formats::{RgbSliceU8, YUVBuffer};
use openh264::OpenH264API;

use crate::{h264, AccessUnit, Picture};

pub const W: usize = 128;
pub const H: usize = 64;
const BITS: usize = 8;
const STRIPE: usize = W / BITS;

fn rgb_for(index: usize) -> Vec<u8> {
    let mut rgb = vec![0u8; W * H * 3];
    for y in 0..H {
        for x in 0..W {
            let on = (index >> (x / STRIPE)) & 1 == 1;
            let v = if on { 235 } else { 16 };
            let p = (y * W + x) * 3;
            rgb[p..p + 3].fill(v);
        }
    }
    rgb
}

/// `n` access units, a keyframe every `gop` frames, `step` apart in time.
pub fn stream(n: usize, gop: usize, step: Duration) -> Vec<AccessUnit> {
    let config = EncoderConfig::new().skip_frames(false);
    let mut enc = Encoder::with_api_config(OpenH264API::from_source(), config).expect("encoder");
    (0..n)
        .map(|i| {
            if i % gop == 0 {
                enc.force_intra_frame();
            }
            let yuv = YUVBuffer::from_rgb8_source(RgbSliceU8::new(&rgb_for(i), (W, H)));
            let data = enc.encode(&yuv).expect("encode").to_vec();
            AccessUnit {
                keyframe: h264::is_keyframe(&data),
                data,
                pts: Some(step * i as u32),
            }
        })
        .collect()
}

/// Recover the frame index drawn by [`stream`].
pub fn frame_index(p: &Picture) -> usize {
    let y = p.height / 2;
    (0..BITS)
        .filter(|b| {
            let x = b * STRIPE + STRIPE / 2;
            p.rgba[(y * p.width + x) * 4] > 128
        })
        .map(|b| 1 << b)
        .sum()
}

#[test]
fn generated_stream_has_keyframes_where_requested() {
    let units = stream(17, 8, Duration::from_millis(40));
    let keys: Vec<usize> = (0..units.len()).filter(|&i| units[i].keyframe).collect();
    assert_eq!(keys, [0, 8, 16]);
    assert!(units.iter().all(|u| !u.data.is_empty()));
}
