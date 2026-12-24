//! Fake files plugin speaking `files/*` (and optional MCP) JSON-RPC 2.0 over stdio, for tests.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

fn main() {
    let mut tag = String::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--tag"
            && let Some(v) = args.next()
        {
            tag = v;
        }
    }
    let prefix = if tag.is_empty() {
        String::new()
    } else {
        format!("{tag}: ")
    };

    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut stdout = io::stdout();

    let mut early = VecDeque::new();
    let mut made = Vec::new();

    while let Some(line) = early.pop_front().or_else(|| lines.next()?.ok()) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(id) = req.get("id").cloned() else {
            continue;
        };
        let method = req["method"].as_str().unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(json!({}));
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "serverInfo": { "name": "fake-files", "version": "0.1.0" }
            })),
            "tools/list" => Ok(json!({
                "tools": [{
                    "name": "demo_ping",
                    "description": "Ping",
                    "inputSchema": { "type": "object", "properties": {} },
                    "annotations": { "readOnlyHint": true }
                }]
            })),
            "tools/call" => {
                let args = &params["arguments"];
                let method = args["method"].as_str().unwrap_or("host/echo");
                let text = match args.get("ask") {
                    Some(ask) => ask_host(&mut lines, &mut stdout, "t1", method, ask.clone()).map(
                        |mut reply| match reply["error"]["message"].take() {
                            Value::String(error) => error,
                            _ => reply["result"].to_string(),
                        },
                    ),
                    None => Some(std::process::id().to_string()),
                };
                Ok(json!({ "content": [{ "type": "text", "text": text }] }))
            }
            "files/read" if Form::is_in(&params) => {
                let path = params["path"].clone();
                let ask = json!({ "path": path });
                let all = ask_host(&mut lines, &mut stdout, "env", "host/environments", ask);
                Ok(Form::of(&params, &made).read(&all.unwrap_or_default()))
            }
            "files/run" if Form::is_in(&params) && !hangs(&params) => {
                let before = made.clone();
                Ok(Form::of(&params, &before).run(&mut made))
            }
            "files/read" => Ok(handle_read(&prefix, &params)),
            "files/run" => handle_run(&prefix, &params, &mut lines, &mut stdout),
            "files/complete" => Ok(handle_complete(&params)),
            other => Err(format!("Unknown method {other}")),
        };
        let reply = match result {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(message) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32000, "message": message }
            }),
        };
        write_line(&mut stdout, &reply);
        let text = params["text"].as_str().unwrap_or("");
        if method == "files/run" && text.starts_with("run once") {
            return;
        }
        if text.starts_with("deaf") {
            loop {
                std::thread::park();
            }
        }
        if text.starts_with("late") {
            write_line(&mut stdout, &json!({ "id": "late", "method": "host/late" }));
            // The next call may come before the answer.
            let answer = |l: &String| l.contains(r#""id":"late""#);
            early.extend(
                lines
                    .by_ref()
                    .map_while(Result::ok)
                    .take_while(|l| !answer(l)),
            );
        }
    }
}

fn hangs(params: &Value) -> bool {
    let line = params["mark"].as_u64().unwrap_or(0) as usize;
    let text = params["text"].as_str().unwrap_or("");
    text.lines().nth(line.max(1) - 1) == Some("run hang")
}

/// A text whose first line is `form`, read as cards:
/// ```text
/// run Get a token
/// # What it is for
/// POST {{host}}/token
/// id: {{id}}
/// code json
/// {}
/// end
/// sets auth
/// ```
/// A title that begins with `fail` runs badly.
struct Form<'a> {
    cards: Vec<(usize, Vec<&'a str>)>,
    environment: &'a str,
    /// Set by the runs so far.
    made: &'a [String],
    mark: usize,
}

impl<'a> Form<'a> {
    fn is_in(params: &Value) -> bool {
        params["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("form\n"))
    }

    fn of(params: &'a Value, made: &'a [String]) -> Self {
        let mut cards: Vec<(usize, Vec<&str>)> = Vec::new();
        for (ix, line) in params["text"].as_str().unwrap_or("").lines().enumerate() {
            match cards.last_mut() {
                _ if line.starts_with("run ") => cards.push((ix + 1, vec![&line[4..]])),
                Some((_, lines)) => lines.push(line),
                None => {}
            }
        }
        Self {
            cards,
            environment: params["environment"].as_str().unwrap_or(""),
            made,
            mark: params["mark"].as_u64().unwrap_or(0) as usize,
        }
    }

    fn sets<'b>(lines: &'b [&'a str]) -> impl Iterator<Item = &'a str> + use<'a, 'b> {
        lines.iter().filter_map(|line| line.strip_prefix("sets "))
    }

    fn maker(&self, name: &str) -> Option<usize> {
        let mut cards = self.cards.iter();
        cards.find_map(|(line, lines)| Self::sets(lines).any(|n| n == name).then_some(*line))
    }

    fn is_made(&self, name: &str) -> bool {
        self.made.iter().any(|n| n == name)
    }

    fn read(&self, environments: &Value) -> Value {
        let marks = self.cards.iter();
        let marks: Vec<_> = marks
            .map(|(line, l)| json!({ "line": line, "title": l[0] }))
            .collect();
        let cards: Vec<_> = self
            .cards
            .iter()
            .map(|(line, l)| self.card(*line, l))
            .collect();
        let mut names: Vec<&str> = Vec::new();
        for name in self
            .cards
            .iter()
            .flat_map(|(_, lines)| lines)
            .flat_map(|l| used(l))
        {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        let all = environments["result"]["environments"].as_array();
        let mut all = all.into_iter().flatten();
        let here = all.find(|e| e["name"].as_str() == Some(self.environment));
        let variables: Vec<_> = names.iter().map(|n| self.variable(n, here)).collect();
        json!({ "marks": marks, "cards": cards, "variables": variables, "environments": true })
    }

    fn variable(&self, name: &str, here: Option<&Value>) -> Value {
        let value = here.and_then(|e| e["values"][name].as_str());
        let secrets = here.and_then(|e| e["secrets"].as_array());
        let is_secret = secrets.is_some_and(|all| all.iter().any(|s| s == name));
        let place = format!("shared.json, {}", self.environment);
        match (value, self.maker(name)) {
            (Some(value), _) => {
                json!({ "name": name, "state": "value", "text": value, "place": place })
            }
            _ if is_secret => json!({ "name": name, "state": "secret", "place": place }),
            (_, Some(from)) => json!({
                "name": name,
                "state": "made",
                "from": from,
                "text": self.is_made(name).then(|| format!("{name}-1")),
            }),
            _ => json!({ "name": name, "state": "missing" }),
        }
    }

    fn card(&self, line: usize, lines: &[&str]) -> Value {
        let (mut about, mut kind, mut head) = ("", "", Value::Null);
        let (mut rows, mut steps, mut code) = (Vec::new(), Vec::new(), Vec::new());
        let mut rest = lines[1..].iter();
        while let Some(line) = rest.next() {
            if let Some(words) = line.strip_prefix("# ") {
                about = words;
            } else if let Some(language) = line.strip_prefix("code ") {
                let text: Vec<_> = rest
                    .by_ref()
                    .take_while(|l| **l != "end")
                    .copied()
                    .collect();
                let text = text.join("\n");
                code.push(json!({ "title": "Body", "language": language, "text": text }));
            } else if line.starts_with("sets ") {
                steps.push(json!({ "when": "After", "text": line }));
            } else if let Some((name, value)) = line.split_once(": ") {
                rows.push(json!({ "name": name, "value": pieces(value) }));
            } else if let Some((word, address)) = line.split_once(' ') {
                (kind, head) = (word, pieces(address));
            }
        }
        let needs = lines
            .iter()
            .flat_map(|l| used(l))
            .filter(|name| !self.is_made(name));
        let mut first: Vec<_> = needs.filter_map(|name| self.maker(name)).collect();
        first.sort_unstable();
        first.dedup();
        first.retain(|l| *l != line);
        json!({
            "line": line, "title": lines[0], "about": about, "kind": kind, "head": head,
            "rows": rows, "steps": steps, "code": code, "first": first,
        })
    }

    /// The run of the mark, whose part `Runs` names what ran in this process.
    fn run(&self, all: &mut Vec<String>) -> Value {
        let card = self.cards.iter().find(|(line, _)| *line == self.mark);
        let lines = card.map_or(&[][..], |(_, lines)| lines);
        let title = lines.first().copied().unwrap_or("nothing");
        let fails = title.starts_with("fail");
        if !fails {
            all.extend(Self::sets(lines).map(str::to_owned));
        }
        all.push(format!("ran {title}"));
        let ran: Vec<_> = all.iter().filter_map(|l| l.strip_prefix("ran ")).collect();
        json!({
            "title": if fails { "401 Unauthorized" } else { "200 OK, 12 ms" },
            "state": if fails { "bad" } else { "good" },
            "parts": [{ "title": "Runs", "kind": "text", "text": ran.join(", ") }],
        })
    }
}

/// The names in `{{` and `}}`.
fn used(line: &str) -> impl Iterator<Item = &str> {
    let parts = line.split("{{").skip(1);
    parts.filter_map(|part| Some(part.split_once("}}")?.0))
}

fn pieces(text: &str) -> Value {
    let mut parts = text.split("{{");
    let mut all = vec![json!({ "text": parts.next().unwrap_or("") })];
    for (name, after) in parts.filter_map(|part| part.split_once("}}")) {
        all.push(json!({ "variable": name }));
        all.push(json!({ "text": after }));
    }
    all.retain(|piece| piece["text"] != "");
    all.into()
}

fn write_line(stdout: &mut io::Stdout, msg: &Value) {
    let _ = serde_json::to_writer(&mut *stdout, msg);
    let _ = stdout.write_all(b"\n");
    let _ = stdout.flush();
}

fn ask_host<R: BufRead>(
    lines: &mut io::Lines<R>,
    stdout: &mut io::Stdout,
    id: &str,
    method: &str,
    params: Value,
) -> Option<Value> {
    write_line(
        stdout,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }),
    );
    let line = lines.next()?.ok()?;
    serde_json::from_str(&line).ok()
}

fn handle_complete(params: &Value) -> Value {
    let text = params["text"].as_str().unwrap_or("");
    if text.starts_with("badcomplete") {
        return json!({ "items": [{ "label": "", "insert": "x" }] });
    }
    json!({
        "items": [{
            "label": "run",
            "insert": "run ",
            "about": "Run a demo line",
            "extra": 1
        }]
    })
}

fn handle_read(prefix: &str, params: &Value) -> Value {
    let text = params["text"].as_str().unwrap_or("");
    let mut marks = Vec::new();
    let mut colors = Vec::new();
    let mut problems = Vec::new();
    for (idx, line) in text.lines().enumerate() {
        let num = idx + 1;
        if let Some(rest) = line.strip_prefix("run ") {
            marks.push(json!({
                "line": num,
                "title": format!("{prefix}{}", rest.trim()),
                "extra": "ignored"
            }));
            colors.push(json!({
                "line": num,
                "start": 0,
                "end": 3,
                "kind": "keyword"
            }));
        } else if line.starts_with("badline ") {
            marks.push(json!({ "line": 0, "title": "zero" }));
            marks.push(json!({ "line": 999, "title": "past" }));
            colors.push(json!({ "line": num, "start": 5, "end": 2, "kind": "keyword" }));
            colors.push(json!({ "line": num, "start": 0, "end": 999, "kind": "keyword" }));
            colors.push(json!({ "line": num, "start": 0, "end": 3, "kind": "rainbow" }));
            problems.push(json!({ "line": 999, "level": "error", "message": "off" }));
            problems.push(json!({ "line": num, "level": "unknown", "message": "skip" }));
        } else if line.starts_with("pastline") {
            marks.push(json!({ "line": 99, "title": "past" }));
        } else if let Some(msg) = line.strip_prefix("warn ") {
            problems.push(json!({
                "line": num,
                "level": "warning",
                "message": msg.trim()
            }));
        }
    }
    json!({
        "marks": marks,
        "colors": colors,
        "problems": problems,
        "environments": true,
        "extraField": 123
    })
}

fn handle_run<R: BufRead>(
    prefix: &str,
    params: &Value,
    lines: &mut io::Lines<R>,
    stdout: &mut io::Stdout,
) -> Result<Value, String> {
    let mark = params["mark"].as_u64().ok_or("mark is not a line")? as usize;
    let text = params["text"].as_str().unwrap_or("");
    let arg = text
        .lines()
        .nth(mark - 1)
        .and_then(|l| l.strip_prefix("run "));
    let arg = arg.ok_or("no mark on that line")?.trim();
    let path = params["path"].as_str().unwrap_or("");
    let env = params.get("environment").cloned().unwrap_or(Value::Null);
    let pid = std::process::id();

    if arg == "hang" {
        let _ = ask_host(
            lines,
            stdout,
            "h-hang",
            "host/started",
            json!({ "pid": pid }),
        );
        // Wait until stdin closes or the process is killed on cancel.
        while lines.next().is_some() {}
        return Err("cancelled".into());
    }
    if arg == "spam" {
        for i in 0..70 {
            let Some(reply) = ask_host(
                lines,
                stdout,
                &format!("s-{i}"),
                "host/echo",
                json!({ "n": i }),
            ) else {
                return Err("host closed".into());
            };
            if reply.get("error").is_some() {
                let msg = reply["error"]["message"].as_str().unwrap_or("host error");
                return Err(msg.to_owned());
            }
        }
        return Ok(json!({ "title": "spam", "state": "good", "parts": [] }));
    }
    if arg == "flood" {
        // Asks without reading an answer, more than a pipe holds.
        for n in 0..32 {
            write_line(
                stdout,
                &json!({ "id": n, "method": "host/echo", "params": "x".repeat(200_000) }),
            );
        }
        let answers = lines.take(32).filter(|l| l.is_ok()).count();
        return Ok(json!({ "title": answers.to_string(), "state": "good", "parts": [] }));
    }
    if arg == "broken" {
        let _ = stdout.write_all(b"{not json\n");
        write_line(stdout, &json!({ "id": 1, "method": 5 }));
        let refused = lines.next().and_then(|l| l.ok()).unwrap_or_default();
        return Ok(json!({ "title": refused, "state": "odd", "parts": 7 }));
    }
    if arg == "big" {
        let mut parts = Vec::new();
        parts.push(json!({
            "title": "Huge",
            "kind": "text",
            "text": "a".repeat(600 * 1024)
        }));
        let rows: Vec<Value> = (0..1200)
            .map(|i| json!([format!("k{i}"), format!("v{i}")]))
            .collect();
        parts.push(json!({
            "title": "BigTable",
            "kind": "table",
            "columns": ["k", "v"],
            "rows": rows
        }));
        parts.push(json!({ "title": "Skip", "kind": "chart", "text": "nope" }));
        for i in 0..18 {
            parts.push(json!({ "title": format!("Extra{i}"), "kind": "text", "text": "x" }));
        }
        return Ok(json!({ "title": "big", "state": "good", "parts": parts }));
    }

    if arg == "clean" || arg == "once" {
        return Ok(json!({
            "title": format!("{prefix}{arg}"),
            "state": "good",
            "parts": [
                { "title": "Summary", "kind": "text", "text": "ok" },
                { "title": "Rows", "kind": "table", "columns": ["k", "v"], "rows": [["a", "1"]] }
            ]
        }));
    }
    if arg == "uneven" {
        return Ok(json!({
            "title": "uneven",
            "state": "good",
            "parts": [
                { "title": "Bad", "kind": "table", "columns": ["a", "b"], "rows": [["1", "2", "3"]] }
            ]
        }));
    }
    if arg == "test-host" {
        let envs =
            ask_host(lines, stdout, "h1", "host/environments", json!({})).ok_or("host closed")?;
        let sent = ask_host(
            lines,
            stdout,
            "h2",
            "host/send",
            json!({ "method": "GET", "url": "https://example.test" }),
        )
        .ok_or("host closed")?;
        let wrote = ask_host(
            lines,
            stdout,
            "h3",
            "host/private/write",
            json!({ "name": "saved.demo", "text": "run clean\n" }),
        )
        .ok_or("host closed")?;
        let listed =
            ask_host(lines, stdout, "h4", "host/private/list", json!({})).ok_or("host closed")?;
        let summary = json!({
            "envs": envs,
            "sent": sent,
            "wrote": wrote,
            "listed": listed,
        });
        if let Ok(out) = std::env::var("FAKE_FILES_HOST_OUT") {
            let _ = std::fs::write(out, summary.to_string());
        }
        return Ok(json!({
            "title": "host-checked",
            "state": "good",
            "parts": [
                { "title": "Host", "kind": "json", "text": summary.to_string() }
            ]
        }));
    }

    let reply = ask_host(
        lines,
        stdout,
        "h1",
        "host/echo",
        json!({ "arg": arg, "path": path, "environment": env, "pid": pid }),
    )
    .ok_or_else(|| "host closed".to_string())?;

    let (state, out_text) = if let Some(err) = reply.get("error").filter(|v| !v.is_null()) {
        (
            "warns",
            err["message"].as_str().unwrap_or("host error").to_owned(),
        )
    } else {
        ("good", reply["result"].to_string())
    };
    Ok(json!({
        "title": format!("{prefix}{arg}"),
        "state": state,
        "parts": [
            { "title": "Host", "kind": "text", "text": out_text },
            { "title": "Meta", "kind": "json", "text": format!("{{\"pid\":{pid}}}") },
            { "title": "Rows", "kind": "table", "columns": ["arg", "env"], "rows": [[arg, env]] },
            { "title": "Ignored", "kind": "chart", "text": "ignored" }
        ],
        "extraResult": true
    }))
}
