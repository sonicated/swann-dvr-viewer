//! Decode an H.264 Annex-B file with OpenH264 and report per-frame cost.
//! Usage: decode_bench <file.h264>
use std::time::Instant;

use openh264::decoder::Decoder;
use openh264::formats::YUVSource;
use openh264::nal_units;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: decode_bench <file.h264>");
    let data = std::fs::read(&path).expect("read input");
    let mut dec = Decoder::new().expect("decoder");
    let mut rgb = Vec::new();
    let (mut frames, mut errors) = (0u32, 0u32);
    let mut dims = (0, 0);
    let mut convert = std::time::Duration::ZERO;
    let t0 = Instant::now();
    for nal in nal_units(&data) {
        match dec.decode(nal) {
            Ok(Some(yuv)) => {
                frames += 1;
                dims = yuv.dimensions();
                rgb.resize(dims.0 * dims.1 * 3, 0);
                let c = Instant::now();
                yuv.write_rgb8(&mut rgb);
                convert += c.elapsed();
            }
            Ok(None) => {}
            Err(_) => errors += 1,
        }
    }
    let total = t0.elapsed();
    let decode = total - convert;
    println!(
        "openh264: {frames} frames {}x{} errors {errors}; decode {:.1} ms/frame, rgb convert {:.1} ms/frame, total {:.2} s",
        dims.0,
        dims.1,
        decode.as_secs_f64() * 1000.0 / f64::from(frames.max(1)),
        convert.as_secs_f64() * 1000.0 / f64::from(frames.max(1)),
        total.as_secs_f64()
    );
}
