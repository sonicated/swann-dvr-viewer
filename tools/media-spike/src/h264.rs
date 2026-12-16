//! H.264 helpers: AVCC/avcC to Annex-B, and OpenH264 decode to RGBA.

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;

use crate::Rgba;

const START: [u8; 4] = [0, 0, 0, 1];

/// SPS and PPS from an `avcC` record, as Annex-B.
pub fn avcc_config_to_annexb(avcc: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if avcc.len() < 7 {
        return out;
    }
    let mut i = 5;
    let nsps = (avcc[i] & 0x1f) as usize;
    i += 1;
    for _ in 0..nsps {
        if i + 2 > avcc.len() {
            return out;
        }
        let len = u16::from_be_bytes([avcc[i], avcc[i + 1]]) as usize;
        i += 2;
        if i + len > avcc.len() {
            return out;
        }
        out.extend_from_slice(&START);
        out.extend_from_slice(&avcc[i..i + len]);
        i += len;
    }
    if i >= avcc.len() {
        return out;
    }
    let npps = avcc[i] as usize;
    i += 1;
    for _ in 0..npps {
        if i + 2 > avcc.len() {
            return out;
        }
        let len = u16::from_be_bytes([avcc[i], avcc[i + 1]]) as usize;
        i += 2;
        if i + len > avcc.len() {
            return out;
        }
        out.extend_from_slice(&START);
        out.extend_from_slice(&avcc[i..i + len]);
        i += len;
    }
    out
}

/// 4-byte length-prefixed NAL units to Annex-B; returns the number appended.
pub fn avcc_to_annexb(data: &[u8], out: &mut Vec<u8>) -> usize {
    let mut n = 0;
    let mut i = 0;
    while i + 4 <= data.len() {
        let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
        i += 4;
        if i + len > data.len() {
            break;
        }
        out.extend_from_slice(&START);
        out.extend_from_slice(&data[i..i + len]);
        i += len;
        n += 1;
    }
    n
}

/// Decode one Annex-B access unit; returns the picture if one completed.
/// `pictures` and `errors` count decoder outputs and failures (diagnostics).
pub fn decode_rgba(
    dec: &mut Decoder,
    annexb: &[u8],
    pictures: &mut u64,
    errors: &mut u64,
) -> Option<Rgba> {
    let mut last = None;
    for nal in openh264::nal_units(annexb) {
        match dec.decode(nal) {
            Ok(Some(yuv)) => {
                *pictures += 1;
                let (w, h) = yuv.dimensions();
                let mut data = vec![0u8; w * h * 4];
                yuv.write_rgba8(&mut data);
                last = Some(Rgba {
                    width: w,
                    height: h,
                    data,
                });
            }
            Ok(None) => {}
            Err(_) => *errors += 1,
        }
    }
    last
}
