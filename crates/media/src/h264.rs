//! Annex-B H.264 helpers.

pub const NAL_IDR: u8 = 5;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;

/// NAL unit payloads of an Annex-B buffer, without start codes or trailing
/// zero bytes.
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let end = starts.get(k + 1).map_or(data.len(), |&n| n - 3);
            let mut nal = &data[s..end];
            while let [rest @ .., 0] = nal {
                nal = rest;
            }
            nal
        })
        .filter(|n| !n.is_empty())
        .collect()
}

pub fn nal_type(nal: &[u8]) -> Option<u8> {
    nal.first().map(|b| b & 0x1f)
}

/// The buffer contains an IDR slice, i.e. decoding can start here.
pub fn is_keyframe(data: &[u8]) -> bool {
    nal_units(data).iter().any(|n| nal_type(n) == Some(NAL_IDR))
}

/// Reads exp-Golomb coded SPS fields from an RBSP.
struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Bits<'_> {
    fn bit(&mut self) -> Option<u32> {
        let byte = *self.data.get(self.pos / 8)?;
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        Some(u32::from(b))
    }

    fn bits(&mut self, n: u32) -> Option<u32> {
        (0..n).try_fold(0, |v, _| Some(v << 1 | self.bit()?))
    }

    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some((1u32 << zeros) - 1 + self.bits(zeros)?)
    }

    fn se(&mut self) -> Option<i32> {
        let v = self.ue()?;
        let magnitude = i32::try_from(v.div_ceil(2)).ok()?;
        Some(if v % 2 == 1 { magnitude } else { -magnitude })
    }
}

/// The displayed width and height an SPS NAL unit (without start code)
/// declares, after cropping; `None` if it is malformed or implausible.
pub fn sps_dimensions(sps: &[u8]) -> Option<(usize, usize)> {
    if nal_type(sps) != Some(NAL_SPS) {
        return None;
    }
    // RBSP: drop emulation prevention bytes (00 00 03 -> 00 00).
    let mut rbsp = Vec::with_capacity(sps.len());
    let mut zeros = 0;
    for &b in &sps[1..] {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        rbsp.push(b);
    }
    let mut r = Bits {
        data: &rbsp,
        pos: 0,
    };
    let profile = r.bits(8)?;
    r.bits(16)?; // constraint flags, level
    r.ue()?; // seq_parameter_set_id
    let mut chroma_format = 1;
    let mut separate_planes = false;
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format = r.ue()?;
        if chroma_format > 3 {
            return None;
        }
        if chroma_format == 3 {
            separate_planes = r.bit()? == 1;
        }
        r.ue()?; // bit_depth_luma_minus8
        r.ue()?; // bit_depth_chroma_minus8
        r.bit()?; // qpprime_y_zero_transform_bypass_flag
        if r.bit()? == 1 {
            let lists = if chroma_format == 3 { 12 } else { 8 };
            for i in 0..lists {
                if r.bit()? == 1 {
                    let size = if i < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..size {
                        if next != 0 {
                            next = (last + r.se()? + 256).rem_euclid(256);
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    }
    r.ue()?; // log2_max_frame_num_minus4
    match r.ue()? {
        0 => {
            r.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            r.bit()?;
            r.se()?;
            r.se()?;
            let cycle = r.ue()?;
            if cycle > 255 {
                return None;
            }
            for _ in 0..cycle {
                r.se()?;
            }
        }
        _ => {}
    }
    r.ue()?; // max_num_ref_frames
    r.bit()?; // gaps_in_frame_num_value_allowed_flag
    let width_mbs = r.ue()?.checked_add(1)?;
    let height_units = r.ue()?.checked_add(1)?;
    let frame_mbs_only = r.bit()?;
    if frame_mbs_only == 0 {
        r.bit()?; // mb_adaptive_frame_field_flag
    }
    r.bit()?; // direct_8x8_inference_flag
    let field_factor = 2 - frame_mbs_only;
    let mut width = width_mbs.checked_mul(16)?;
    let mut height = height_units.checked_mul(16 * field_factor)?;
    if r.bit()? == 1 {
        let (left, right, top, bottom) = (r.ue()?, r.ue()?, r.ue()?, r.ue()?);
        let (unit_x, unit_y) = if chroma_format == 0 || separate_planes {
            (1, field_factor)
        } else {
            let sub_width = if chroma_format == 3 { 1 } else { 2 };
            let sub_height = if chroma_format == 1 { 2 } else { 1 };
            (sub_width, sub_height * field_factor)
        };
        let crop_x = left.checked_add(right)?.checked_mul(unit_x)?;
        let crop_y = top.checked_add(bottom)?.checked_mul(unit_y)?;
        width = width.checked_sub(crop_x)?;
        height = height.checked_sub(crop_y)?;
    }
    let (w, h) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    (w > 0 && h > 0 && w.checked_mul(h)? <= crate::MAX_PIXELS).then_some((w, h))
}

const START: [u8; 4] = [0, 0, 0, 1];

/// Append `n` length-prefixed parameter sets (`u16` big-endian lengths) from
/// `avcc[*i..]` as Annex-B; `None` if the record is truncated.
fn param_sets(avcc: &[u8], i: &mut usize, n: usize, out: &mut Vec<u8>) -> Option<()> {
    for _ in 0..n {
        let len = usize::from(u16::from_be_bytes([*avcc.get(*i)?, *avcc.get(*i + 1)?]));
        let nal = avcc.get(*i + 2..*i + 2 + len)?;
        out.extend_from_slice(&START);
        out.extend_from_slice(nal);
        *i += 2 + len;
    }
    Some(())
}

/// SPS and PPS from an `avcC` decoder configuration record, as Annex-B.
/// A truncated record yields the parameter sets read before the cut.
pub fn avcc_config_to_annexb(avcc: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut i = 5;
    let Some(&nsps) = avcc.get(i) else {
        return out;
    };
    i += 1;
    if param_sets(avcc, &mut i, usize::from(nsps & 0x1f), &mut out).is_none() {
        return out;
    }
    let Some(&npps) = avcc.get(i) else {
        return out;
    };
    i += 1;
    let _ = param_sets(avcc, &mut i, usize::from(npps), &mut out);
    out
}

/// 4-byte length-prefixed (AVCC) NAL units appended to `out` as Annex-B;
/// returns how many. Stops at a truncated unit.
pub fn avcc_to_annexb(data: &[u8], out: &mut Vec<u8>) -> usize {
    let mut n = 0;
    let mut i = 0;
    while let Some(len) = data.get(i..i + 4) {
        let len = u32::from_be_bytes([len[0], len[1], len[2], len[3]]) as usize;
        let Some(nal) = i.checked_add(4 + len).and_then(|end| data.get(i + 4..end)) else {
            break;
        };
        out.extend_from_slice(&START);
        out.extend_from_slice(nal);
        i += 4 + len;
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn sps_of(units: &[crate::AccessUnit]) -> Vec<u8> {
        units
            .iter()
            .flat_map(|u| nal_units(&u.data))
            .find(|n| nal_type(n) == Some(NAL_SPS))
            .expect("an SPS")
            .to_vec()
    }

    #[test]
    fn sps_gives_the_cropped_picture_size() {
        use openh264::encoder::{Encoder, EncoderConfig};
        use openh264::formats::{RgbSliceU8, YUVBuffer};
        use openh264::OpenH264API;

        let units = crate::testing::stream(1, 1, Duration::ZERO);
        assert_eq!(
            sps_dimensions(&sps_of(&units)),
            Some((crate::testing::W, crate::testing::H))
        );
        // 100x50 is not a whole number of macroblocks: the SPS crops it.
        let (w, h) = (100, 50);
        let mut enc = Encoder::with_api_config(OpenH264API::from_source(), EncoderConfig::new())
            .expect("encoder");
        let rgb = vec![128u8; w * h * 3];
        let data = enc
            .encode(&YUVBuffer::from_rgb8_source(RgbSliceU8::new(&rgb, (w, h))))
            .expect("encode")
            .to_vec();
        let unit = crate::AccessUnit {
            data,
            keyframe: true,
            pts: None,
        };
        assert_eq!(sps_dimensions(&sps_of(&[unit])), Some((w, h)));
    }

    #[test]
    fn malformed_sps_is_rejected() {
        let units = crate::testing::stream(1, 1, Duration::ZERO);
        let sps = sps_of(&units);
        for n in 0..sps.len() - 1 {
            // Every truncation either fails or still gives a bounded size.
            if let Some((w, h)) = sps_dimensions(&sps[..n]) {
                assert!(w * h <= crate::MAX_PIXELS);
            }
        }
        assert_eq!(sps_dimensions(&[0x67]), None);
        assert_eq!(sps_dimensions(&[0x68, 0x42, 0, 0]), None, "a PPS");
        // Exp-Golomb fields with 32+ leading zeros are refused.
        assert_eq!(
            sps_dimensions(&[0x67, 0x42, 0, 0x1e, 0, 0, 0, 0, 0, 1]),
            None
        );
    }

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let data = [
            0, 0, 0, 1, 0x67, 1, 2, // SPS
            0, 0, 1, 0x68, 3, // PPS
            0, 0, 0, 1, 0x65, 4, 5, 0, 0, // IDR with trailing zeros
        ];
        let nals = nal_units(&data);
        assert_eq!(nals, vec![&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 4, 5]]);
        let types: Vec<_> = nals.iter().filter_map(|n| nal_type(n)).collect();
        assert_eq!(types, [NAL_SPS, NAL_PPS, NAL_IDR]);
        assert!(is_keyframe(&data));
    }

    #[test]
    fn delta_frames_and_garbage_are_not_keyframes() {
        assert!(!is_keyframe(&[0, 0, 0, 1, 0x41, 9, 9]));
        assert!(!is_keyframe(&[]));
        assert!(!is_keyframe(&[0, 0, 1]));
        assert!(!is_keyframe(&[0x65, 1, 2, 3]), "no start code");
    }

    #[test]
    fn avcc_record_and_units_convert_to_annexb() {
        // version, profile, compat, level, 0xff, 1 SPS, 1 PPS.
        let avcc = [1, 0x64, 0, 0x28, 0xff, 0xe1, 0, 2, 0x67, 7, 1, 0, 1, 0x68];
        assert_eq!(
            avcc_config_to_annexb(&avcc),
            [0, 0, 0, 1, 0x67, 7, 0, 0, 0, 1, 0x68]
        );
        let mut out = Vec::new();
        let units = [0, 0, 0, 2, 0x65, 9, 0, 0, 0, 1, 0x06];
        assert_eq!(avcc_to_annexb(&units, &mut out), 2);
        assert_eq!(out, [0, 0, 0, 1, 0x65, 9, 0, 0, 0, 1, 0x06]);
    }

    #[test]
    fn truncated_or_hostile_avcc_input_is_bounded() {
        assert!(avcc_config_to_annexb(&[1, 2, 3]).is_empty());
        // SPS count 1 but length 0xffff with no data.
        assert!(avcc_config_to_annexb(&[1, 0x64, 0, 0x28, 0xff, 0xe1, 0xff, 0xff]).is_empty());
        let mut out = Vec::new();
        assert_eq!(avcc_to_annexb(&[0xff, 0xff, 0xff, 0xff, 1, 2], &mut out), 0);
        assert_eq!(
            avcc_to_annexb(&[0, 0, 0, 1, 0x41, 0, 0], &mut out),
            1,
            "trailing bytes"
        );
    }
}
