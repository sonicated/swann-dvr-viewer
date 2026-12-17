//! Framed messages from the recorder: header (plain or obfuscated) + payload.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut cursor = std::io::Cursor::new(data);
    while let Ok(m) = swann::frame::read_message(&mut cursor) {
        assert!(m.payload.len() <= swann::frame::MAX_PAYLOAD);
        let _ = swann::msg::parse_search(&m.payload);
        let _ = swann::msg::parse_calendar(&m.payload);
        let _ = swann::msg::session_key(&m.payload);
    }
});
