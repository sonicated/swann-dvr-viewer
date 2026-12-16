//! Keyless, length-dependent bit permutation used by RaySharp "version 2"
//! messages (as documented by pyswann). It is obfuscation, **not** encryption.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Largest buffer we will permute (bounds the O(n²) order computation).
pub const MAX_LEN: usize = 64 * 1024;

fn order(bits: usize) -> std::sync::Arc<Vec<u32>> {
    static CACHE: OnceLock<Mutex<HashMap<usize, std::sync::Arc<Vec<u32>>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(o) = cache.lock().ok().and_then(|c| c.get(&bits).cloned()) {
        return o;
    }
    let mut remaining: Vec<u32> = (0..bits as u32).collect();
    let mut out = Vec::with_capacity(bits);
    let mut cursor = 1 % bits;
    while !remaining.is_empty() {
        let len = remaining.len();
        let step = 2 % len;
        let selected = (cursor + step + 1) % len;
        let mut predecessor = (cursor + step) % len;
        out.push(remaining.remove(selected));
        if !remaining.is_empty() {
            if selected < predecessor {
                predecessor -= 1;
            }
            cursor = predecessor % remaining.len();
        }
    }
    let arc = std::sync::Arc::new(out);
    if let Ok(mut c) = cache.lock() {
        c.insert(bits, arc.clone());
    }
    arc
}

fn bit(data: &[u8], i: usize) -> u8 {
    (data[i / 8] >> (7 - i % 8)) & 1
}

fn check(data: &[u8]) -> crate::Result<()> {
    if data.len() > MAX_LEN {
        return crate::proto(format!(
            "ysf buffer of {} bytes exceeds {MAX_LEN}",
            data.len()
        ));
    }
    Ok(())
}

pub fn encrypt(data: &[u8]) -> crate::Result<Vec<u8>> {
    check(data)?;
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let o = order(data.len() * 8);
    let mut out = vec![0u8; data.len()];
    for (dst, &src) in o.iter().enumerate() {
        out[dst / 8] |= bit(data, src as usize) << (7 - dst % 8);
    }
    Ok(out)
}

pub fn decrypt(data: &[u8]) -> crate::Result<Vec<u8>> {
    check(data)?;
    if data.is_empty() {
        return Ok(Vec::new());
    }
    let o = order(data.len() * 8);
    let mut out = vec![0u8; data.len()];
    for (enc, &src) in o.iter().enumerate() {
        out[src as usize / 8] |= bit(data, enc) << (7 - src as usize % 8);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex"))
            .collect()
    }

    // Vectors produced by the reference (pyswann-equivalent) implementation.
    const VECTORS: &[(&str, &str)] = &[
        ("000102030405060708090a0b0c0d", "025010c29010a10408300080133a"),
        ("0000000000000000000000000001", "0000000000000004000000000000"),
        ("a5a5a5", "7898ce"),
        (
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f404142434445464748494a4b4c4d4e4f",
            "025010c292c4045686d490623260a0f2267434e6b6c1015383d19010a1068c48055c3872316c1c2a9494e992e4080a6963e2803894ee1917c33246c05d3ff80b09844dea00122c3110005b8948461131",
        ),
    ];

    #[test]
    fn matches_reference_vectors() {
        for (plain, enc) in VECTORS {
            assert_eq!(encrypt(&hex(plain)).expect("enc"), hex(enc));
            assert_eq!(decrypt(&hex(enc)).expect("dec"), hex(plain));
        }
    }

    #[test]
    fn roundtrip_various_lengths() {
        for n in [1usize, 2, 14, 84, 152, 1232] {
            let d: Vec<u8> = (0..n).map(|i| (i * 37 + 11) as u8).collect();
            assert_eq!(decrypt(&encrypt(&d).expect("e")).expect("d"), d);
        }
    }

    #[test]
    fn rejects_oversized() {
        assert!(encrypt(&vec![0; MAX_LEN + 1]).is_err());
    }
}
