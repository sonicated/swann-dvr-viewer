//! Media stream: chunked RSFm frames carrying H.264 (archive.md "Media frames").
//!
//! Chunk header (12 bytes, LE): `u16 flags, u16 chunk_count, u32 frame_no,
//! u16 chunk_index, u16 data_len`. A chunk with `data_len == 0` ends the
//! stream. Reassembled frame = 40-byte `RSFm` header + H.264 Annex-B payload.

use std::io::{ErrorKind, Read};

use crate::{proto, Result};

pub const CHUNK_HEADER_LEN: usize = 12;
pub const MAX_CHUNK_DATA: usize = 64 * 1024;
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
pub const RSFM_HEADER_LEN: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub frame_no: u32,
    /// ASCII frame type from the RSFm header: `b'I'` keyframe, `b'P'` delta.
    pub kind: u8,
    pub width: u16,
    pub height: u16,
    pub h264: Vec<u8>,
}

/// Parse a reassembled RSFm frame.
pub fn parse_frame(frame_no: u32, data: &[u8]) -> Result<Frame> {
    if data.len() < RSFM_HEADER_LEN || &data[..4] != b"RSFm" {
        return proto("frame does not start with RSFm");
    }
    let payload_len = u32::from_le_bytes([data[12], data[13], data[14], data[15]]) as usize;
    let end = RSFM_HEADER_LEN
        .checked_add(payload_len)
        .filter(|&e| e <= data.len());
    let Some(end) = end else {
        return proto(format!(
            "RSFm payload {payload_len} exceeds frame {}",
            data.len()
        ));
    };
    Ok(Frame {
        frame_no,
        kind: data[4],
        width: u16::from_le_bytes([data[32], data[33]]),
        height: u16::from_le_bytes([data[34], data[35]]),
        h264: data[RSFM_HEADER_LEN..end].to_vec(),
    })
}

/// Reads chunks and yields complete frames.
pub struct FrameReader<R> {
    inner: R,
    pending: Option<(u32, u16, Vec<u8>)>,
    pub ended: bool,
    pub bytes_read: u64,
    /// Frames abandoned because their chunks were incomplete.
    pub dropped_frames: u64,
}

impl<R: Read> FrameReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            pending: None,
            ended: false,
            bytes_read: 0,
            dropped_frames: 0,
        }
    }

    /// The underlying stream (to send control messages on the same connection).
    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    /// Next complete frame; `Ok(None)` at end-of-stream marker or clean EOF.
    pub fn next_frame(&mut self) -> Result<Option<Frame>> {
        loop {
            let mut h = [0u8; CHUNK_HEADER_LEN];
            match self.inner.read_exact(&mut h) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                    self.ended = false;
                    return Ok(None);
                }
                Err(e) => return Err(e.into()),
            }
            let count = u16::from_le_bytes([h[2], h[3]]);
            let frame_no = u32::from_le_bytes([h[4], h[5], h[6], h[7]]);
            let index = u16::from_le_bytes([h[8], h[9]]);
            let len = usize::from(u16::from_le_bytes([h[10], h[11]]));
            if len == 0 {
                self.ended = true;
                return Ok(None);
            }
            if len > MAX_CHUNK_DATA || count == 0 || index >= count {
                return proto(format!(
                    "bad chunk header count={count} index={index} len={len}"
                ));
            }
            let mut data = vec![0u8; len];
            self.inner.read_exact(&mut data)?;
            self.bytes_read = self
                .bytes_read
                .saturating_add((CHUNK_HEADER_LEN + len) as u64);
            let same = matches!(&self.pending, Some((f, c, _)) if *f == frame_no && *c == count);
            if !same {
                if self.pending.is_some() {
                    self.dropped_frames += 1;
                }
                self.pending = Some((frame_no, count, Vec::new()));
            }
            let Some((_, _, buf)) = &mut self.pending else {
                return proto("internal: no pending frame");
            };
            if buf.len() + len > MAX_FRAME {
                return proto("frame exceeds size limit");
            }
            buf.extend_from_slice(&data);
            if index + 1 == count {
                if let Some((f, _, data)) = self.pending.take() {
                    return parse_frame(f, &data).map(Some);
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Build a synthetic chunked stream for one frame.
    pub fn synthetic_frame(frame_no: u32, kind: u8, h264: &[u8], chunk: usize) -> Vec<u8> {
        let mut f = Vec::new();
        f.extend_from_slice(b"RSFm");
        f.extend([kind, 1, 0, 0]);
        f.extend(frame_no.to_le_bytes());
        f.extend((h264.len() as u32).to_le_bytes());
        f.extend([0u8; 16]);
        f.extend(2560u16.to_le_bytes());
        f.extend(1944u16.to_le_bytes());
        f.extend([0u8; 4]);
        f.extend_from_slice(h264);
        let parts: Vec<&[u8]> = f.chunks(chunk).collect();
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

    pub fn end_marker() -> Vec<u8> {
        vec![0, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    }

    #[test]
    fn reassembles_frames_and_stops_at_marker() {
        let nal: Vec<u8> = [0, 0, 0, 1, 0x67]
            .iter()
            .copied()
            .chain((0..3000).map(|i| i as u8))
            .collect();
        let mut s = synthetic_frame(7, b'I', &nal, 1400);
        s.extend(synthetic_frame(8, b'P', &[0, 0, 0, 1, 0x61, 9], 1400));
        s.extend(end_marker());
        let mut r = FrameReader::new(s.as_slice());
        let f1 = r.next_frame().expect("f1").expect("some");
        assert_eq!(
            (f1.frame_no, f1.kind, f1.width, f1.height),
            (7, b'I', 2560, 1944)
        );
        assert_eq!(f1.h264, nal);
        let f2 = r.next_frame().expect("f2").expect("some");
        assert_eq!(f2.kind, b'P');
        assert!(r.next_frame().expect("end").is_none());
        assert!(r.ended);
    }

    #[test]
    fn eof_without_marker_is_not_ended() {
        let s = synthetic_frame(1, b'I', &[0, 0, 0, 1, 0x65], 1400);
        let mut r = FrameReader::new(s.as_slice());
        assert!(r.next_frame().expect("f").is_some());
        assert!(r.next_frame().expect("eof").is_none());
        assert!(!r.ended);
    }

    #[test]
    fn rejects_bad_chunks_and_frames() {
        // index >= count
        let mut s = synthetic_frame(1, b'I', &[1, 2, 3], 1400);
        s[8] = 5;
        assert!(FrameReader::new(s.as_slice()).next_frame().is_err());
        // RSFm payload length larger than frame
        let mut s = synthetic_frame(1, b'I', &[1, 2, 3], 1400);
        s[12 + 12] = 0xff;
        assert!(FrameReader::new(s.as_slice()).next_frame().is_err());
        // truncated chunk data
        let s = synthetic_frame(1, b'I', &[1, 2, 3], 1400);
        assert!(FrameReader::new(&s[..s.len() - 1]).next_frame().is_err());
    }
}
