//! Message payload layouts observed on firmware 8.1.0 (archive.md).

use crate::{proto, Result};

pub mod types {
    pub const LOGIN: u16 = 31;
    pub const HEARTBEAT: u16 = 32;
    pub const LIVE: u16 = 71;
    pub const CALENDAR: u16 = 111;
    pub const CALENDAR_SUB: u16 = 102;
    pub const SEARCH: u16 = 112;
    pub const SEARCH_SUB: u16 = 101;
    pub const REPLAY: u16 = 121;
    /// Replay control on the media connection; subtype 121 starts the flow.
    pub const REPLAY_CONTROL: u16 = 122;
    pub const REPLAY_START_SUB: u16 = 121;
    pub const REPLAY_PAUSE_SUB: u16 = 122;
    pub const DOWNLOAD: u16 = 131;
    pub const CLIENT_INFO: u16 = 439;
    pub const STATUS: u16 = 890;
    pub const STATUS_DEVICE: u16 = 610;
    pub const STATUS_CHANNELS: u16 = 611;
    pub const QUERY_PARAM: u16 = 211;
    pub const PARAM_SYSTEM_BASE: u16 = 502;
    pub const UNKNOWN_626: u16 = 626;
}

/// Recorder-local wall-clock time as sent on the wire (8 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DvrTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl DvrTime {
    pub fn new(year: u16, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Self {
        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }
    pub fn encode(&self) -> [u8; 8] {
        let y = self.year.to_le_bytes();
        [
            y[0],
            y[1],
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            0,
        ]
    }
    pub fn decode(b: &[u8]) -> Result<Self> {
        if b.len() < 8 {
            return proto("DvrTime needs 8 bytes");
        }
        let t = Self::new(
            u16::from_le_bytes([b[0], b[1]]),
            b[2],
            b[3],
            b[4],
            b[5],
            b[6],
        );
        let valid = (1..=12).contains(&t.month)
            && (1..=31).contains(&t.day)
            && t.hour < 24
            && t.minute < 60
            && t.second < 61;
        if !valid {
            return proto(format!("invalid DvrTime {t:?}"));
        }
        Ok(t)
    }
}

impl std::fmt::Display for DvrTime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

pub const ALL_TYPES: u32 = 0xFFFF_FFFF;
const LOGIN_FIELD: usize = 36;

/// 80-byte login payload. **Contains the password**: never log it.
pub fn login_payload(user: &str, pass: &str) -> Result<Vec<u8>> {
    let (u, p) = (user.as_bytes(), pass.as_bytes());
    if u.is_empty() || u.len() >= LOGIN_FIELD || p.len() >= LOGIN_FIELD {
        return proto("username/password must be 1..35 bytes");
    }
    let mut b = vec![0u8; 80];
    b[..u.len()].copy_from_slice(u);
    b[LOGIN_FIELD..LOGIN_FIELD + p.len()].copy_from_slice(p);
    b[76..80].copy_from_slice(&5u32.to_le_bytes()); // flags as sent by VMS
    Ok(b)
}

/// 439: client registration sent by VMS straight after login (324 bytes:
/// own length, then a NUL-padded client name). No reply is sent.
pub fn client_info_payload(name: &str) -> Vec<u8> {
    let mut b = vec![0u8; 324];
    b[0..4].copy_from_slice(&324u32.to_le_bytes());
    let n = name.as_bytes();
    let len = n.len().min(31);
    b[4..4 + len].copy_from_slice(&n[..len]);
    b
}

/// Offset of the session key in the 1232-byte login reply (observed).
pub const LOGIN_REPLY_SESSION_KEY_OFFSET: usize = 160;

pub fn session_key(login_reply: &[u8]) -> Result<u32> {
    let o = LOGIN_REPLY_SESSION_KEY_OFFSET;
    match login_reply.get(o..o + 4) {
        Some(b) => Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        None => proto(format!(
            "login reply too short ({} bytes)",
            login_reply.len()
        )),
    }
}

/// Printable firmware-like strings found in the login reply (identity report).
pub fn login_reply_strings(reply: &[u8]) -> Vec<String> {
    reply
        .split(|&c| !(c.is_ascii_graphic() || c == b' '))
        .filter(|s| s.len() >= 4)
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}

fn query_payload(first: u32, start: DvrTime, end: DvrTime) -> Vec<u8> {
    let mut b = vec![0u8; 152];
    b[0..4].copy_from_slice(&first.to_le_bytes());
    b[4..12].copy_from_slice(&start.encode());
    b[12..20].copy_from_slice(&end.encode());
    b[20..24].copy_from_slice(&ALL_TYPES.to_le_bytes());
    b
}

/// 111/102: which days have recordings. `channel_mask` bit 0 = CH1.
pub fn calendar_payload(channel_mask: u32, start: DvrTime, end: DvrTime) -> Vec<u8> {
    query_payload(channel_mask, start, end)
}

/// 112/101: recordings on one channel (0-based index) in a range.
pub fn search_payload(channel_index: u32, start: DvrTime, end: DvrTime) -> Vec<u8> {
    let mut b = query_payload(channel_index, start, end);
    b[128..132].copy_from_slice(&ALL_TYPES.to_le_bytes());
    b
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarDay {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub flags: u32,
}

pub fn parse_calendar(p: &[u8]) -> Result<Vec<CalendarDay>> {
    let mut out = Vec::new();
    for e in p.chunks(12) {
        if e.len() != 12 || u32::from_le_bytes([e[0], e[1], e[2], e[3]]) != 12 {
            return proto("malformed calendar entry");
        }
        out.push(CalendarDay {
            year: u16::from_le_bytes([e[4], e[5]]),
            month: e[6],
            day: e[7],
            flags: u32::from_le_bytes([e[8], e[9], e[10], e[11]]),
        });
    }
    Ok(out)
}

pub const RECORD_LEN: usize = 48;

/// One search result. `raw` is kept verbatim because download echoes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordEntry {
    pub start: DvrTime,
    pub end: DvrTime,
    pub type_bytes: [u8; 4],
    pub size: u32,
    pub raw: [u8; RECORD_LEN],
}

impl RecordEntry {
    /// Stable composite id until a better one is proven: locator bytes 28..34.
    pub fn locator(&self) -> String {
        self.raw[28..34]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }
}

pub fn parse_search(p: &[u8]) -> Result<Vec<RecordEntry>> {
    let mut out = Vec::new();
    for e in p.chunks(RECORD_LEN) {
        if e.len() != RECORD_LEN
            || u32::from_le_bytes([e[0], e[1], e[2], e[3]]) as usize != RECORD_LEN
        {
            return proto("malformed search record");
        }
        let mut raw = [0u8; RECORD_LEN];
        raw.copy_from_slice(e);
        out.push(RecordEntry {
            start: DvrTime::decode(&e[4..12])?,
            end: DvrTime::decode(&e[12..20])?,
            type_bytes: [e[20], e[21], e[22], e[23]],
            size: u32::from_le_bytes([e[24], e[25], e[26], e[27]]),
            raw,
        });
    }
    Ok(out)
}

/// 131: download one record (100 bytes). `context` fills bytes 76..84, where
/// VMS sent an unexplained 64-bit value (possibly a client pointer).
pub fn download_payload(session_key: u32, rec: &RecordEntry, context: u64) -> Vec<u8> {
    let mut b = vec![0u8; 100];
    let words = [0x18u32, session_key, 0, 0x100, 0, 0, 0x4c];
    for (i, w) in words.iter().enumerate() {
        b[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
    }
    // The record minus its leading length word (44 bytes), then 4 zero bytes.
    b[28..72].copy_from_slice(&rec.raw[4..]);
    b[76..84].copy_from_slice(&context.to_le_bytes());
    b[84..88].copy_from_slice(&0x1cu32.to_le_bytes());
    b
}

/// 71: live stream request (12 bytes).
pub fn live_payload(channel_index: u32, stream: u32, session_key: u32) -> Vec<u8> {
    let mut b = Vec::with_capacity(12);
    b.extend(channel_index.to_le_bytes());
    b.extend(stream.to_le_bytes());
    b.extend(session_key.to_le_bytes());
    b
}

/// 121: replay one channel from `start` (84 bytes).
pub fn replay_payload(
    session_key: u32,
    channel_index: u32,
    start: DvrTime,
    end: DvrTime,
) -> Vec<u8> {
    let mut b = vec![0u8; 84];
    b[0..4].copy_from_slice(&session_key.to_le_bytes());
    b[4..8].copy_from_slice(&channel_index.to_le_bytes());
    b[8..12].copy_from_slice(&ALL_TYPES.to_le_bytes());
    b[12..20].copy_from_slice(&start.encode());
    b[20..28].copy_from_slice(&end.encode());
    b[68..72].copy_from_slice(&ALL_TYPES.to_le_bytes());
    b
}

pub fn login_ack_meaning(ack: u16) -> &'static str {
    match ack {
        0 => "success",
        1 => "login failed",
        2 => "message type not supported",
        3 => "an administrator is already logged in",
        10 => "this user is already logged in",
        11 => "username does not exist",
        12 => "password is incorrect",
        13 => "rejected by IP filter",
        14 => "account disabled",
        15 => "password must be changed",
        17 => "login protocol version not supported",
        18 => "IP address forbidden",
        19 => "rejected by MAC filter",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(h: u8, m: u8, s: u8) -> DvrTime {
        DvrTime::new(2026, 1, 2, h, m, s)
    }

    /// Synthetic record matching the documented 48-byte layout.
    pub(crate) fn synthetic_record(start: DvrTime, end: DvrTime, size: u32) -> Vec<u8> {
        let mut e = vec![0u8; RECORD_LEN];
        e[0..4].copy_from_slice(&48u32.to_le_bytes());
        e[4..12].copy_from_slice(&start.encode());
        e[12..20].copy_from_slice(&end.encode());
        e[23] = 1;
        e[24..28].copy_from_slice(&size.to_le_bytes());
        e[28..34].copy_from_slice(&[0x10, 0x20, 0x03, 0x00, 0x07, 0x00]);
        e
    }

    #[test]
    fn dvrtime_roundtrip_and_validation() {
        let x = DvrTime::new(2026, 12, 31, 23, 59, 59);
        assert_eq!(DvrTime::decode(&x.encode()).expect("decode"), x);
        assert_eq!(&x.encode()[..4], &[0xea, 0x07, 12, 31]);
        assert!(DvrTime::decode(&[0xea, 0x07, 13, 1, 0, 0, 0, 0]).is_err());
        assert!(DvrTime::decode(&[0; 4]).is_err());
    }

    #[test]
    fn query_layouts() {
        let c = calendar_payload(1, t(0, 0, 0), t(23, 59, 59));
        assert_eq!(c.len(), 152);
        assert_eq!(&c[0..4], &[1, 0, 0, 0]);
        assert_eq!(&c[20..24], &[0xff; 4]);
        assert!(c[24..].iter().all(|&b| b == 0));
        let s = search_payload(0, t(0, 0, 0), t(23, 59, 59));
        assert_eq!(&s[128..132], &[0xff; 4]);
    }

    #[test]
    fn parse_search_records() {
        let mut p = synthetic_record(t(10, 0, 0), t(10, 0, 40), 30_000_000);
        p.extend(synthetic_record(t(11, 0, 0), t(11, 0, 39), 29_000_000));
        let r = parse_search(&p).expect("parse");
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].start, t(10, 0, 0));
        assert_eq!(r[1].size, 29_000_000);
        assert_eq!(r[0].locator(), "102003000700");
        // malformed: bad length marker, truncated, invalid time
        let mut bad = p.clone();
        bad[0] = 47;
        assert!(parse_search(&bad).is_err());
        assert!(parse_search(&p[..50]).is_err());
        let mut badt = synthetic_record(t(10, 0, 0), t(10, 0, 40), 1);
        badt[6] = 0;
        assert!(parse_search(&badt).is_err());
    }

    #[test]
    fn parse_calendar_days() {
        let mut p = Vec::new();
        for d in [14u8, 15] {
            p.extend(12u32.to_le_bytes());
            p.extend(2026u16.to_le_bytes());
            p.extend([12, d]);
            p.extend(0u32.to_le_bytes());
        }
        let days = parse_calendar(&p).expect("parse");
        assert_eq!(days.iter().map(|d| d.day).collect::<Vec<_>>(), vec![14, 15]);
        assert!(parse_calendar(&p[..13]).is_err());
    }

    #[test]
    fn download_embeds_record_verbatim() {
        let raw = synthetic_record(t(10, 0, 0), t(10, 0, 40), 123);
        let rec = parse_search(&raw).expect("parse").remove(0);
        let d = download_payload(0x12, &rec, 0);
        assert_eq!(d.len(), 100);
        assert_eq!(&d[4..8], &[0x12, 0, 0, 0]);
        assert_eq!(&d[24..28], &[0x4c, 0, 0, 0]);
        assert_eq!(&d[28..72], &raw[4..]);
        assert_eq!(&d[72..76], &[0; 4]);
    }

    #[test]
    fn replay_layout() {
        let r = replay_payload(0x12, 0, t(9, 18, 45), t(23, 59, 59));
        assert_eq!(r.len(), 84);
        assert_eq!(&r[8..12], &[0xff; 4]);
        assert_eq!(&r[68..72], &[0xff; 4]);
        assert!(r[28..68].iter().all(|&b| b == 0));
    }

    #[test]
    fn login_payload_layout_and_limits() {
        let b = login_payload("admin", "pw").expect("login");
        assert_eq!(b.len(), 80);
        assert_eq!(&b[..5], b"admin");
        assert_eq!(&b[36..38], b"pw");
        assert_eq!(&b[76..80], &[5, 0, 0, 0]);
        assert!(login_payload("", "x").is_err());
        assert!(login_payload("a", &"x".repeat(36)).is_err());
    }

    #[test]
    fn session_key_offset() {
        let mut r = vec![0u8; 1232];
        r[160..164].copy_from_slice(&0x12u32.to_le_bytes());
        assert_eq!(session_key(&r).expect("key"), 0x12);
        assert!(session_key(&[0; 100]).is_err());
    }
}
