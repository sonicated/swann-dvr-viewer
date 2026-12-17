//! Parser robustness (task 9.1): every parser of recorder data is fed
//! truncated, malformed, oversized and random input. Each must return an
//! error or a bounded result, never panic, hang or allocate without limit.
//!
//! Inputs are synthetic and seeded, so failures reproduce. The same entry
//! points are exercised without limits by the fuzz targets in `fuzz/`.

use std::io::Cursor;

use swann::frame::{self, Header, HEADER_LEN, MAX_PAYLOAD};
use swann::media::{self, FrameReader, CHUNK_HEADER_LEN, MAX_CHUNK_DATA, RSFM_HEADER_LEN};
use swann::msg::{self, DvrTime, RECORD_LEN};
use swann::{rtsp, ysf};

/// xorshift64*: small, seeded, dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max + 1);
        (0..n).map(|_| self.next() as u8).collect()
    }
    /// `base` with a few random bytes overwritten.
    fn mutate(&mut self, base: &[u8]) -> Vec<u8> {
        let mut v = base.to_vec();
        if v.is_empty() {
            return v;
        }
        for _ in 0..=self.below(4) {
            let i = self.below(v.len());
            v[i] = self.next() as u8;
        }
        v
    }
}

const ROUNDS: usize = 3000;

fn time(h: u8) -> DvrTime {
    DvrTime::new(2026, 1, 2, h, 0, 0)
}

fn record(start: DvrTime, end: DvrTime, size: u32) -> Vec<u8> {
    let mut r = vec![0u8; RECORD_LEN];
    r[0..4].copy_from_slice(&(RECORD_LEN as u32).to_le_bytes());
    r[4..12].copy_from_slice(&start.encode());
    r[12..20].copy_from_slice(&end.encode());
    r[20..24].copy_from_slice(&[0, 0, 1, 0]);
    r[24..28].copy_from_slice(&size.to_le_bytes());
    r[28..34].copy_from_slice(&[1, 0, 2, 3, 4, 0]);
    r
}

fn calendar_entry(day: u8) -> Vec<u8> {
    let mut e = 12u32.to_le_bytes().to_vec();
    e.extend(2026u16.to_le_bytes());
    e.extend([1, day]);
    e.extend(0x0100_0000u32.to_le_bytes());
    e
}

/// A plain (version 0) reply, as the recorder sends for search and calendar.
fn plain_message(payload: &[u8]) -> Vec<u8> {
    let mut h = [0u8; HEADER_LEN];
    h[4..6].copy_from_slice(&msg::types::SEARCH.to_le_bytes());
    h[6..8].copy_from_slice(&msg::types::SEARCH_SUB.to_le_bytes());
    h[8..12].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    h[12..16].copy_from_slice(&7u32.to_le_bytes());
    let mut m = h.to_vec();
    m.extend_from_slice(payload);
    m
}

fn rsfm(kind: u8, payload_len: u32, h264: &[u8]) -> Vec<u8> {
    let mut f = b"RSFm".to_vec();
    f.extend([kind, 1, 0, 0]);
    f.extend(1u32.to_le_bytes());
    f.extend(payload_len.to_le_bytes());
    f.extend(1_767_355_200_000_000u64.to_le_bytes());
    f.extend([0u8; 8]);
    f.extend(704u16.to_le_bytes());
    f.extend(480u16.to_le_bytes());
    f.extend([0u8; 4]);
    f.extend_from_slice(h264);
    f
}

fn chunked(frame_no: u32, frame: &[u8], chunk: usize) -> Vec<u8> {
    let parts: Vec<&[u8]> = frame.chunks(chunk).collect();
    let mut out = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        out.extend(0u16.to_le_bytes());
        out.extend((parts.len() as u16).to_le_bytes());
        out.extend(frame_no.to_le_bytes());
        out.extend((i as u16).to_le_bytes());
        out.extend((p.len() as u16).to_le_bytes());
        out.extend_from_slice(p);
    }
    out
}

/// Drain a frame reader; it must stop (error, marker or EOF) within the input.
fn drain(stream: &[u8]) -> usize {
    let mut r = FrameReader::new(Cursor::new(stream));
    let mut frames = 0;
    // Each successful frame consumes at least one chunk header, so a reader
    // that keeps returning frames past this bound is not consuming input.
    for _ in 0..=stream.len() / CHUNK_HEADER_LEN + 1 {
        match r.next_frame() {
            Ok(Some(f)) => {
                assert!(f.h264.len() <= stream.len());
                frames += 1;
            }
            Ok(None) | Err(_) => return frames,
        }
    }
    panic!("frame reader did not stop");
}

#[test]
fn message_reader_rejects_every_truncation() {
    let valid = plain_message(&record(time(10), time(11), 1));
    assert!(frame::read_message(&mut Cursor::new(&valid)).is_ok());
    for cut in 0..valid.len() {
        assert!(
            frame::read_message(&mut Cursor::new(&valid[..cut])).is_err(),
            "truncated at {cut}"
        );
    }
    let v2 = frame::encode_request(msg::types::SEARCH, msg::types::SEARCH_SUB, 3, &[9; 152])
        .expect("encode");
    assert!(frame::read_message(&mut Cursor::new(&v2)).is_ok());
    for cut in 0..v2.len() {
        assert!(frame::read_message(&mut Cursor::new(&v2[..cut])).is_err());
    }
}

#[test]
fn message_reader_refuses_oversized_lengths_before_allocating() {
    for len in [MAX_PAYLOAD as u32 + 1, u32::MAX / 2, u32::MAX] {
        let mut h = [0u8; HEADER_LEN];
        h[8..12].copy_from_slice(&len.to_le_bytes());
        let e = frame::read_message(&mut Cursor::new(&h)).expect_err("oversized");
        assert!(e.to_string().contains("exceeds"), "{e}");
    }
    // Obfuscated payloads are capped lower by the permutation's limit.
    let mut h = [0u8; HEADER_LEN];
    h[0] = 0; // build a version-0 header, then claim version 2 below
    h[8..12].copy_from_slice(&((ysf::MAX_LEN + 1) as u32).to_le_bytes());
    let mut plain = h;
    plain[0] = 2;
    let mut raw = plain[..2].to_vec();
    raw.extend(ysf::encrypt(&h[2..]).expect("encrypt"));
    raw.extend(vec![0u8; ysf::MAX_LEN + 1]);
    assert!(frame::read_message(&mut Cursor::new(&raw)).is_err());
}

#[test]
fn header_decode_never_panics() {
    let mut rng = Rng(0x5eed_0001);
    for _ in 0..ROUNDS * 3 {
        let mut raw = [0u8; HEADER_LEN];
        raw.iter_mut().for_each(|b| *b = rng.next() as u8);
        match Header::decode(&raw) {
            Ok(h) => assert!(h.version == 0 || h.version == 2),
            Err(_) => assert!(matches!(raw[0] & 3, 1 | 3)),
        }
    }
}

#[test]
fn message_reader_survives_random_and_mutated_input() {
    let mut rng = Rng(0x5eed_0002);
    let valid =
        plain_message(&[record(time(10), time(11), 1), record(time(12), time(13), 2)].concat());
    for _ in 0..ROUNDS {
        let _ = frame::read_message(&mut Cursor::new(rng.bytes(256)));
        if let Ok(m) = frame::read_message(&mut Cursor::new(rng.mutate(&valid))) {
            assert!(m.payload.len() <= MAX_PAYLOAD);
            let _ = msg::parse_search(&m.payload);
            let _ = msg::parse_calendar(&m.payload);
        }
    }
}

#[test]
fn ysf_bounds_and_random_lengths() {
    let mut rng = Rng(0x5eed_0003);
    for _ in 0..200 {
        let data = rng.bytes(4096);
        let enc = ysf::encrypt(&data).expect("within limit");
        assert_eq!(ysf::decrypt(&enc).expect("within limit"), data);
    }
    assert!(ysf::decrypt(&vec![0u8; ysf::MAX_LEN + 1]).is_err());
    assert!(ysf::encrypt(&vec![0u8; ysf::MAX_LEN + 1]).is_err());
    assert!(ysf::decrypt(&[]).expect("empty").is_empty());
}

#[test]
fn search_and_calendar_replies_reject_partial_entries() {
    let recs = [record(time(10), time(11), 1), record(time(12), time(13), 2)].concat();
    assert_eq!(msg::parse_search(&recs).expect("valid").len(), 2);
    for cut in (1..recs.len()).filter(|c| c % RECORD_LEN != 0) {
        assert!(msg::parse_search(&recs[..cut]).is_err(), "cut {cut}");
    }
    let days = [calendar_entry(1), calendar_entry(2)].concat();
    assert_eq!(msg::parse_calendar(&days).expect("valid").len(), 2);
    for cut in (1..days.len()).filter(|c| c % 12 != 0) {
        assert!(msg::parse_calendar(&days[..cut]).is_err(), "cut {cut}");
    }
    // A record whose length word lies, and one with an impossible date.
    let mut lying = record(time(10), time(11), 1);
    lying[0..4].copy_from_slice(&4096u32.to_le_bytes());
    assert!(msg::parse_search(&lying).is_err());
    let mut bad_date = record(time(10), time(11), 1);
    bad_date[6] = 13; // month 13
    assert!(msg::parse_search(&bad_date).is_err());
    assert!(msg::parse_search(&[]).expect("empty").is_empty());
}

#[test]
fn search_and_calendar_survive_random_input() {
    let mut rng = Rng(0x5eed_0004);
    let recs = [record(time(10), time(11), 1), record(time(12), time(13), 2)].concat();
    for _ in 0..ROUNDS {
        let r = rng.bytes(RECORD_LEN * 4);
        if let Ok(v) = msg::parse_search(&r) {
            assert!(v.len() <= r.len() / RECORD_LEN);
        }
        if let Ok(v) = msg::parse_calendar(&r) {
            assert!(v.len() <= r.len() / 12);
        }
        if let Ok(v) = msg::parse_search(&rng.mutate(&recs)) {
            for e in v {
                let _ = e.locator();
            }
        }
    }
}

#[test]
fn login_reply_fields_are_bounded() {
    let mut rng = Rng(0x5eed_0005);
    for len in 0..msg::LOGIN_REPLY_SESSION_KEY_OFFSET + 4 {
        assert!(msg::session_key(&vec![0u8; len]).is_err(), "len {len}");
    }
    assert!(msg::session_key(&vec![0u8; 1232]).is_ok());
    for _ in 0..ROUNDS {
        let r = rng.bytes(2048);
        let _ = msg::session_key(&r);
        let strings = msg::login_reply_strings(&r);
        assert!(strings.iter().map(String::len).sum::<usize>() <= r.len() * 3);
        let _ = DvrTime::decode(&r);
    }
}

#[test]
fn rsfm_frames_reject_lying_lengths() {
    let h264 = [0, 0, 0, 1, 0x65, 1, 2, 3];
    let ok = rsfm(b'I', h264.len() as u32, &h264);
    assert_eq!(media::parse_frame(1, &ok).expect("valid").h264, h264);
    for cut in 0..ok.len() {
        assert!(media::parse_frame(1, &ok[..cut]).is_err(), "cut {cut}");
    }
    for len in [h264.len() as u32 + 1, u32::MAX] {
        assert!(media::parse_frame(1, &rsfm(b'I', len, &h264)).is_err());
    }
    let mut not_rsfm = ok.clone();
    not_rsfm[0] = b'X';
    assert!(media::parse_frame(1, &not_rsfm).is_err());
    assert!(media::parse_frame(1, &[0u8; RSFM_HEADER_LEN - 1]).is_err());
}

#[test]
fn frame_reader_handles_truncated_and_hostile_streams() {
    let h264 = vec![7u8; 3000];
    let mut stream = chunked(1, &rsfm(b'I', h264.len() as u32, &h264), 1400);
    stream.extend(chunked(2, &rsfm(b'P', 4, &[0, 0, 1, 0x41]), 1400));
    assert_eq!(drain(&stream), 2);
    for cut in 0..stream.len() {
        assert!(drain(&stream[..cut]) <= 2);
    }
    // Chunk index past count, zero count, oversized chunk length.
    for (count, index, len) in [(2u16, 2u16, 10u16), (0, 0, 10), (1, 0, u16::MAX)] {
        let mut c = 0u16.to_le_bytes().to_vec();
        c.extend(count.to_le_bytes());
        c.extend(1u32.to_le_bytes());
        c.extend(index.to_le_bytes());
        c.extend(len.to_le_bytes());
        c.extend(vec![0u8; usize::from(len).min(MAX_CHUNK_DATA + 1)]);
        let mut r = FrameReader::new(Cursor::new(c));
        if usize::from(len) > MAX_CHUNK_DATA || count == 0 || index >= count {
            assert!(r.next_frame().is_err());
        }
    }
    // A frame that keeps growing without its last chunk stops at MAX_FRAME.
    let mut grow = Vec::new();
    let piece = vec![0u8; MAX_CHUNK_DATA];
    for i in 0..(media::MAX_FRAME / MAX_CHUNK_DATA + 2) {
        grow.extend(0u16.to_le_bytes());
        grow.extend(u16::MAX.to_le_bytes());
        grow.extend(9u32.to_le_bytes());
        grow.extend((i as u16).to_le_bytes());
        grow.extend((MAX_CHUNK_DATA as u16).wrapping_sub(1).to_le_bytes());
        grow.extend_from_slice(&piece[..MAX_CHUNK_DATA - 1]);
    }
    let e = FrameReader::new(Cursor::new(grow))
        .next_frame()
        .expect_err("size limit");
    assert!(e.to_string().contains("limit"), "{e}");
}

#[test]
fn frame_reader_survives_random_streams() {
    let mut rng = Rng(0x5eed_0006);
    let h264 = vec![5u8; 2000];
    let valid = chunked(3, &rsfm(b'I', h264.len() as u32, &h264), 700);
    for _ in 0..ROUNDS {
        drain(&rng.bytes(512));
        drain(&rng.mutate(&valid));
    }
}

#[test]
fn sdp_parser_accepts_anything() {
    let mut rng = Rng(0x5eed_0007);
    let sample = "v=0\r\nm=video 0 RTP/AVP 96\r\na=rtpmap:96 H264/90000\r\na=control:trackID=1\r\n";
    assert_eq!(rtsp::sdp_media(sample)[0].1, "H264/90000");
    for _ in 0..ROUNDS {
        let s = String::from_utf8_lossy(&rng.mutate(sample.as_bytes())).into_owned();
        let _ = rtsp::sdp_media(&s);
        let r = String::from_utf8_lossy(&rng.bytes(300)).into_owned();
        assert!(rtsp::sdp_media(&r).len() <= r.len());
    }
}
