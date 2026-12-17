//! Chunked RSFm media stream (replay, download and live over port 9000).
#![no_main]
use libfuzzer_sys::fuzz_target;
use swann::media::{FrameReader, CHUNK_HEADER_LEN};

fuzz_target!(|data: &[u8]| {
    let _ = swann::media::parse_frame(0, data);
    let mut reader = FrameReader::new(std::io::Cursor::new(data));
    for _ in 0..=data.len() / CHUNK_HEADER_LEN + 1 {
        match reader.next_frame() {
            Ok(Some(f)) => assert!(f.h264.len() <= data.len()),
            Ok(None) | Err(_) => return,
        }
    }
    panic!("frame reader did not stop");
});
