//! Capped line-delimited JSON reader for agent rollout and transcript logs.

use std::io::{BufRead, Read};

use serde_json::Value;

use crate::error::{Error, Result};

const MAX_RECORD: u64 = 8 * 1024 * 1024;

/// Streams parsed JSON values from `reader`, skipping malformed lines and capping each line at 8 MiB.
pub fn records(mut reader: impl BufRead) -> impl Iterator<Item = Result<Value>> {
    let mut line = Vec::new();
    let mut done = false;
    std::iter::from_fn(move || {
        while !done {
            line.clear();
            match reader
                .by_ref()
                .take(MAX_RECORD + 1)
                .read_until(b'\n', &mut line)
            {
                Ok(0) => done = true,
                Ok(n) if n as u64 > MAX_RECORD => {
                    done = true;
                    return Some(Err(Error::Other("Rollout record exceeds 8 MiB.".into())));
                }
                Ok(_) => {
                    if let Ok(row) = serde_json::from_slice(&line) {
                        return Some(Ok(row));
                    }
                }
                Err(error) => {
                    done = true;
                    return Some(Err(error.into()));
                }
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::json;

    use super::*;

    #[test]
    fn streams_valid_lines_skips_malformed_and_caps_oversized() {
        let input = b"{\"a\":1}\nnot json\n{\"b\":2}\n";
        let got: Vec<Value> = records(Cursor::new(input))
            .collect::<Result<Vec<_>>>()
            .unwrap();
        assert_eq!(got, vec![json!({"a": 1}), json!({"b": 2})]);

        let huge = vec![b'x'; MAX_RECORD as usize + 2];
        let err = records(Cursor::new(huge)).next().unwrap().unwrap_err();
        assert!(err.to_string().contains("8 MiB"), "{err}");
    }
}
