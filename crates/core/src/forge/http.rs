use std::collections::VecDeque;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use ureq::Agent;
use ureq::http::{HeaderMap, Request};

use crate::error::{Error, Result, unread};
use crate::os::now;
use crate::types::{Account, Provider};

const PAGES: usize = 50;
/// How long, in seconds, reads leave a forge alone that did not answer.
const QUIET: i64 = 60;
const LOG_CAP: usize = 24 * 1024 * 1024;

pub fn is_backoff(error: &str) -> bool {
    error.contains("; retrying after ")
}

pub(super) struct LogReply {
    pub bytes: Vec<u8>,
    pub partial: bool,
    pub truncated: bool,
    pub read: u64,
    pub more: bool,
}

#[derive(Clone, Copy)]
enum ByteRange {
    From(u64, Option<u64>),
    Tail(usize),
}

#[derive(Clone)]
struct Reply {
    status: u16,
    headers: HeaderMap,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, k: &str) -> Option<&str> {
        self.headers.get(k).and_then(|v| v.to_str().ok())
    }
}

const ETAG_BYTES: usize = 16 * 1024 * 1024;
const ETAG_ENTRIES: usize = 256;

struct CachedGet {
    key: String,
    reply: Arc<Reply>,
    bytes: usize,
}

#[derive(Default)]
pub(super) struct Etags {
    entries: VecDeque<CachedGet>,
    bytes: usize,
}

impl Etags {
    fn get(&mut self, key: &str) -> Option<Arc<Reply>> {
        let i = self.entries.iter().position(|e| e.key == key)?;
        let latest = self.entries.remove(i)?;
        let reply = Arc::clone(&latest.reply);
        self.entries.push_back(latest);
        Some(reply)
    }

    fn replace(&mut self, key: String, reply: &Arc<Reply>) {
        if let Some(i) = self.entries.iter().position(|e| e.key == key)
            && let Some(old) = self.entries.remove(i)
        {
            self.bytes -= old.bytes;
        }
        if reply.status != 200 || reply.header("etag").is_none() {
            return;
        }
        let headers: usize = reply
            .headers
            .iter()
            .map(|(name, value)| name.as_str().len() + value.as_bytes().len())
            .sum();
        let bytes = key.len() + reply.body.capacity() + headers + size_of::<CachedGet>();
        if bytes > ETAG_BYTES {
            return;
        }
        while self.bytes + bytes > ETAG_BYTES || self.entries.len() >= ETAG_ENTRIES {
            let Some(old) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.entries.push_back(CachedGet {
            key,
            reply: Arc::clone(reply),
            bytes,
        });
    }
}

pub struct Api {
    pub account: Account,
    pub github: bool,
    base: String,
    token: String,
    cache: Arc<super::Cache>,
}

pub(super) struct Agents {
    normal: Agent,
    log: Agent,
}

impl Default for Agents {
    fn default() -> Self {
        Self {
            normal: agent(false),
            log: agent(true),
        }
    }
}

impl Agents {
    fn get(&self, log: bool) -> &Agent {
        match log {
            true => &self.log,
            false => &self.normal,
        }
    }
}

pub(crate) fn agent(log: bool) -> Agent {
    let ten = Some(Duration::from_secs(if cfg!(test) { 3 } else { 10 }));
    let c = Agent::config_builder()
        .http_status_as_error(false)
        // A redirect would carry the token to whatever host it names.
        .max_redirects(0);
    let c = if log {
        c.timeout_connect(ten)
            .timeout_recv_response(ten)
            .timeout_per_read(Some(Duration::from_secs(120)))
            .timeout_global(Some(Duration::from_secs(120)))
    } else {
        c.timeout_global(ten)
    };
    c.build().into()
}

impl Api {
    pub fn new(account: Account, token: String, cache: Arc<super::Cache>) -> Api {
        Api {
            github: matches!(
                account.provider,
                Provider::Github | Provider::GithubEnterprise
            ),
            base: super::api_base(&account.provider, &account.base_url),
            account,
            token,
            cache,
        }
    }

    fn call_raw(
        &self,
        method: &str,
        url: &str,
        body: Option<&Value>,
        log: bool,
        range: Option<ByteRange>,
    ) -> Result<(Arc<Reply>, bool, u64)> {
        let (now, cache) = (now(), &self.cache);
        let who = (self.base.clone(), self.account.id.clone());
        if let Some(&until) = cache.limited.lock().unwrap().get(&who)
            && until > now
        {
            return Err(limited(until));
        }
        let query = body.and_then(|b| b["query"].as_str());
        let read = method == "GET" || query.is_some_and(|q| q.starts_with("query"));
        if read
            && let Some(heard) = cache.heard.lock().unwrap().get(&self.base)
            && heard.silent > now
        {
            return Err(self.silent(heard.silent));
        }
        let key =
            (self.github && method == "GET" && !log).then(|| format!("{} {url}", self.account.id));
        let cached = key
            .as_ref()
            .and_then(|key| cache.etags.lock().unwrap().get(key));
        let mut req = Request::builder().method(method).uri(url);
        req = if self.github {
            req.header("Authorization", format!("Bearer {}", self.token))
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
        } else {
            req.header("PRIVATE-TOKEN", &self.token)
        };
        if let Some(etag) = cached.as_ref().and_then(|reply| reply.header("etag")) {
            req = req.header("If-None-Match", etag);
        }
        if let Some(hdr) = range_header(range) {
            req = req.header("Range", &hdr);
        }
        let data = match body {
            Some(b) => {
                req = req.header("Content-Type", "application/json");
                serde_json::to_vec(b)?
            }
            None => vec![],
        };
        let req = req.body(data).map_err(|e| Error::Other(e.to_string()))?;
        let fail = |e: ureq::Error| unread(url, &e);
        let mut resp = cache.agents.get(log).run(req).map_err(|e| {
            let mut heard = cache.heard.lock().unwrap();
            let heard = heard.entry(self.base.clone()).or_default();
            // One slow page is no silence while others got their answers.
            if !read || heard.last >= now || !matches!(e, ureq::Error::Timeout(_)) {
                return fail(e);
            }
            heard.silent = now + QUIET;
            self.silent(heard.silent)
        })?;
        let heard = super::Heard {
            last: crate::os::now(),
            silent: 0,
        };
        cache.heard.lock().unwrap().insert(self.base.clone(), heard);
        let status = resp.status().as_u16();
        let headers = resp.headers().clone();
        let (body, read, truncated) = if log {
            read_tail(resp.body_mut().as_reader(), tail_cap(range))
                .map_err(|e| Error::Other(format!("{url}: {e}")))?
        } else {
            let body = resp.body_mut().read_to_vec().map_err(fail)?;
            let read = body.len() as u64;
            (body, read, false)
        };
        let r = Reply {
            status,
            headers,
            body,
        };
        let limit = r.status == 429
            || r.status == 403
                && (r.header("x-ratelimit-remaining") == Some("0")
                    || r.header("retry-after").is_some());
        if limit {
            let num = |k| r.header(k).and_then(|s| s.parse::<i64>().ok());
            let until = num("retry-after")
                .map(|s| now + s)
                .or_else(|| num("x-ratelimit-reset").or_else(|| num("ratelimit-reset")))
                .unwrap_or(now + 60);
            cache.limited.lock().unwrap().insert(who, until);
            return Err(limited(until));
        }
        match (r.status, cached) {
            (304, Some(hit)) => Ok((hit, false, 0)),
            (416, _) if range.is_some() => Ok((Arc::new(r), false, 0)),
            (s, _) if s >= 400 => Err(error(self.github, &r)),
            _ => {
                let r = Arc::new(r);
                if let Some(key) = key.filter(|_| r.status < 300) {
                    cache.etags.lock().unwrap().replace(key, &r);
                }
                Ok((r, truncated, read))
            }
        }
    }

    fn silent(&self, until: i64) -> Error {
        let (forge, clock) = (&self.account.base_url, clock(until));
        Error::Other(format!("{forge} does not answer; retrying after {clock}"))
    }

    fn url(&self, path: &str) -> String {
        match path.starts_with("http") {
            true => path.into(),
            false => format!("{}{path}", self.base),
        }
    }

    fn fetch(&self, method: &str, url: &str, body: Option<&Value>) -> Result<Arc<Reply>> {
        let (r, _, _) = self.call_raw(method, url, body, false, None)?;
        if r.status >= 300 {
            return Err(Error::Other(format!(
                "{} redirect to {} not followed",
                r.status,
                r.header("location").unwrap_or("?")
            )));
        }
        Ok(r)
    }

    /// The reply's JSON, or Null for an empty body.
    pub fn send(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let r = self.fetch(method, &self.url(path), body.as_ref())?;
        Ok(serde_json::from_slice(&r.body).unwrap_or(Value::Null))
    }

    pub fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None)
    }

    /// Every page of a list, up to `limit` items; `key` names the array in GitHub's wrapped lists.
    pub fn list(&self, path: &str, key: Option<&str>, limit: usize) -> Result<Vec<Value>> {
        let first = self.url(path);
        let (mut url, mut out) = (first.clone(), vec![]);
        for _ in 0..PAGES {
            let r = self.fetch("GET", &url, None)?;
            let v: Value = serde_json::from_slice(&r.body)?;
            let items = key.map_or(&v, |k| &v[k]);
            out.extend(super::arr(items).cloned());
            let next = if self.github {
                r.header("link")
                    .and_then(|l| l.split(',').find(|p| p.contains("rel=\"next\"")))
                    .and_then(|p| p.split(';').next())
                    .map(|u| u.trim().trim_matches(['<', '>']).to_string())
                    .filter(|u| same_base(u, &self.base))
            } else {
                let sep = if first.contains('?') { '&' } else { '?' };
                r.header("x-next-page")
                    .filter(|n| !n.is_empty())
                    .map(|n| format!("{first}{sep}page={n}"))
            };
            match next {
                Some(n) if out.len() < limit => url = n,
                _ => break,
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    /// GraphQL: `https://api.github.com/graphql`, else `{base}/api/graphql`.
    pub fn graphql(&self, query: &str, variables: Value) -> Result<Value> {
        let base = self.base.trim_end_matches("/v3").trim_end_matches("/v4");
        let url = format!("{base}/graphql");
        let body = json!({"query": query, "variables": variables});
        let v = self.send("POST", &url, Some(body))?;
        if let Some(e) = v["errors"].as_array().filter(|e| !e.is_empty()) {
            let msgs: Vec<&str> = e.iter().filter_map(|e| e["message"].as_str()).collect();
            return Err(Error::Other(msgs.join("; ")));
        }
        Ok(v["data"].clone())
    }

    /// A job log: `Some(offset)` reads forward up to `limit`; `None` reads the last `limit` bytes.
    pub(super) fn log_range(
        &self,
        path: &str,
        offset: Option<u64>,
        limit: usize,
    ) -> Result<LogReply> {
        if offset.is_none() && limit == 0 {
            return Ok(LogReply {
                bytes: Vec::new(),
                partial: true,
                truncated: false,
                read: 0,
                more: false,
            });
        }
        let range = match offset {
            None => Some(ByteRange::Tail(limit.min(LOG_CAP))),
            Some(offset) if limit < usize::MAX => {
                let end = offset.saturating_add(limit.saturating_sub(1) as u64);
                Some(ByteRange::From(offset, Some(end)))
            }
            Some(offset) if offset > 0 => Some(ByteRange::From(offset, None)),
            Some(_) => None,
        };
        let api_range = (!self.github).then_some(range).flatten();
        let (r, truncated, read) = self.call_raw("GET", &self.url(path), None, true, api_range)?;
        if r.status == 416 && api_range.is_some() {
            return Ok(LogReply {
                bytes: Vec::new(),
                partial: true,
                truncated: false,
                read: 0,
                more: false,
            });
        }
        if r.status < 300 {
            let partial = r.status == 206 && api_range.is_some();
            let more = partial
                && offset
                    .is_some_and(|at| partial_more(r.header("content-range"), at, read, limit));
            return Ok(LogReply {
                bytes: Arc::unwrap_or_clone(r).body,
                partial,
                truncated,
                read,
                more,
            });
        }
        let to = r.header("location").unwrap_or_default();
        if !self.github || !super::blob_allowed(to) {
            return Err(Error::Other(format!(
                "{} redirect to {to} refused",
                r.status
            )));
        }
        let fail = |e: ureq::Error| unread(to, &e);
        let mut req = self.cache.agents.get(true).get(to);
        if let Some(hdr) = range_header(range) {
            req = req.header("Range", &hdr);
        }
        let mut resp = req.call().map_err(fail)?;
        let status = resp.status().as_u16();
        if status == 416 && range.is_some() {
            return Ok(LogReply {
                bytes: Vec::new(),
                partial: true,
                truncated: false,
                read: 0,
                more: false,
            });
        }
        if !resp.status().is_success() {
            return Err(Error::Other(format!("job log: {}", resp.status())));
        }
        let partial = status == 206 && range.is_some();
        let content_range = resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let (bytes, read, truncated) = read_tail(resp.body_mut().as_reader(), tail_cap(range))
            .map_err(|e| Error::Other(format!("job log: {e}")))?;
        let more = partial
            && offset.is_some_and(|at| partial_more(content_range.as_deref(), at, read, limit));
        Ok(LogReply {
            bytes,
            partial,
            truncated,
            read,
            more,
        })
    }
}

fn tail_cap(range: Option<ByteRange>) -> usize {
    match range {
        Some(ByteRange::Tail(limit)) => limit.min(LOG_CAP),
        _ => LOG_CAP,
    }
}

fn range_header(range: Option<ByteRange>) -> Option<String> {
    Some(match range? {
        ByteRange::From(offset, Some(end)) => format!("bytes={offset}-{end}"),
        ByteRange::From(offset, None) => format!("bytes={offset}-"),
        ByteRange::Tail(limit) => format!("bytes=-{limit}"),
    })
}

fn partial_more(content_range: Option<&str>, offset: u64, read: u64, limit: usize) -> bool {
    if let Some(total) = content_range
        .and_then(|v| v.rsplit_once('/'))
        .and_then(|(_, total)| total.trim().parse::<u64>().ok())
    {
        return offset.saturating_add(read) < total;
    }
    limit < usize::MAX && read >= limit as u64
}

/// Reads `r` to EOF while keeping at most the last `cap` bytes in memory.
fn read_tail(mut r: impl Read, cap: usize) -> std::io::Result<(Vec<u8>, u64, bool)> {
    let mut buf = VecDeque::<u8>::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = r.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if cap == 0 {
            continue;
        }
        let data = &chunk[..n];
        if n >= cap {
            buf.clear();
            buf.extend(&data[n - cap..]);
        } else {
            let excess = buf.len().saturating_add(n).saturating_sub(cap);
            buf.drain(..excess);
            buf.extend(data);
        }
    }
    Ok((buf.into(), total, total > cap as u64))
}

fn limited(until: i64) -> Error {
    let clock = clock(until);
    Error::Other(format!("Rate limited; retrying after {clock}"))
}

fn clock(at: i64) -> String {
    // It says no seconds: the minute after is never too early.
    crate::utc::at(at + 59, crate::os::now())
}

/// A missing scope only when the provider says so; else the status and the provider's message.
fn error(github: bool, r: &Reply) -> Error {
    let v: Value = serde_json::from_slice(&r.body).unwrap_or_default();
    let split = |s: &str| -> Vec<String> {
        s.split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let scope = match (
        github,
        r.header("x-accepted-oauth-scopes"),
        r.header("x-oauth-scopes"),
    ) {
        (true, Some(need), Some(have)) => {
            let (need, have) = (split(need), split(have));
            (!need.is_empty() && !need.iter().any(|s| have.contains(s))).then(|| need.join(" or "))
        }
        (false, ..) if v["error"] == "insufficient_scope" => {
            Some(v["scope"].as_str().unwrap_or("api").to_string())
        }
        _ => None,
    };
    let wrap = |msg: String| {
        if r.status == 401 {
            Error::Refused(crate::said::Refusal::Login(msg))
        } else {
            Error::Other(msg)
        }
    };
    if let Some(s) = scope {
        return wrap(format!("{}: the token lacks the {s} scope", r.status));
    }
    let mut msg = match &v["message"] {
        Value::String(s) => s.clone(),
        Value::Null => v["error_description"]
            .as_str()
            .or(v["error"].as_str())
            .unwrap_or("request failed")
            .to_string(),
        m => m.to_string(),
    };
    let details: Vec<&str> = super::arr(&v["errors"])
        .filter_map(|e| e["message"].as_str().or(e.as_str()))
        .collect();
    if !details.is_empty() {
        msg = format!("{msg}: {}", details.join("; "));
    }
    // GitLab's messages often start with the status already.
    if !msg.starts_with(&r.status.to_string()) {
        msg = format!("{} {msg}", r.status);
    }
    wrap(msg)
}

/// Drops an answer refused with 401, 403 or 404; network and server faults still fail.
pub(super) fn optional<T>(r: Result<T>) -> Result<Option<T>> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(Error::Refused(crate::said::Refusal::Login(_))) => Ok(None),
        Err(Error::Other(ref s))
            if ["401", "403", "404"].iter().any(|code| {
                s.strip_prefix(code)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', ':']))
            }) =>
        {
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn same_base(url: &str, base: &str) -> bool {
    fn split(s: &str) -> Option<(&str, &str)> {
        let rest = s.find("://")? + 3;
        let slash = s[rest..].find('/').map_or(s.len(), |i| rest + i);
        Some((&s[..slash], &s[slash..]))
    }
    let (Some((u_origin, u_path)), Some((b_origin, b_path))) = (split(url), split(base)) else {
        return false;
    };
    u_origin.eq_ignore_ascii_case(b_origin)
        && u_path
            .strip_prefix(b_path)
            .is_some_and(|r| r.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etags_evict_the_least_recently_used_reply_by_bytes() {
        let reply = |size| {
            let mut headers = HeaderMap::new();
            headers.insert("etag", "tag".parse().unwrap());
            Arc::new(Reply {
                status: 200,
                headers,
                body: Vec::with_capacity(size),
            })
        };
        let mut cache = Etags::default();
        let half = reply(ETAG_BYTES / 2 - 1024);
        cache.replace("a".into(), &half);
        cache.replace("b".into(), &half);
        assert!(Arc::ptr_eq(&cache.get("a").unwrap(), &half));
        cache.replace("c".into(), &half);
        assert!(cache.get("b").is_none());
        assert!(cache.get("a").is_some());
        assert!(cache.get("c").is_some());

        cache.replace("a".into(), &reply(ETAG_BYTES + 1));
        assert!(cache.get("a").is_none());
        assert_eq!(cache.bytes, cache.entries[0].bytes);
    }

    #[test]
    fn read_tail_keeps_the_tail_and_reports_truncation() {
        struct Chunked<'a>(&'a [u8], usize);
        impl Read for Chunked<'_> {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let n = self.0.len().min(self.1).min(buf.len());
                buf[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }

        assert_eq!(
            read_tail(std::io::Cursor::new(b"hello"), 10).unwrap(),
            (b"hello".to_vec(), 5, false)
        );
        assert_eq!(
            read_tail(std::io::Cursor::new(b"0123456789"), 10).unwrap(),
            (b"0123456789".to_vec(), 10, false)
        );
        assert_eq!(
            read_tail(std::io::Cursor::new(b"0123456789abcdef"), 10).unwrap(),
            (b"6789abcdef".to_vec(), 16, true)
        );
        assert_eq!(
            read_tail(Chunked(b"0123456789abcdefghijklmn", 4), 10).unwrap(),
            (b"efghijklmn".to_vec(), 24, true)
        );
    }

    #[test]
    fn shared_agents_reuse_keep_alive_connections_per_timeout() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::{TcpListener, TcpStream};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let accepts = Arc::new(AtomicUsize::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let (acc, stop) = (Arc::clone(&accepts), Arc::clone(&done));
        let server = std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                acc.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        while !line.trim().is_empty() {
                            line.clear();
                            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                                return;
                            }
                        }
                        let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: keep-alive\r\n\r\n{}";
                        if stream.write_all(resp.as_bytes()).is_err() || stream.flush().is_err() {
                            break;
                        }
                    }
                });
            }
        });

        let cache = Arc::new(super::super::Cache::default());
        let account = Account {
            id: "a".into(),
            provider: Provider::GitlabSelfHosted,
            base_url: format!("http://{addr}/gitlab"),
            username: "me".into(),
            label: "Local".into(),
        };
        let api = Api::new(account, "tok".into(), Arc::clone(&cache));
        api.get("/ping").unwrap();
        api.get("/pong").unwrap();
        assert_eq!(accepts.load(Ordering::SeqCst), 1);

        api.log_range("/log", Some(0), 10).unwrap();
        api.log_range("/log", Some(0), 10).unwrap();
        assert_eq!(accepts.load(Ordering::SeqCst), 2);

        drop(api);
        drop(cache);
        done.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);
        server.join().unwrap();
    }

    #[test]
    fn github_link_pagination_matches_scheme_and_host_case_insensitively() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let base = "https://GHE.Corp.com/api/v3";
        assert!(same_base(
            "https://ghe.corp.com/api/v3/repos/o/r/comments?page=2",
            base
        ));
        assert!(same_base("HTTPS://GHE.CORP.COM/api/v3/repos", base));
        assert!(!same_base("https://ghe.corp.com/api/v3x/elsewhere", base));
        assert!(!same_base("http://ghe.corp.com/api/v3/repos", base));
        assert!(!same_base("https://other.corp.com/api/v3/repos", base));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            for page in 1..=2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap_or(0) > 0 && !line.trim().is_empty() {
                    line.clear();
                }
                let link = if page == 1 {
                    format!("Link: <http://{addr}/ghe/api/v3/items?page=2>; rel=\"next\"\r\n")
                } else {
                    String::new()
                };
                let body = format!("[{page}]");
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{link}\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
            }
        });

        let account = Account {
            id: "a".into(),
            provider: Provider::GithubEnterprise,
            base_url: format!("HTTP://127.0.0.1:{}/ghe", addr.port()),
            username: "me".into(),
            label: "GHE".into(),
        };
        let api = Api::new(
            account,
            "tok".into(),
            Arc::new(super::super::Cache::default()),
        );
        let got = api.list("/items", None, 10).unwrap();
        assert_eq!(got, [serde_json::json!(1), serde_json::json!(2)]);
        server.join().unwrap();
    }
}
