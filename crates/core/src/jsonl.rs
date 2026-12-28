//! Line-delimited JSON reader for agent rollout and transcript logs.

use std::io::{BufRead, Read};

use serde_json::Value;

use crate::error::Result;
use crate::proc::MAX_LINE;

/// Streams parsed JSON values from `reader`, passing over malformed lines and those longer than an agent may write.
pub fn records(mut reader: impl BufRead) -> impl Iterator<Item = Result<Value>> {
    let mut line = Vec::new();
    let mut done = false;
    std::iter::from_fn(move || {
        while !done {
            line.clear();
            let mut start = reader.by_ref().take(MAX_LINE as u64 + 1);
            let read = match start.read_until(b'\n', &mut line) {
                Ok(n) if n > MAX_LINE && !line.ends_with(b"\n") => {
                    line.clear();
                    reader.skip_until(b'\n')
                }
                read => read,
            };
            match read {
                Ok(0) => done = true,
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
    fn streams_valid_lines_and_skips_malformed() {
        let input = b"{\"a\":1}\nnot json\n{\"b\":2}\n";
        let got: Vec<Value> = records(Cursor::new(input))
            .collect::<Result<Vec<_>>>()
            .unwrap();
        assert_eq!(got, vec![json!({"a": 1}), json!({"b": 2})]);
    }

    #[test]
    fn a_line_too_long_is_passed_over() {
        let mut log = b"{\"a\":1}\n".to_vec();
        log.resize(log.len() + MAX_LINE + 1, b'x');
        log.extend(b"\n{\"b\":2}\n");
        let got: Vec<Value> = records(Cursor::new(log)).collect::<Result<_>>().unwrap();
        assert_eq!(got, [json!({"a": 1}), json!({"b": 2})]);
    }
}
