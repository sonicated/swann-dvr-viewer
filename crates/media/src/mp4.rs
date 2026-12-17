//! H.264 access units into an MP4 file, without re-encoding: SPS/PPS from
//! the first keyframe, samples timed by each unit's timestamp.

use std::io::{Seek, Write};
use std::time::Duration;

use bytes::Bytes;
use mp4::{AvcConfig, MediaConfig, Mp4Config, Mp4Sample, Mp4Writer, TrackConfig, TrackType};

use crate::h264::{nal_type, nal_units, NAL_PPS, NAL_SPS};
use crate::{AccessUnit, MediaError, OpenH264Decoder, VideoDecoder};

const TIMESCALE: u32 = 90_000;
/// Used for the last sample, or when timestamps are missing or repeat.
const FALLBACK_FPS: u32 = 12;
const NAL_AUD: u8 = 9;

fn err(e: impl std::fmt::Display) -> MediaError {
    MediaError::Source(format!("MP4: {e}"))
}

fn ticks(d: Duration) -> u64 {
    (d.as_micros() as u64).saturating_mul(u64::from(TIMESCALE)) / 1_000_000
}

struct Pending {
    avcc: Vec<u8>,
    sync: bool,
    pts: u64,
}

pub struct Mp4Sink<W: Write + Seek> {
    out: Option<W>,
    writer: Option<Mp4Writer<W>>,
    pending: Option<Pending>,
    last_duration: u32,
    /// Timestamp of the first written sample (MP4 time starts at zero).
    origin: Option<u64>,
    samples: u64,
}

impl<W: Write + Seek> Mp4Sink<W> {
    pub fn new(out: W) -> Self {
        Self {
            out: Some(out),
            writer: None,
            pending: None,
            last_duration: TIMESCALE / FALLBACK_FPS,
            origin: None,
            samples: 0,
        }
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    /// Add one access unit. Units before the first keyframe are skipped
    /// (they cannot be decoded).
    pub fn push(&mut self, unit: &AccessUnit) -> Result<(), MediaError> {
        if self.writer.is_none() {
            if !unit.keyframe {
                return Ok(());
            }
            self.start(unit)?;
        }
        let origin = *self.origin.get_or_insert(unit.pts.map_or(0, ticks));
        let pts = match unit.pts {
            Some(p) => ticks(p).saturating_sub(origin),
            None => self
                .pending
                .as_ref()
                .map_or(0, |p| p.pts + u64::from(self.last_duration)),
        };
        let avcc = to_avcc(&unit.data);
        if avcc.is_empty() {
            return Ok(());
        }
        if let Some(prev) = self.pending.take() {
            let d = pts.saturating_sub(prev.pts);
            let duration = u32::try_from(d)
                .ok()
                .filter(|&d| d > 0)
                .unwrap_or(self.last_duration);
            self.last_duration = duration;
            self.write(prev, duration)?;
        }
        self.pending = Some(Pending {
            avcc,
            sync: unit.keyframe,
            pts,
        });
        Ok(())
    }

    /// Write the last sample and the index; returns the output.
    pub fn finish(mut self) -> Result<W, MediaError> {
        if let Some(prev) = self.pending.take() {
            let d = self.last_duration;
            self.write(prev, d)?;
        }
        let mut writer = self
            .writer
            .take()
            .ok_or_else(|| MediaError::Source("no keyframe: nothing to write".into()))?;
        writer.write_end().map_err(err)?;
        Ok(writer.into_writer())
    }

    fn start(&mut self, key: &AccessUnit) -> Result<(), MediaError> {
        let nals = nal_units(&key.data);
        let find = |t| {
            nals.iter()
                .find(|n| nal_type(n) == Some(t))
                .map(|n| n.to_vec())
        };
        let (Some(sps), Some(pps)) = (find(NAL_SPS), find(NAL_PPS)) else {
            return Err(MediaError::Source(
                "the first keyframe has no SPS/PPS".into(),
            ));
        };
        let mut dec = OpenH264Decoder::new()?;
        let pic = dec
            .decode(key)?
            .ok_or_else(|| MediaError::Source("the first keyframe did not decode".into()))?;
        let out = self
            .out
            .take()
            .ok_or_else(|| MediaError::Source("MP4 already started".into()))?;
        let config = Mp4Config {
            major_brand: "isom".parse().map_err(err)?,
            minor_version: 512,
            compatible_brands: vec![
                "isom".parse().map_err(err)?,
                "iso2".parse().map_err(err)?,
                "avc1".parse().map_err(err)?,
                "mp41".parse().map_err(err)?,
            ],
            timescale: 1000,
        };
        let mut writer = Mp4Writer::write_start(out, &config).map_err(err)?;
        writer
            .add_track(&TrackConfig {
                track_type: TrackType::Video,
                timescale: TIMESCALE,
                language: "und".into(),
                media_conf: MediaConfig::AvcConfig(AvcConfig {
                    width: u16::try_from(pic.width).map_err(err)?,
                    height: u16::try_from(pic.height).map_err(err)?,
                    seq_param_set: sps,
                    pic_param_set: pps,
                }),
            })
            .map_err(err)?;
        self.writer = Some(writer);
        Ok(())
    }

    fn write(&mut self, s: Pending, duration: u32) -> Result<(), MediaError> {
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| MediaError::Source("MP4 not started".into()))?;
        writer
            .write_sample(
                1,
                &Mp4Sample {
                    start_time: s.pts,
                    duration,
                    rendering_offset: 0,
                    is_sync: s.sync,
                    bytes: Bytes::from(s.avcc),
                },
            )
            .map_err(err)?;
        self.samples += 1;
        Ok(())
    }
}

/// Annex-B to length-prefixed NAL units, dropping parameter sets (kept in
/// the track header) and access unit delimiters.
fn to_avcc(annexb: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(annexb.len() + 16);
    for nal in nal_units(annexb) {
        if matches!(nal_type(nal), Some(NAL_SPS | NAL_PPS | NAL_AUD)) {
            continue;
        }
        out.extend_from_slice(&(nal.len() as u32).to_be_bytes());
        out.extend_from_slice(nal);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::testing::stream;

    #[test]
    fn writes_a_playable_track_with_real_timing() {
        let step = Duration::from_millis(83); // about 12 fps
        let units = stream(30, 8, step);
        let mut sink = Mp4Sink::new(Cursor::new(Vec::new()));
        for u in &units {
            sink.push(u).expect("push");
        }
        assert_eq!(sink.samples(), 29, "the last sample is written by finish");
        let bytes = sink.finish().expect("finish").into_inner();

        let size = bytes.len() as u64;
        let r = mp4::Mp4Reader::read_header(Cursor::new(bytes), size).expect("read back");
        let track = r.tracks().get(&1).expect("video track");
        assert_eq!(track.sample_count(), 30);
        assert_eq!((track.width(), track.height()), (128, 64));
        let secs = track.duration().as_secs_f64();
        assert!((secs - 30.0 * 0.083).abs() < 0.05, "duration {secs}");
    }

    #[test]
    fn units_before_the_first_keyframe_are_skipped() {
        let units = stream(20, 8, Duration::from_millis(100));
        let mut sink = Mp4Sink::new(Cursor::new(Vec::new()));
        for u in &units[3..] {
            sink.push(u).expect("push");
        }
        let bytes = sink.finish().expect("finish").into_inner();
        let size = bytes.len() as u64;
        let r = mp4::Mp4Reader::read_header(Cursor::new(bytes), size).expect("read");
        assert_eq!(r.tracks()[&1].sample_count(), 12, "from keyframe 8 on");
    }

    #[test]
    fn nothing_decodable_is_an_error() {
        let sink = Mp4Sink::new(Cursor::new(Vec::new()));
        assert!(sink.finish().is_err());
    }

    #[test]
    fn avcc_drops_parameter_sets_and_prefixes_lengths() {
        let annexb = [
            0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2, 0, 0, 0, 1, 0x65, 7, 8,
        ];
        assert_eq!(to_avcc(&annexb), [0, 0, 0, 3, 0x65, 7, 8]);
    }
}
