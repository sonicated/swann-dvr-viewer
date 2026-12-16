//! 16-byte message header and message I/O (see archive.md "Framing").

use std::io::{Read, Write};

use crate::{proto, ysf, Result};

pub const HEADER_LEN: usize = 16;
/// Upper bound for any control-message payload we accept.
pub const MAX_PAYLOAD: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    /// 0 = plain, 2 = ysf-obfuscated header tail and payload.
    pub version: u8,
    pub extension_words: u8,
    pub ack: u16,
    pub msg_type: u16,
    pub subtype: u16,
    pub payload_len: u32,
    pub seq: u32,
}

impl Header {
    pub fn request(msg_type: u16, subtype: u16, payload_len: usize, seq: u32) -> Result<Self> {
        let payload_len = u32::try_from(payload_len)
            .map_err(|_| crate::Error::Protocol("payload too large".into()))?;
        Ok(Self {
            version: 2,
            extension_words: 0,
            ack: 0,
            msg_type,
            subtype,
            payload_len,
            seq,
        })
    }

    fn plain_bytes(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[0] = (self.version & 3) | (self.extension_words << 2);
        b[2..4].copy_from_slice(&self.ack.to_le_bytes());
        b[4..6].copy_from_slice(&self.msg_type.to_le_bytes());
        b[6..8].copy_from_slice(&self.subtype.to_le_bytes());
        b[8..12].copy_from_slice(&self.payload_len.to_le_bytes());
        b[12..16].copy_from_slice(&self.seq.to_le_bytes());
        b
    }

    pub fn decode(raw: &[u8; HEADER_LEN]) -> Result<Self> {
        let version = raw[0] & 3;
        let b: Vec<u8> = match version {
            0 => raw.to_vec(),
            2 => {
                let mut v = raw[..2].to_vec();
                v.extend(ysf::decrypt(&raw[2..])?);
                v
            }
            v => return proto(format!("unsupported header version {v}")),
        };
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Ok(Self {
            version,
            extension_words: b[0] >> 2,
            ack: u16_at(2),
            msg_type: u16_at(4),
            subtype: u16_at(6),
            payload_len: u32_at(8),
            seq: u32_at(12),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub header: Header,
    /// De-obfuscated payload (extension words are skipped).
    pub payload: Vec<u8>,
}

/// Encode a version-2 request (header tail and payload obfuscated separately).
pub fn encode_request(msg_type: u16, subtype: u16, seq: u32, payload: &[u8]) -> Result<Vec<u8>> {
    let h = Header::request(msg_type, subtype, payload.len(), seq)?;
    let plain = h.plain_bytes();
    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&plain[..2]);
    out.extend(ysf::encrypt(&plain[2..])?);
    out.extend(ysf::encrypt(payload)?);
    Ok(out)
}

pub fn write_request<W: Write>(
    w: &mut W,
    msg_type: u16,
    subtype: u16,
    seq: u32,
    payload: &[u8],
) -> Result<()> {
    w.write_all(&encode_request(msg_type, subtype, seq, payload)?)?;
    w.flush()?;
    Ok(())
}

pub fn read_header<R: Read>(r: &mut R) -> Result<Header> {
    let mut raw = [0u8; HEADER_LEN];
    r.read_exact(&mut raw)?;
    Header::decode(&raw)
}

pub fn read_message<R: Read>(r: &mut R) -> Result<Message> {
    let header = read_header(r)?;
    let ext = usize::from(header.extension_words) * 4;
    let len = header.payload_len as usize;
    if len > MAX_PAYLOAD {
        return proto(format!("payload of {len} bytes exceeds {MAX_PAYLOAD}"));
    }
    let mut skip = vec![0u8; ext];
    r.read_exact(&mut skip)?;
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    if header.version == 2 {
        payload = ysf::decrypt(&payload)?;
    }
    Ok(Message { header, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_roundtrip() {
        let payload: Vec<u8> = (0..84u8).collect();
        let wire = encode_request(121, 0, 60, &payload).expect("encode");
        assert_eq!(&wire[..2], &[2, 0], "first two bytes are plain");
        let m = read_message(&mut wire.as_slice()).expect("decode");
        assert_eq!(m.header.msg_type, 121);
        assert_eq!(m.header.seq, 60);
        assert_eq!(m.payload, payload);
    }

    #[test]
    fn plain_version0_reply() {
        let mut wire = vec![0u8, 0, 0, 0, 111, 0, 102, 0, 4, 0, 0, 0, 15, 0, 0, 0];
        wire.extend([1, 2, 3, 4]);
        let m = read_message(&mut wire.as_slice()).expect("decode");
        assert_eq!(
            (m.header.version, m.header.msg_type, m.header.subtype),
            (0, 111, 102)
        );
        assert_eq!(m.payload, vec![1, 2, 3, 4]);
    }

    #[test]
    fn rejects_oversized_and_truncated() {
        let mut big = vec![0u8, 0, 0, 0, 1, 0, 0, 0];
        big.extend(u32::MAX.to_le_bytes());
        big.extend([0; 4]);
        assert!(read_message(&mut big.as_slice()).is_err());
        let wire = encode_request(1, 0, 1, &[1, 2, 3]).expect("enc");
        assert!(read_message(&mut &wire[..wire.len() - 1]).is_err());
        assert!(read_message(&mut &wire[..5]).is_err());
    }

    #[test]
    fn rejects_unknown_version() {
        let raw = [1u8; HEADER_LEN];
        assert!(Header::decode(&raw).is_err());
    }
}
