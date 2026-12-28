//! `host/send`: puts the secrets into a request, sends it where they may go, and hides them in the answer.

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Value, json};
use ureq::Agent;
use ureq::http::{Request, Uri};

use super::allow::{self, Origin};
use super::env::{self, EnvData};
use super::redact::{MIN_SECRET_LEN, Redactor, marker, quote_marks};
use super::{Caller, Host};
use crate::base64;
use crate::error::{Error, Result};
use crate::state::Cancel;

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 10 * 60 * 1000;
pub(super) const MAX_REDIRECTS: usize = 10;
pub(super) const MAX_BODY_BYTES: usize = 20 * 1024 * 1024;
const TICK: Duration = Duration::from_millis(50);

#[derive(Deserialize)]
pub(in crate::plugins) struct Params {
    #[serde(default)]
    environment: Option<String>,
    method: String,
    url: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    timeout_ms: Option<u64>,
    #[serde(default = "default_true")]
    redirects: bool,
}

fn default_true() -> bool {
    true
}

struct Prepared {
    method: String,
    url: String,
    headers: Vec<(String, String)>,
    body: Option<String>,
    /// The secrets it has, by name.
    sent: BTreeMap<String, String>,
    /// Those that make its address.
    address: Vec<String>,
    /// What a Basic header became, with the secret in it.
    basic: Vec<(String, String)>,
}

struct Answer {
    status: u16,
    reason: String,
    url: String,
    ms: u64,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    cut: bool,
}

impl Host<'_> {
    pub(super) fn send(&mut self, params: Value) -> Result<Value> {
        let params: Params =
            serde_json::from_value(params).map_err(|e| Error::Other(format!("host/send: {e}")))?;
        let envs = env::load_all(self.state, self.at())?;
        let name = params.environment.as_deref().unwrap_or_default();
        let env = envs.iter().find(|env| env.name == name);
        if env.is_none() && !name.is_empty() {
            return Err(Error::Other(format!("There is no environment `{name}`")));
        }
        let mut request = prepare(&params, env, matches!(self.caller, Caller::Agent { .. }))?;
        if let Caller::Agent { .. } = self.caller {
            request.find_written(others(&envs, env, &request.sent));
        }
        let origin = Origin::parse(&request.url)?;
        self.authorize(&request, &origin, env)?;

        let others = others(&envs, env, &request.sent);
        let mut redactor = Redactor::new(&request.sent, &others);
        for (name, token) in &request.basic {
            redactor = redactor.and(name, token);
        }
        self.hidden.extend(others);
        self.hidden.extend(request.sent.clone());

        let timeout = params.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        let timeout = Duration::from_millis(timeout.clamp(1, MAX_TIMEOUT_MS));
        let answer = send_cancellable(request, origin, params.redirects, timeout, self.cancel)
            .map_err(|e| match e {
                Error::Cancelled => e,
                e => Error::Other(redactor.text(&e.to_string())),
            })?;
        Ok(format_answer(answer, &redactor))
    }

    /// The person's own run opens a place for a secret; an agent asks the owner for a new one.
    fn authorize(
        &mut self,
        request: &Prepared,
        origin: &Origin,
        env: Option<&EnvData>,
    ) -> Result<()> {
        if request.sent.is_empty() {
            return Ok(());
        }
        let repo = env::repo_key(self.state, &self.place);
        let repo = repo.to_string_lossy();
        let hidden = !request.address.is_empty();
        let shown = match hidden {
            true => format!("the address in {}", request.address.join(", ")),
            false => origin.as_str().to_owned(),
        };
        if let Caller::Agent { ask, .. } = &mut self.caller {
            // The owner could not see where these go.
            for name in &request.address {
                if !allow::is_allowed(self.state, &repo, &whose(name, env), origin)? {
                    return Err(Error::Other(format!(
                        "The address is in the secret {name}: the owner has to run this request once in its file"
                    )));
                }
            }
            for name in request.sent.keys() {
                let whole = whose(name, env);
                let name = whole.trim_end_matches(" of ");
                if !allow::is_allowed(self.state, &repo, &whole, origin)? && !ask(name, &shown)? {
                    return Err(Error::Other(format!(
                        "The owner refused to send {name} to {shown}"
                    )));
                }
            }
        }
        for name in request.sent.keys() {
            allow::allow(self.state, &repo, &whose(name, env), origin, hidden)?;
        }
        Ok(())
    }
}

/// The secret `name` of a request with its environment: `TOKEN of prod`.
fn whose(name: &str, env: Option<&EnvData>) -> String {
    let own = env.filter(|env| env.secrets.contains_key(name));
    let (env, name) = match own {
        Some(env) => (env.name.as_str(), name),
        None => name.split_once('/').unwrap_or(("", name)),
    };
    format!("{name} of {env}")
}

impl Prepared {
    /// Adds those of the secrets `known` that an agent wrote out by their value.
    fn find_written(&mut self, mut known: BTreeMap<String, String>) {
        let place = host_of(&self.url);
        known.retain(|_, value| {
            let named = self.sent.values().any(|sent| sent == value);
            let is_word = value.chars().all(|c| c.is_ascii_lowercase());
            let address = Origin::parse(value);
            let is_address = address.is_ok_and(|o| o.as_str() == value.trim_end_matches('/'));
            // A place learns nothing from its own address.
            let is_place = place.is_some() && host_of(value) == place;
            !(named || is_word || is_address || is_place)
        });
        let redactor = Redactor::new(&BTreeMap::new(), &known);
        let headers = self.headers.iter().flat_map(|(name, value)| [name, value]);
        let parts = headers.chain([&self.url]).chain(&self.body);
        let shown: Vec<_> = parts.map(|part| redactor.text(part)).collect();
        let address = redactor.text(&self.url[..address_end(&self.url)]);
        for (name, value) in known {
            let mark = marker(&name);
            if address.contains(&mark) {
                self.address.push(name.clone());
            }
            if shown.iter().any(|part| part.contains(&mark)) {
                self.sent.insert(name, value);
            }
        }
    }
}

fn host_of(address: &str) -> Option<String> {
    let uri: Uri = address.trim().parse().ok()?;
    Some(uri.host()?.to_ascii_lowercase())
}

/// Secrets that are not sent, but that a server may still answer with: a name of another
/// environment is given with it.
fn others(
    envs: &[EnvData],
    env: Option<&EnvData>,
    sent: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut others = BTreeMap::new();
    for one in envs {
        let own = env.is_some_and(|env| env.name == one.name);
        for (name, value) in &one.secrets {
            if own && !sent.contains_key(name) {
                others.insert(name.clone(), value.clone());
            } else if !own {
                others.insert(format!("{}/{name}", one.name), value.clone());
            }
        }
    }
    others
}

fn prepare(params: &Params, env: Option<&EnvData>, is_agent: bool) -> Result<Prepared> {
    let mut sent = BTreeMap::new();
    let mut basic = Vec::new();
    let mut fill = |text: &str, form: bool| -> Result<Filled> {
        let filled = fill(text, env, form)?;
        for (name, value, _) in &filled.secrets {
            if is_agent && value.chars().count() < MIN_SECRET_LEN {
                return Err(Error::Other(format!(
                    "{name} is under {MIN_SECRET_LEN} characters and cannot be hidden, so an agent may not send it"
                )));
            }
            sent.insert(name.clone(), value.clone());
        }
        Ok(filled)
    };

    let url = fill(&params.url, false)?;
    let address = in_address(&url);
    let mut headers = Vec::with_capacity(params.headers.len());
    for (name, value) in &params.headers {
        let name = fill(name, false)?.text;
        // The answer must come in an encoding that can be searched for secrets.
        if name.eq_ignore_ascii_case("accept-encoding") {
            continue;
        }
        let mut value = fill(value, false)?;
        if name.eq_ignore_ascii_case("authorization")
            && let Some(rest) = strip_basic_prefix(&value.text)
        {
            let token = encode_basic(rest).unwrap_or_else(|| rest.trim().to_owned());
            if let Some((secret, ..)) = value.secrets.last() {
                basic.push((secret.clone(), token.clone()));
            }
            value.text = format!("Basic {token}");
        }
        headers.push((name, value.text));
    }
    let is_form = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("content-type")
            && (value.trim().to_ascii_lowercase()).starts_with("application/x-www-form-urlencoded")
    });
    let body = match params.body.as_deref() {
        // A name that stands for whole pairs is filled as it is.
        Some(body) if is_form => {
            let pairs = body.split('&').map(|pair| fill(pair, pair.contains('=')));
            let pairs: Result<Vec<_>> = pairs.map(|pair| Ok(pair?.text)).collect();
            Some(pairs?.join("&"))
        }
        Some(body) => Some(fill(body, false)?.text),
        None => None,
    };
    Ok(Prepared {
        method: params.method.trim().to_ascii_uppercase(),
        url: url.text,
        headers,
        body,
        sent,
        address,
        basic,
    })
}

struct Filled {
    text: String,
    /// Name, value and where it begins in the text.
    secrets: Vec<(String, String, usize)>,
}

/// With `form`, values are written as a form has them.
fn fill(text: &str, env: Option<&EnvData>, form: bool) -> Result<Filled> {
    let mut out = String::with_capacity(text.len());
    let mut secrets = Vec::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("}}") {
        rest = after;
        let found = before
            .rsplit_once("{{")
            .map(|(before, name)| (before, name.trim()))
            .filter(|(_, name)| !name.is_empty() && !name.contains(['{', '}', '\n']));
        let Some((before, name)) = found else {
            out.push_str(before);
            out.push_str("}}");
            continue;
        };
        out.push_str(before);
        let env = env.ok_or_else(|| Error::Other(format!("No environment gives `{name}`")))?;
        let start = out.len();
        let mut put = |value: &str| match form {
            true => out.push_str(&percent_encoded(value)),
            false => out.push_str(value),
        };
        if let Some(value) = env.secrets.get(name) {
            secrets.push((name.to_owned(), value.clone(), start));
            put(value);
        } else if let Some(value) = env.values.get(name) {
            put(value);
        } else {
            return Err(Error::Other(format!("{} has no `{name}`", env.name)));
        }
    }
    out.push_str(rest);
    Ok(Filled { text: out, secrets })
}

fn percent_encoded(value: &str) -> String {
    let byte = |b: u8| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).into(),
        _ => format!("%{b:02X}"),
    };
    value.bytes().map(byte).collect()
}

/// Where the scheme, the host and the port of `url` end.
fn address_end(url: &str) -> usize {
    let scheme = url.find("://").map_or(0, |at| at + 3);
    let path = url[scheme..].find(['/', '?', '#']);
    path.map_or(url.len(), |at| scheme + at)
}

/// The secrets that have a part in the scheme, the host or the port.
fn in_address(url: &Filled) -> Vec<String> {
    let text = &url.text;
    let scheme = text.find("://").map_or(0, |at| at + 3);
    let end = address_end(text);
    let host = text[scheme..end]
        .rfind('@')
        .map_or(scheme, |at| scheme + at + 1);
    let mut names: Vec<_> = (url.secrets.iter())
        .filter(|(_, value, start)| {
            let part = *start..start + value.len();
            part.start < scheme || (part.start < end && part.end > host)
        })
        .map(|(name, ..)| name.clone())
        .collect();
    names.dedup();
    names
}

fn strip_basic_prefix(value: &str) -> Option<&str> {
    let trimmed = value.trim_start();
    if trimmed
        .as_bytes()
        .get(..6)
        .is_some_and(|b| b[..5].eq_ignore_ascii_case(b"basic") && b[5] == b' ')
    {
        Some(trimmed[6..].trim_start())
    } else {
        None
    }
}

/// `user:pass` and JetBrains' `user pass` in Base64; `None` when it is encoded already.
fn encode_basic(rest: &str) -> Option<String> {
    if rest.contains(':') {
        return Some(base64::encode(rest.as_bytes()));
    }
    let (user, pass) = rest.split_once(char::is_whitespace)?;
    let pass = pass.trim_start();
    if !user.is_empty() && !pass.is_empty() {
        return Some(base64::encode(format!("{user}:{pass}").as_bytes()));
    }
    None
}

fn send_cancellable(
    request: Prepared,
    origin: Origin,
    redirects: bool,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Answer> {
    let (tx, rx) = mpsc::channel();
    let flag = cancel.clone();
    thread::Builder::new()
        .name("plugin-http".into())
        .spawn(move || {
            let _ = tx.send(send_loop(request, origin, redirects, timeout, &flag));
        })?;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        match rx.recv_timeout(TICK) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::Other("The request stopped unexpectedly".into()));
            }
        }
    }
}

fn send_loop(
    request: Prepared,
    origin: Origin,
    redirects: bool,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Answer> {
    let started = Instant::now();
    let deadline = started + timeout;
    let mut method = request.method;
    let mut current_url = request.url;
    let mut headers = request.headers;
    let mut body = request.body;
    let mut hops = 0usize;

    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Error::Other("Request timed out".into()));
        }
        let agent: Agent = Agent::config_builder()
            .proxy(None)
            .http_status_as_error(false)
            .max_redirects(0)
            .timeout_global(Some(left))
            .timeout_connect(Some(left.min(Duration::from_secs(30))))
            .build()
            .into();
        let mut builder = Request::builder().method(method.as_str()).uri(&current_url);
        for (k, v) in &headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let req = builder
            .body(body.clone().unwrap_or_default().into_bytes())
            .map_err(|e| Error::Other(e.to_string()))?;
        let mut resp = agent.run(req).map_err(|e| Error::Other(e.to_string()))?;
        let status = resp.status().as_u16();
        let reason = resp.status().canonical_reason().unwrap_or("").to_owned();
        let resp_headers: Vec<(String, String)> = resp
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.as_str().to_owned(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect();

        if redirects
            && matches!(status, 301 | 302 | 303 | 307 | 308)
            && hops < MAX_REDIRECTS
            && let Some(location) = resp_headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                .map(|(_, v)| v.as_str())
            && let Some(next_url) = resolve_redirect(&current_url, location)
            && Origin::parse(&next_url).ok().as_ref() == Some(&origin)
        {
            hops += 1;
            current_url = next_url;
            if status == 303 || (matches!(status, 301 | 302) && method == "POST") {
                if method != "HEAD" {
                    method = "GET".into();
                }
                body = None;
                headers.retain(|(k, _)| {
                    !k.eq_ignore_ascii_case("content-length")
                        && !k.eq_ignore_ascii_case("content-type")
                });
            }
            continue;
        }

        let (bytes, cut) = read_capped(resp.body_mut().as_reader(), MAX_BODY_BYTES, cancel)?;
        return Ok(Answer {
            status,
            reason,
            url: current_url,
            ms: started.elapsed().as_millis() as u64,
            headers: resp_headers,
            body: bytes,
            cut,
        });
    }
}

fn read_capped(mut reader: impl Read, cap: usize, cancel: &Cancel) -> Result<(Vec<u8>, bool)> {
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut cut = false;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let left = cap.saturating_sub(out.len());
        if n > left {
            out.extend_from_slice(&chunk[..left]);
            cut = true;
            break;
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok((out, cut))
}

fn format_answer(answer: Answer, redactor: &Redactor) -> Value {
    let encoding = answer
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-encoding"))
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("identity"));
    let headers: Vec<_> = (answer.headers.iter())
        .map(|(k, v)| [redactor.text(k), redactor.text(v)])
        .collect();
    let mut body = redactor.bytes(&answer.body, answer.cut);
    if let Some(encoding) = encoding.filter(|_| !body.is_empty()) {
        let text = format!("The server sent the body in `{encoding}`, which cannot be read here");
        body = redactor.text(&text).into();
    }
    if answer.cut {
        body.truncate(whole_characters(&body));
    }
    let is_json = || serde_json::from_slice::<IgnoredAny>(&answer.body).is_ok();
    let (body, base64) = match String::from_utf8(body) {
        Ok(text) if is_json() => (quote_marks(&text), false),
        Ok(text) => (text, false),
        Err(e) => (base64::encode(e.as_bytes()), true),
    };
    json!({
        "status": answer.status,
        "reason": answer.reason,
        "url": redactor.text(&answer.url),
        "ms": answer.ms,
        "headers": headers,
        "body": body,
        "base64": base64,
        "cut": answer.cut,
    })
}

/// The length of `text` without a character that a cut left unfinished.
fn whole_characters(text: &[u8]) -> usize {
    match std::str::from_utf8(text) {
        Err(e) if e.error_len().is_none() => e.valid_up_to(),
        _ => text.len(),
    }
}

fn resolve_redirect(base: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty() {
        return None;
    }
    if loc
        .as_bytes()
        .get(..7)
        .is_some_and(|b| b.eq_ignore_ascii_case(b"http://"))
        || loc
            .as_bytes()
            .get(..8)
            .is_some_and(|b| b.eq_ignore_ascii_case(b"https://"))
    {
        return Some(loc.to_owned());
    }
    let uri: Uri = base.parse().ok()?;
    let scheme = uri.scheme_str()?;
    let auth = uri.authority()?;
    if loc.starts_with("//") {
        return Some(format!("{scheme}:{loc}"));
    }
    if loc.starts_with('/') {
        return Some(format!("{scheme}://{auth}{loc}"));
    }
    if loc.starts_with('?') {
        return Some(format!("{scheme}://{auth}{}{loc}", uri.path()));
    }
    let base_path = uri.path();
    let dir = match base_path.rfind('/') {
        Some(i) => &base_path[..=i],
        None => "/",
    };
    Some(format!("{scheme}://{auth}{dir}{loc}"))
}
