//! Lossless conversion between operating-system bytes and Rust strings.
//!
//! The shell keeps every word as a `String`. Bytes that are not valid UTF-8 are carried as the
//! private-use characters U+F780..U+F7FF (one per byte) so that file names, environment values
//! and command output survive a round trip unchanged.

use std::ffi::{CString, OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

const BASE: u32 = 0xF700;

/// True for the characters that stand for a single invalid byte.
pub fn is_raw(c: char) -> bool {
    (0xF780..=0xF7FF).contains(&(c as u32))
}

/// The byte a raw character stands for.
pub fn raw_byte(c: char) -> u8 {
    (c as u32 - BASE) as u8
}

pub fn decode(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => decode_lossless(b),
    }
}

pub fn decode_vec(v: Vec<u8>) -> String {
    match String::from_utf8(v) {
        Ok(s) => s,
        Err(e) => decode_lossless(e.as_bytes()),
    }
}

fn decode_lossless(mut b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len());
    while !b.is_empty() {
        match std::str::from_utf8(b) {
            Ok(s) => {
                out.push_str(s);
                break;
            }
            Err(e) => {
                let (good, rest) = b.split_at(e.valid_up_to());
                out.push_str(std::str::from_utf8(good).unwrap_or(""));
                let bad = e.error_len().unwrap_or(rest.len()).max(1);
                for &x in &rest[..bad] {
                    out.push(char::from_u32(BASE + x as u32).unwrap_or('?'));
                }
                b = &rest[bad..];
            }
        }
    }
    out
}

pub fn encode(s: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(s.len());
    encode_into(&mut v, s);
    v
}

pub fn encode_into(out: &mut Vec<u8>, s: &str) {
    // raw characters are encoded as EF 9E xx / EF 9F xx, so a string without 0xEF has none
    if !s.as_bytes().contains(&0xEF) || !s.chars().any(is_raw) {
        out.extend_from_slice(s.as_bytes());
        return;
    }
    for c in s.chars() {
        if is_raw(c) {
            out.push(raw_byte(c));
        } else {
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    }
}

/// A C string for `s`; NUL characters cannot be represented and are dropped.
pub fn cstring(s: &str) -> CString {
    let mut v = encode(s);
    v.retain(|&b| b != 0);
    CString::new(v).unwrap_or_default()
}

pub fn path(s: &str) -> PathBuf {
    PathBuf::from(OsString::from_vec(encode(s)))
}

pub fn os_to_string(s: &OsStr) -> String {
    decode(s.as_bytes())
}

pub fn path_to_string(p: &Path) -> String {
    decode(p.as_os_str().as_bytes())
}

/// Number of bytes `s` occupies on the wire.
pub fn byte_len(s: &str) -> usize {
    if s.as_bytes().contains(&0xEF) {
        s.chars()
            .map(|c| if is_raw(c) { 1 } else { c.len_utf8() })
            .sum()
    } else {
        s.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_invalid_utf8() {
        let raw = [b'a', 0xff, 0xc3, 0x28, b'z', 0xe2, 0x82];
        let s = decode(&raw);
        assert_eq!(encode(&s), raw);
        assert_eq!(byte_len(&s), raw.len());
    }

    #[test]
    fn valid_utf8_is_untouched() {
        assert_eq!(decode("héllo ✓".as_bytes()), "héllo ✓");
        assert_eq!(encode("héllo ✓"), "héllo ✓".as_bytes());
    }
}
