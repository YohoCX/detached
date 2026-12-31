//! Resolves Windows `.cmd`/`.bat` shims (such as npm's) to the `.exe` or `node` + script they
//! start, so arguments with line breaks never go through `cmd.exe`.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::env::{Env, which};
use crate::proc::pty::CommandBuilder;

/// Executable and leading arguments to run a CLI (empty `args` unless resolved from a shim).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl CliCommand {
    pub fn direct(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
        }
    }

    pub fn into_parts(
        mut self,
        extra: impl IntoIterator<Item = OsString>,
    ) -> (PathBuf, Vec<OsString>) {
        self.args.extend(extra);
        (self.program, self.args)
    }

    pub fn builder(&self) -> CommandBuilder {
        let mut cmd = CommandBuilder::new(&self.program);
        cmd.args(&self.args);
        cmd
    }

    /// File to stat when checking whether the CLI changed on disk.
    pub fn stamp_path(&self) -> &Path {
        self.args
            .iter()
            .rev()
            .find_map(|a| {
                let p = Path::new(a);
                is_js_script(p).then_some(p)
            })
            .unwrap_or(&self.program)
    }
}

/// What a `.cmd`/`.bat` shim invokes once parsed from its text or sibling `node_modules`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShimTarget {
    Exe {
        program: PathBuf,
        args: Vec<String>,
    },
    Node {
        node: Option<PathBuf>,
        before: Vec<String>,
        script: PathBuf,
        after: Vec<String>,
    },
}

pub fn is_batch_shim(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
}

fn is_js_script(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        e.eq_ignore_ascii_case("js")
            || e.eq_ignore_ascii_case("mjs")
            || e.eq_ignore_ascii_case("cjs")
    })
}

fn is_js_name(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
}

fn is_exe_name(raw: &str) -> bool {
    raw.to_ascii_lowercase().ends_with(".exe")
}

fn basename_lower(raw: &str) -> String {
    raw.rsplit(['\\', '/'])
        .next()
        .unwrap_or(raw)
        .to_ascii_lowercase()
}

fn is_node_prog(raw: &str) -> bool {
    matches!(basename_lower(raw).as_str(), "node" | "node.exe")
}

fn is_shell_exe(raw: &str) -> bool {
    matches!(
        basename_lower(raw).as_str(),
        "cmd.exe" | "powershell.exe" | "pwsh.exe"
    )
}

fn is_abs_any(raw: &str) -> bool {
    let b = raw.as_bytes();
    raw.starts_with('/')
        || raw.starts_with('\\')
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

fn join_rel(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in rel.split(['\\', '/']) {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    out
}

fn strip_dp0(raw: &str) -> Option<&str> {
    let head = raw.get(..5)?;
    (head.eq_ignore_ascii_case("%dp0%") || head.eq_ignore_ascii_case("%~dp0")).then(|| &raw[5..])
}

fn expand_dp0(raw: &str, shim_dir: &Path) -> Option<PathBuf> {
    if let Some(rest) = strip_dp0(raw) {
        return (!rest.contains('%')).then(|| join_rel(shim_dir, rest));
    }
    (!raw.contains('%') && is_abs_any(raw)).then(|| PathBuf::from(raw))
}

fn expand_arg(raw: &str, shim_dir: &Path) -> Option<String> {
    if strip_dp0(raw).is_some() {
        return Some(expand_dp0(raw, shim_dir)?.to_string_lossy().into_owned());
    }
    (!raw.contains('%')).then(|| raw.to_string())
}

fn split_commands(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut in_quotes = false;
    let mut start = 0;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '&' | '|' if !in_quotes => {
                let seg = line[start..i].trim();
                if !seg.is_empty() {
                    parts.push(seg);
                }
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    let tail = line[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

fn tokenize(segment: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = segment.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '^' if !in_quotes => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            c if c.is_whitespace() && !in_quotes => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn is_arg_forwarder(tok: &str) -> bool {
    tok == "%*" || (tok.len() == 2 && tok.starts_with('%') && tok.as_bytes()[1].is_ascii_digit())
}

fn parse_node(node: Option<PathBuf>, rest: &[String], shim_dir: &Path) -> Option<ShimTarget> {
    let idx = rest.iter().position(|t| is_js_name(t))?;
    let script = expand_dp0(&rest[idx], shim_dir)?;
    let before = rest[..idx]
        .iter()
        .map(|a| expand_arg(a, shim_dir))
        .collect::<Option<Vec<_>>>()?;
    let after = rest[idx + 1..]
        .iter()
        .map(|a| expand_arg(a, shim_dir))
        .collect::<Option<Vec<_>>>()?;
    Some(ShimTarget::Node {
        node,
        before,
        script,
        after,
    })
}

fn set_prog_exe(text: &str, shim_dir: &Path) -> Option<PathBuf> {
    text.lines().rev().find_map(|line| {
        let trimmed = line.trim().trim_start_matches('@').trim();
        let (verb, rest) = trimmed.split_once(char::is_whitespace)?;
        if !verb.eq_ignore_ascii_case("set") {
            return None;
        }
        let (k, v) = rest.trim().trim_matches('"').split_once('=')?;
        if !k.trim().eq_ignore_ascii_case("_prog") {
            return None;
        }
        let v = v.trim().trim_matches('"');
        if !is_exe_name(v) || is_node_prog(v) || is_shell_exe(v) {
            return None;
        }
        expand_dp0(v, shim_dir)
    })
}

/// Parses a Windows `.cmd`/`.bat` shim's text relative to `shim_dir` without touching the disk.
pub fn parse_cmd_shim(text: &str, shim_dir: &Path) -> Option<ShimTarget> {
    for raw in text.lines().rev() {
        let line = raw.trim();
        if line.is_empty() || line == ")" || line.starts_with("::") {
            continue;
        }
        for segment in split_commands(line).into_iter().rev() {
            let mut tokens = tokenize(segment);
            while tokens.last().is_some_and(|t| is_arg_forwarder(t)) {
                tokens.pop();
            }
            let Some(first) = tokens.first() else {
                continue;
            };
            let cmd = first.trim_start_matches('@');
            if cmd.is_empty() {
                continue;
            }
            let lower = cmd.to_ascii_lowercase();
            if matches!(
                lower.as_str(),
                "rem"
                    | "echo"
                    | "if"
                    | "else"
                    | "set"
                    | "setlocal"
                    | "endlocal"
                    | "goto"
                    | "call"
                    | "exit"
                    | "title"
                    | "cls"
                    | "pause"
            ) {
                continue;
            }
            let rest = &tokens[1..];
            if lower == "%_prog%" {
                if let Some(target) = parse_node(None, rest, shim_dir) {
                    return Some(target);
                }
                if let Some(program) = set_prog_exe(text, shim_dir)
                    && let Some(args) = rest
                        .iter()
                        .map(|a| expand_arg(a, shim_dir))
                        .collect::<Option<Vec<_>>>()
                {
                    return Some(ShimTarget::Exe { program, args });
                }
                continue;
            }
            if is_node_prog(cmd) {
                let explicit = if cmd.contains('\\') || cmd.contains('/') || cmd.contains('%') {
                    let Some(p) = expand_dp0(cmd, shim_dir) else {
                        continue;
                    };
                    Some(p)
                } else {
                    None
                };
                if let Some(target) = parse_node(explicit, rest, shim_dir) {
                    return Some(target);
                }
                continue;
            }
            if is_exe_name(cmd) && !is_shell_exe(cmd) {
                let Some(program) = expand_dp0(cmd, shim_dir) else {
                    continue;
                };
                let Some(args) = rest
                    .iter()
                    .map(|a| expand_arg(a, shim_dir))
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                return Some(ShimTarget::Exe { program, args });
            }
        }
    }
    None
}

fn package_bin(pkg_dir: &Path, bin_name: &str) -> Option<ShimTarget> {
    let raw = fs::read_to_string(pkg_dir.join("package.json")).ok()?;
    let json: Value = serde_json::from_str(&raw).ok()?;
    let rel = match &json["bin"] {
        Value::String(rel) => {
            let pkg_name = json["name"].as_str()?;
            let unscoped = pkg_name.rsplit('/').next().unwrap_or(pkg_name);
            unscoped
                .eq_ignore_ascii_case(bin_name)
                .then_some(rel.as_str())?
        }
        Value::Object(map) => map
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(bin_name))?
            .1
            .as_str()?,
        _ => return None,
    };
    if rel.is_empty() || is_abs_any(rel) {
        return None;
    }
    let path = join_rel(pkg_dir, rel);
    if !path.starts_with(pkg_dir) {
        return None;
    }
    if is_exe_name(rel) && !is_shell_exe(rel) {
        Some(ShimTarget::Exe {
            program: path,
            args: Vec::new(),
        })
    } else if is_js_name(rel) {
        Some(ShimTarget::Node {
            node: None,
            before: Vec::new(),
            script: path,
            after: Vec::new(),
        })
    } else {
        None
    }
}

/// Fallback when a shim's text cannot be parsed: looks up `bin` in sibling `node_modules`.
fn from_package_folder(shim_path: &Path) -> Option<ShimTarget> {
    let shim_dir = shim_path.parent()?;
    let bin_name = shim_path.file_stem()?.to_str()?;
    let modules = shim_dir.join("node_modules");
    let entries = fs::read_dir(&modules).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let is_scope = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.starts_with('@'));
        if is_scope {
            for scoped in fs::read_dir(&path).into_iter().flatten().flatten() {
                if scoped.path().is_dir()
                    && let Some(target) = package_bin(&scoped.path(), bin_name)
                {
                    return Some(target);
                }
            }
        } else if let Some(target) = package_bin(&path, bin_name) {
            return Some(target);
        }
    }
    None
}

fn resolve_target(
    target: ShimTarget,
    shim_dir: &Path,
    find_node: impl Fn() -> Option<PathBuf>,
) -> Option<CliCommand> {
    match target {
        ShimTarget::Exe { program, args } => program.is_file().then(|| CliCommand {
            program,
            args: args.into_iter().map(OsString::from).collect(),
        }),
        ShimTarget::Node {
            node,
            before,
            script,
            after,
        } => {
            if !script.is_file() {
                return None;
            }
            let beside = || {
                let candidate = shim_dir.join("node.exe");
                candidate.is_file().then_some(candidate)
            };
            let program = node
                .filter(|p| p.is_file() && !is_batch_shim(p))
                .or_else(beside)
                .or_else(|| find_node().filter(|p| !is_batch_shim(p)))?;
            let mut args: Vec<OsString> = before.into_iter().map(OsString::from).collect();
            args.push(script.into_os_string());
            args.extend(after.into_iter().map(OsString::from));
            Some(CliCommand { program, args })
        }
    }
}

/// Resolves a `.cmd`/`.bat` shim on disk to a directly runnable program and leading arguments.
pub fn resolve_shim(shim_path: &Path, env: &Env) -> Option<CliCommand> {
    let shim_dir = shim_path.parent()?;
    let target = fs::read_to_string(shim_path)
        .ok()
        .and_then(|text| parse_cmd_shim(&text, shim_dir))
        .or_else(|| from_package_folder(shim_path))?;
    resolve_target(target, shim_dir, || which("node", &env.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_npm_pnpm_legacy_and_direct_exe_shims_from_text() {
        let dir = Path::new("/npm");

        let npm = "\
@ECHO off\r\n\
GOTO start\r\n\
:find_dp0\r\n\
SET dp0=%~dp0\r\n\
EXIT /b\r\n\
:start\r\n\
SETLOCAL\r\n\
CALL :find_dp0\r\n\
IF EXIST \"%dp0%\\node.exe\" (\r\n\
  SET \"_prog=%dp0%\\node.exe\"\r\n\
) ELSE (\r\n\
  SET \"_prog=node\"\r\n\
  SET PATHEXT=%PATHEXT:;.JS;=;%\r\n\
)\r\n\
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & \"%_prog%\"  \"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n";
        assert_eq!(
            parse_cmd_shim(npm, dir),
            Some(ShimTarget::Node {
                node: None,
                before: vec![],
                script: dir.join("node_modules/@anthropic-ai/claude-code/cli.js"),
                after: vec![],
            })
        );

        let legacy = "\
@IF EXIST \"%~dp0\\node.exe\" (\r\n\
  \"%~dp0\\node.exe\"  \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n\
) ELSE (\r\n\
  @SETLOCAL\r\n\
  @SET PATHEXT=%PATHEXT:;.JS;=;%\r\n\
  node  \"%~dp0\\node_modules\\@openai\\codex\\bin\\codex.js\" %*\r\n\
)\r\n";
        assert_eq!(
            parse_cmd_shim(legacy, dir),
            Some(ShimTarget::Node {
                node: None,
                before: vec![],
                script: dir.join("node_modules/@openai/codex/bin/codex.js"),
                after: vec![],
            })
        );

        let with_flags =
            "\"%_prog%\" --no-warnings \"%dp0%\\node_modules\\pkg\\bin\\run.mjs\" serve %*\r\n";
        assert_eq!(
            parse_cmd_shim(with_flags, dir),
            Some(ShimTarget::Node {
                node: None,
                before: vec!["--no-warnings".into()],
                script: dir.join("node_modules/pkg/bin/run.mjs"),
                after: vec!["serve".into()],
            })
        );

        let scoop =
            "@rem generated by scoop\r\n@\"%~dp0\\..\\apps\\claude\\current\\claude.exe\"  %*\r\n";
        assert_eq!(
            parse_cmd_shim(scoop, Path::new("/scoop/shims")),
            Some(ShimTarget::Exe {
                program: PathBuf::from("/scoop/apps/claude/current/claude.exe"),
                args: vec![],
            })
        );

        let abs_exe = "@\"C:\\Program Files\\Agent\\claude.exe\" --flag %*\r\n";
        assert_eq!(
            parse_cmd_shim(abs_exe, dir),
            Some(ShimTarget::Exe {
                program: PathBuf::from(r"C:\Program Files\Agent\claude.exe"),
                args: vec!["--flag".into()],
            })
        );

        let explicit_node = "\"%~dp0\\node.exe\" \"%~dp0\\node_modules\\my pkg\\cli.cjs\" %*\r\n";
        assert_eq!(
            parse_cmd_shim(explicit_node, dir),
            Some(ShimTarget::Node {
                node: Some(dir.join("node.exe")),
                before: vec![],
                script: dir.join("node_modules/my pkg/cli.cjs"),
                after: vec![],
            })
        );

        let prog_exe = "@SET \"_prog=%dp0%\\vendor\\codex.exe\"\r\n\"%_prog%\" %*\r\n";
        assert_eq!(
            parse_cmd_shim(prog_exe, dir),
            Some(ShimTarget::Exe {
                program: dir.join("vendor/codex.exe"),
                args: vec![],
            })
        );
    }

    #[test]
    fn refuses_unreadable_shell_or_unexpanded_shims() {
        let dir = Path::new("/npm");
        for bad in [
            "",
            "@echo 2.1.400 (claude)\r\n",
            "@ping -n 60 127.0.0.1 >nul\r\n",
            "\"C:\\Windows\\System32\\cmd.exe\" /c claude %*\r\n",
            "\"%UNKNOWN%\\claude.exe\" %*\r\n",
            "node cli.js %*\r\n",
            "\"%_prog%\" %*\r\n",
        ] {
            assert_eq!(parse_cmd_shim(bad, dir), None, "{bad:?}");
        }
    }

    #[test]
    fn resolves_shim_with_sibling_node_and_package_folder_fallback() {
        let dir = tempfile::tempdir().unwrap();
        let npm = dir.path().join("npm");
        let pkg = join_rel(&npm, "node_modules/@anthropic-ai/claude-code");
        fs::create_dir_all(&pkg).unwrap();
        let script = pkg.join("cli.js");
        fs::write(&script, "// cli\n").unwrap();
        let node = npm.join("node.exe");
        fs::write(&node, "").unwrap();

        let shim = npm.join("claude.cmd");
        let text = concat!(
            "endLocal & \"%_prog%\" ",
            "\"%dp0%\\node_modules\\@anthropic-ai\\claude-code\\cli.js\" %*\r\n",
        );
        fs::write(&shim, text).unwrap();
        let resolved = resolve_shim(&shim, &Env::default()).unwrap();
        assert_eq!(resolved.program, node);
        assert_eq!(resolved.args, vec![script.clone().into_os_string()]);
        assert_eq!(resolved.stamp_path(), script.as_path());

        // Unparseable shim falls back to sibling node_modules package.json bin entry.
        fs::write(&shim, "@echo custom wrapper\r\n").unwrap();
        assert_eq!(resolve_shim(&shim, &Env::default()), None);
        fs::write(
            pkg.join("package.json"),
            r#"{"name":"@anthropic-ai/claude-code","bin":{"claude":"./cli.js"}}"#,
        )
        .unwrap();
        let fallback = resolve_shim(&shim, &Env::default()).unwrap();
        assert_eq!(fallback.program, node);
        assert_eq!(fallback.args, vec![script.into_os_string()]);

        // Missing target script fails cleanly even when shim parses.
        fs::remove_file(pkg.join("cli.js")).unwrap();
        assert_eq!(resolve_shim(&shim, &Env::default()), None);
    }
}
