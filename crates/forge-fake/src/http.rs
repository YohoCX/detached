use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::TcpStream;

use serde_json::{Value, json};

pub(crate) struct Req {
    pub method: String,
    /// Not decoded, so `group%2Fapp` stays one segment.
    pub path: String,
    pub query: String,
    /// Names in lower case.
    pub headers: Vec<(String, String)>,
    /// `Null` when the request has none.
    pub body: Value,
}

impl Req {
    pub fn new(method: &str, target: &str, headers: Vec<(String, String)>, body: Value) -> Self {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let (method, path, query) = (method.into(), path.into(), query.into());
        Self {
            method,
            path,
            query,
            headers,
            body,
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn param(&self, name: &str) -> Option<String> {
        parse_query(&self.query)
            .find(|(k, _)| k == name)
            .map(|(_, v)| v)
    }
}

pub(crate) struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    /// Sent as JSON; an empty body when `None`.
    pub body: Option<Value>,
    /// Sent as text/plain instead of `body`.
    pub text: Option<Vec<u8>>,
}

impl Reply {
    pub fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            headers: vec![],
            body: Some(body),
            text: None,
        }
    }

    pub fn bytes(status: u16, content_type: &str, bytes: Vec<u8>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type", content_type.into())],
            body: None,
            text: Some(bytes),
        }
    }
}

pub(crate) fn decode(s: &str) -> String {
    String::from_utf8_lossy(&percent_decode(s.as_bytes())).into_owned()
}

fn percent_decode(bytes: &[u8]) -> Vec<u8> {
    let hex = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    };
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    out
}

fn parse_query(query: &str) -> impl Iterator<Item = (String, String)> + '_ {
    query.split('&').filter(|s| !s.is_empty()).map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (decode(&k.replace('+', " ")), decode(&v.replace('+', " ")))
    })
}

fn encode_form(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b' ' => out.push('+'),
            b'*' | b'-' | b'.' | b'0'..=b'9' | b'A'..=b'Z' | b'_' | b'a'..=b'z' => {
                out.push(b as char);
            }
            _ => {
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        }
    }
    out
}

/// The page of `items` that `req` asks for (`per_page`, default 20, and `page`), with GitLab's
/// `X-Next-Page` or GitHub's `Link`; `wrap` nests it as GitHub's `{total_count, <wrap>: [...]}`.
pub(crate) fn paged(origin: &str, req: &Req, items: Vec<Value>, wrap: Option<&str>) -> Reply {
    let num = |k, default| req.param(k).and_then(|v| v.parse().ok()).unwrap_or(default);
    let (per, page): (usize, usize) = (num("per_page", 20), num("page", 1));
    let (total, more) = (items.len(), page * per < items.len());
    let items: Vec<_> = items
        .into_iter()
        .skip(page.saturating_sub(1) * per)
        .take(per)
        .collect();
    let body = match wrap {
        Some(k) => json!({ "total_count": total, k: items }),
        None => json!(items),
    };
    let mut r = Reply::json(200, body);
    let next = more.then(|| (page + 1).to_string());
    if !req.path.starts_with("/ghe/") {
        r.headers.push(("X-Next-Page", next.unwrap_or_default()));
    } else if let Some(next) = next {
        let mut pairs: Vec<String> = parse_query(&req.query)
            .filter(|(k, _)| k != "page")
            .map(|(k, v)| format!("{}={}", encode_form(&k), encode_form(&v)))
            .collect();
        pairs.push(format!("page={next}"));
        let query = pairs.join("&");
        r.headers.push((
            "Link",
            format!("<{origin}{}?{query}>; rel=\"next\"", req.path),
        ));
    }
    r
}

/// One request per connection: the reply closes it.
pub(crate) fn read(conn: &TcpStream) -> io::Result<Req> {
    let mut r = BufReader::new(conn);
    let mut line = String::new();
    r.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err(io::Error::other("bad request line"));
    };
    let mut headers = vec![];
    loop {
        let mut h = String::new();
        if r.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let len = headers.iter().find(|(k, _)| k == "content-length");
    let mut raw = vec![0; len.and_then(|(_, v)| v.parse().ok()).unwrap_or(0)];
    r.read_exact(&mut raw)?;
    let body = match raw.is_empty() {
        true => Value::Null,
        false => serde_json::from_slice(&raw).map_err(io::Error::other)?,
    };
    Ok(Req::new(method, target, headers, body))
}

pub(crate) fn send(mut conn: &TcpStream, r: Reply) -> io::Result<()> {
    let (kind, body) = match (r.text, r.body) {
        (Some(text), _) => ("text/plain", text),
        (None, body) => (
            "application/json",
            body.map(|v| v.to_string().into_bytes()).unwrap_or_default(),
        ),
    };
    let has_ct = r
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    let mut head = format!("HTTP/1.1 {} \r\n", r.status);
    if !has_ct {
        head += &format!("Content-Type: {kind}\r\n");
    }
    head += &format!("Content-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in r.headers {
        head += &format!("{k}: {v}\r\n");
    }
    conn.write_all(format!("{head}\r\n").as_bytes())?;
    conn.write_all(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_paths_and_form_queries() {
        assert_eq!(decode("group%2Fapp+1"), "group/app+1");
        assert_eq!(decode("caf%C3%A9%2%ZZ%%20"), "café%2%ZZ% ");

        let req = Req::new(
            "GET",
            "/ghe/api?q=hello+world%2B1&&flag&page=1",
            vec![],
            Value::Null,
        );
        assert_eq!(req.param("q").as_deref(), Some("hello world+1"));
        assert_eq!(req.param("flag").as_deref(), Some(""));
        assert_eq!(req.param("page").as_deref(), Some("1"));
        assert_eq!(req.param("missing"), None);
    }

    #[test]
    fn paged_rebuilds_ghe_link_query_without_old_page() {
        assert_eq!(encode_form("a b+c/d*-._"), "a+b%2Bc%2Fd*-._");
        let req = Req::new(
            "GET",
            "/ghe/api/items?q=foo+bar&page=1&per_page=1",
            vec![],
            Value::Null,
        );
        let reply = paged("http://127.0.0.1:9", &req, vec![json!(1), json!(2)], None);
        let link = reply.headers.iter().find(|(k, _)| *k == "Link").unwrap();
        assert_eq!(
            link.1,
            "<http://127.0.0.1:9/ghe/api/items?q=foo+bar&per_page=1&page=2>; rel=\"next\""
        );
    }
}
