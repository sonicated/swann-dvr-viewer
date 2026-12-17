//! The keyless "ysf" permutation: decrypt any input, round-trip within limits.
#![no_main]
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(plain) = swann::ysf::decrypt(data) {
        assert_eq!(plain.len(), data.len());
        assert_eq!(swann::ysf::encrypt(&plain).ok().as_deref(), Some(data));
    }
});
