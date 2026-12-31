//! The tools of agents: `requests`, `send` and `save`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};

use super::State;
use super::parse::{Request, parse};
use super::run::{name_of, send};
use super::server::Host;
use crate::mcp_tool_result;

const MAX_REQUESTS: usize = 500;
const MAX_BODY: usize = 20 * 1024;

const HEADERS: [&str; 9] = [
    "content-type",
    "content-disposition",
    "location",
    "link",
    "retry-after",
    "www-authenticate",
    "x-ratelimit-remaining",
    "x-ratelimit-reset",
    "x-request-id",
];

pub fn list() -> Value {
    let text = |about: &str| json!({"type": "string", "description": about});
    json!([
        {
            "name": "requests",
            "description": "Lists the requests in the .http and .rest files of a repository, and the private ones. \
                            Secrets are written as {{name}} and are never shown.",
            "inputSchema": {
                "type": "object",
                "properties": {"path": text("The repository's folder or one file, absolute.")},
            },
            "annotations": {"readOnlyHint": true},
        },
        {
            "name": "send",
            "description": "Sends one HTTP request, from a file or given as text. \
                            Secrets are written as {{name}} and are never shown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file": text("An absolute path from `requests`, or the name of a private file."),
                    "name": text("The request's title in the file."),
                    "text": text("A request in the .http format, in place of a file."),
                    "path": text("With text or a private file name: the repository's folder, absolute."),
                    "environment": text("The environment that fills the names."),
                },
            },
        },
        {
            "name": "save",
            "description": "Saves requests to a private file, outside of git. \
                            Pass `replace: true` to write over a file that is there already. \
                            Secrets are written as {{name}} and are never shown.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": text("The file's name, as login.http."),
                    "text": text("Its text in the .http format."),
                    "path": text("The repository's folder, absolute."),
                    "replace": {
                        "type": "boolean",
                        "description": "Write over an existing private file of the same name.",
                    },
                },
                "required": ["name", "text"],
            },
        },
    ])
}

pub fn call(state: &mut State, host: &mut dyn Host, params: &Value) -> Value {
    let args = &params["arguments"];
    mcp_tool_result(match params["name"].as_str().unwrap_or_default() {
        "requests" => requests(host, args),
        "send" => send_one(state, host, args),
        "save" => save(host, args),
        name => Err(format!("Unknown tool {name}")),
    })
}

fn requests(host: &mut dyn Host, args: &Value) -> Result<String, String> {
    let mut notes = Vec::new();
    let target = name_of(&args["path"]);
    let mut files = match target.map(PathBuf::from) {
        Some(path) if path.is_file() => vec![requests_file(path)?],
        Some(path) => tracked(&path)?,
        None => {
            notes.push(
                "Give `path`, the repository's folder, for the requests in its files.".into(),
            );
            Vec::new()
        }
    };
    match private(host, target) {
        Ok(private) => files.extend(private.into_iter().map(|(_, path)| path)),
        Err(why) => notes.push(format!("Private requests cannot be listed: {why}")),
    }

    let mut lines = Vec::new();
    let mut left = MAX_REQUESTS;
    for file in files {
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let found = parse(&text).requests;
        if found.is_empty() {
            continue;
        }
        if left == 0 {
            notes.push(format!(
                "Only the first {MAX_REQUESTS} requests are listed."
            ));
            break;
        }
        lines.push(file.display().to_string());
        let shown = found.iter().take(left);
        lines.extend(shown.map(|r| format!("  {}: {} {}", r.title(), r.method, r.url())));
        left = left.saturating_sub(found.len());
    }
    if lines.is_empty() {
        lines.push("No requests found.".into());
    }
    lines.extend(notes);
    Ok(lines.join("\n"))
}

/// Agents are shown no other file, whatever a link is named.
fn requests_file(path: PathBuf) -> Result<PathBuf, String> {
    let real = fs::canonicalize(&path);
    let real = real.map_err(|why| format!("`{}` cannot be read: {why}", path.display()))?;
    let ending = real.extension().unwrap_or_default();
    match ["http", "rest"]
        .iter()
        .any(|own| ending.eq_ignore_ascii_case(own))
    {
        true => Ok(path),
        false => Err(format!(
            "`{}` is not an .http or .rest file",
            path.display()
        )),
    }
}

fn tracked(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .args(["--", "*.http", "*.rest"])
        .output()
        .map_err(|why| format!("git did not start: {why}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    let names = String::from_utf8_lossy(&out.stdout);
    let mut files: Vec<_> = names
        .split_terminator('\0')
        .map(|name| dir.join(name))
        .collect();
    // A file in a conflict is listed once for each of its sides.
    files.dedup();
    Ok(files)
}

fn private(host: &mut dyn Host, path: Option<&str>) -> Result<Vec<(String, PathBuf)>, String> {
    let params = match path {
        Some(path) => json!({"path": path}),
        None => json!({}),
    };
    let answer = host.call("host/private/list", params)?;
    let files = answer["files"].as_array().into_iter().flatten();
    Ok(files
        .filter_map(|f| Some((f["name"].as_str()?.to_owned(), f["path"].as_str()?.into())))
        .collect())
}

fn send_one(state: &mut State, host: &mut dyn Host, args: &Value) -> Result<String, String> {
    let (path, text) = match (name_of(&args["file"]), name_of(&args["text"])) {
        (Some(file), None) => {
            let path = find(host, file, name_of(&args["path"]))?;
            let text = fs::read_to_string(&path);
            (
                path,
                text.map_err(|why| format!("`{file}` cannot be read: {why}"))?,
            )
        }
        // A file that is not there, so that the folder is where the text's request stands.
        (None, Some(text)) => {
            let dir = name_of(&args["path"]).map(Path::new);
            let path = dir.map(|dir| dir.join("request.http")).unwrap_or_default();
            (path, text.to_owned())
        }
        _ => return Err("Give either `file` or `text`".into()),
    };
    let doc = parse(&text);
    let name = name_of(&args["name"]);
    let found: Vec<_> = doc
        .requests
        .iter()
        .filter(|r| name.is_none_or(|name| r.title() == name || r.name.as_deref() == Some(name)))
        .collect();
    let [request] = found[..] else {
        if let (true, Some(problem)) = (doc.requests.is_empty(), doc.problems.first()) {
            return Err(format!("Line {}: {}", problem.line, problem.text));
        }
        let titles: Vec<_> = doc.requests.iter().map(Request::title).collect();
        return Err(format!(
            "{} requests fit, `name` must be the title of one. There are: {}",
            found.len(),
            titles.join(", ")
        ));
    };
    let environment = name_of(&args["environment"]);
    let sent = send(state, host, &path, (&doc, request), environment)?;
    let mut text = sent.title();
    for [name, result] in sent.checks() {
        text += &format!("\n{name}: {result}");
    }
    let answer = match &sent.answer {
        Ok(answer) => answer,
        Err(why) if sent.checks().is_empty() => return Err(why.clone()),
        Err(why) => return Err(format!("{text}\n{why}")),
    };
    for name in HEADERS {
        if let Some(value) = answer.header(name) {
            text += &format!("\n{name}: {value}");
        }
    }
    Ok(format!("{text}\n\n{}", answer.body(MAX_BODY)))
}

fn find(host: &mut dyn Host, file: &str, dir: Option<&str>) -> Result<PathBuf, String> {
    let path = PathBuf::from(file);
    if path.is_absolute() {
        return requests_file(path);
    }
    private(host, dir)?
        .into_iter()
        .find(|(name, _)| *name == file || Path::new(name).file_stem() == Some(file.as_ref()))
        .map(|(_, path)| path)
        .ok_or_else(|| {
            format!("There is no private file `{file}`; give another one by its absolute path")
        })
}

fn save(host: &mut dyn Host, args: &Value) -> Result<String, String> {
    let name = name_of(&args["name"]).ok_or("Give a `name`")?;
    let text = args["text"].as_str().filter(|t| !t.trim().is_empty());
    let text = text.ok_or("Give a `text`")?;
    if name.contains(['/', '\\', ':']) || name.starts_with('.') {
        return Err("The name is a file's name, without a folder".into());
    }
    let name = match name.ends_with(".http") || name.ends_with(".rest") {
        true => name.to_owned(),
        false => format!("{name}.http"),
    };
    let path = name_of(&args["path"]);
    if !args["replace"].as_bool().unwrap_or(false)
        && let Some((existing, file)) = private(host, path)?
            .into_iter()
            .find(|(file, _)| file.eq_ignore_ascii_case(&name))
        && !(existing == name && fs::read_to_string(&file).ok().as_deref() == Some(text))
    {
        return Err(format!(
            "Private file `{existing}` already exists; pass `replace: true` to write over it."
        ));
    }
    let mut params = json!({"name": name, "text": text});
    if let Some(path) = path {
        params["path"] = json!(path);
    }
    let saved = host.call("host/private/write", params)?;
    Ok(format!("Saved {}", saved["path"].as_str().unwrap_or(&name)))
}
