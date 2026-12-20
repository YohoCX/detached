use crate::error::{Error, Result};

const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let mut chunks = bytes.chunks_exact(3);
    for chunk in &mut chunks {
        let n = u32::from_be_bytes([0, chunk[0], chunk[1], chunk[2]]);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match chunks.remainder() {
        [a] => {
            let n = u32::from(*a);
            out.push(TABLE[(n >> 2) as usize] as char);
            out.push(TABLE[((n & 0x03) << 4) as usize] as char);
            out.push_str("==");
        }
        [a, b] => {
            let n = (u32::from(*a) << 8) | u32::from(*b);
            out.push(TABLE[(n >> 10) as usize] as char);
            out.push(TABLE[((n >> 4) & 0x3f) as usize] as char);
            out.push(TABLE[((n & 0x0f) << 2) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn decode(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    let bytes = input.as_ref();
    let err = || Error::Other("Invalid base64".into());
    if !bytes.len().is_multiple_of(4) {
        return Err(err());
    }
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let last = bytes.len() / 4 - 1;
    for (i, chunk) in bytes.chunks_exact(4).enumerate() {
        let [c0, c1, c2, c3] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        let a = value(c0).ok_or_else(err)?;
        let b = value(c1).ok_or_else(err)?;
        if i == last && c2 == b'=' && c3 == b'=' {
            if b & 0x0f != 0 {
                return Err(err());
            }
            out.push((a << 2) | (b >> 4));
        } else if i == last && c3 == b'=' {
            let c = value(c2).ok_or_else(err)?;
            if c & 0x03 != 0 {
                return Err(err());
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = value(c2).ok_or_else(err)?;
            let d = value(c3).ok_or_else(err)?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_rfc4648_test_vectors() {
        let cases: &[(&[u8], &str)] = &[
            (b"", ""),
            (b"f", "Zg=="),
            (b"fo", "Zm8="),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg=="),
            (b"fooba", "Zm9vYmE="),
            (b"foobar", "Zm9vYmFy"),
            (&[0, 127, 255], "AH//"),
        ];
        for &(raw, encoded) in cases {
            assert_eq!(encode(raw), encoded);
            assert_eq!(decode(encoded).unwrap(), raw);
        }
    }

    #[test]
    fn round_trips_all_byte_values() {
        let all: Vec<u8> = (0..=255).collect();
        for len in [0, 1, 2, 3, 4, 31, 32, 33, 255, 256] {
            let slice = &all[..len];
            assert_eq!(decode(encode(slice)).unwrap(), slice);
        }
    }

    #[test]
    fn rejects_invalid_length_characters_and_non_canonical_padding() {
        for bad in [
            "A", "AA", "AAA", "====", "A===", "AA=A", "AA==AAAA", "Zh==", "Zm9=", "Zm9!", "Zm9-",
            "Zm9\n",
        ] {
            assert!(decode(bad).is_err(), "{bad} should fail");
        }
    }
}
