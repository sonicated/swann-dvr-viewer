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
    use super::*;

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
