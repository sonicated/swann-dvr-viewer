//! Reply payloads: search records, calendar days, login reply, times, SDP.
#![no_main]
use libfuzzer_sys::fuzz_target;
use swann::msg;

fuzz_target!(|data: &[u8]| {
    if let Ok(records) = msg::parse_search(data) {
        assert!(records.len() <= data.len() / msg::RECORD_LEN);
        for r in records {
            let _ = r.locator();
        }
    }
    let _ = msg::parse_calendar(data);
    let _ = msg::session_key(data);
    let _ = msg::login_reply_strings(data);
    let _ = msg::DvrTime::decode(data);
    let _ = swann::rtsp::sdp_media(&String::from_utf8_lossy(data));
});
