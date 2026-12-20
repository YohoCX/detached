use crate::error::{Error, Result};

const STD_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const URL_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn encode(bytes: &[u8]) -> String {
    encode_with(bytes, STD_TABLE, true)
}

pub fn encode_url_no_pad(bytes: &[u8]) -> String {
    encode_with(bytes, URL_TABLE, false)
}

fn encode_with(bytes: &[u8], table: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let (chunks, rest) = bytes.as_chunks::<3>();
    for chunk in chunks {
        let n = u32::from_be_bytes([0, chunk[0], chunk[1], chunk[2]]);
        out.push(table[((n >> 18) & 0x3f) as usize] as char);
        out.push(table[((n >> 12) & 0x3f) as usize] as char);
        out.push(table[((n >> 6) & 0x3f) as usize] as char);
        out.push(table[(n & 0x3f) as usize] as char);
    }
    match rest {
        [a] => {
            let n = u32::from(*a);
            out.push(table[(n >> 2) as usize] as char);
            out.push(table[((n & 0x03) << 4) as usize] as char);
            if pad {
                out.push_str("==");
            }
        }
        [a, b] => {
            let n = (u32::from(*a) << 8) | u32::from(*b);
            out.push(table[(n >> 10) as usize] as char);
            out.push(table[((n >> 4) & 0x3f) as usize] as char);
            out.push(table[((n & 0x0f) << 2) as usize] as char);
            if pad {
                out.push('=');
            }
        }
        _ => {}
    }
    out
}

fn value(byte: u8, c62: u8, c63: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b if b == c62 => Some(62),
        b if b == c63 => Some(63),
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
    for (i, &[c0, c1, c2, c3]) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let a = value(c0, b'+', b'/').ok_or_else(err)?;
        let b = value(c1, b'+', b'/').ok_or_else(err)?;
        if i == last && c2 == b'=' && c3 == b'=' {
            if b & 0x0f != 0 {
                return Err(err());
            }
            out.push((a << 2) | (b >> 4));
        } else if i == last && c3 == b'=' {
            let c = value(c2, b'+', b'/').ok_or_else(err)?;
            if c & 0x03 != 0 {
                return Err(err());
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let c = value(c2, b'+', b'/').ok_or_else(err)?;
            let d = value(c3, b'+', b'/').ok_or_else(err)?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

pub fn decode_url_no_pad(input: impl AsRef<[u8]>) -> Result<Vec<u8>> {
    let bytes = input.as_ref();
    let err = || Error::Other("Invalid base64".into());
    if bytes.len() % 4 == 1 {
        return Err(err());
    }
    let (chunks, rem) = bytes.as_chunks::<4>();
    let mut out = Vec::with_capacity(chunks.len() * 3 + rem.len().saturating_sub(1));
    for &[c0, c1, c2, c3] in chunks {
        let a = value(c0, b'-', b'_').ok_or_else(err)?;
        let b = value(c1, b'-', b'_').ok_or_else(err)?;
        let c = value(c2, b'-', b'_').ok_or_else(err)?;
        let d = value(c3, b'-', b'_').ok_or_else(err)?;
        out.push((a << 2) | (b >> 4));
        out.push((b << 4) | (c >> 2));
        out.push((c << 6) | d);
    }
    match rem {
        [] => {}
        [c0, c1] => {
            let a = value(*c0, b'-', b'_').ok_or_else(err)?;
            let b = value(*c1, b'-', b'_').ok_or_else(err)?;
            if b & 0x0f != 0 {
                return Err(err());
            }
            out.push((a << 2) | (b >> 4));
        }
        [c0, c1, c2] => {
            let a = value(*c0, b'-', b'_').ok_or_else(err)?;
            let b = value(*c1, b'-', b'_').ok_or_else(err)?;
            let c = value(*c2, b'-', b'_').ok_or_else(err)?;
            if c & 0x03 != 0 {
                return Err(err());
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        }
        _ => return Err(err()),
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
            let url = encode_url_no_pad(slice);
            assert!(!url.contains(['+', '/', '=']), "{url}");
            assert_eq!(decode_url_no_pad(&url).unwrap(), slice);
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

    #[test]
    fn url_no_pad_matches_vectors_and_rejects_bad_inputs() {
        let cases: &[(&[u8], &str)] = &[
            (b"", ""),
            (b"f", "Zg"),
            (b"fo", "Zm8"),
            (b"foo", "Zm9v"),
            (b"foob", "Zm9vYg"),
            (b"fooba", "Zm9vYmE"),
            (b"foobar", "Zm9vYmFy"),
            (&[0xfb, 0xff, 0xfe], "-__-"),
        ];
        for &(raw, encoded) in cases {
            assert_eq!(encode_url_no_pad(raw), encoded);
            assert_eq!(decode_url_no_pad(encoded).unwrap(), raw);
        }
        for bad in ["A", "AB", "AAB", "Zm9v=", "+/8", "A$", "Zm9\n"] {
            assert!(decode_url_no_pad(bad).is_err(), "{bad} should fail");
        }
    }
}
