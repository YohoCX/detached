use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use super::schema::{
    Binary, HOOK_EVENTS, MIN_POLL_SECS, MIN_SCHEDULE_SECS, Manifest, SettingKind, SettingValue, Tab,
};
use super::{catalog, mcp, other};
use crate::error::Result;
use crate::store::{Files, Links};

pub(super) const MAX_FILE_EXTENSIONS: usize = 32;
pub(super) const MAX_FILE_EXT_LEN: usize = 12;

pub(super) fn needs_consent(m: &Manifest, files: &Files, links: &Links) -> bool {
    m.commands().next().is_some()
        || !m.files.is_empty()
        || files.keys().chain(links.keys()).any(|path| {
            matches!(
                path.components().next(),
                Some(Component::Normal(s))
                    if s.eq_ignore_ascii_case("skills") || s.eq_ignore_ascii_case("playbooks")
            )
        })
}

pub(super) fn consent_files(files: &Files, links: &Links) -> (Vec<String>, Vec<String>) {
    let mut skills = BTreeSet::new();
    let mut playbooks = BTreeSet::new();
    for path in files.keys().chain(links.keys()) {
        let Some(Component::Normal(first)) = path.components().next() else {
            continue;
        };
        let target = if first.eq_ignore_ascii_case("skills") {
            &mut skills
        } else if first.eq_ignore_ascii_case("playbooks") {
            &mut playbooks
        } else {
            continue;
        };
        let rel = path
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        target.insert(rel);
    }
    (
        skills.into_iter().collect(),
        playbooks.into_iter().collect(),
    )
}

pub(super) fn manifest_to_install(files: &Files, links: &Links) -> Result<Manifest> {
    let m = manifest(files, links)?;
    if let Some(msg) = m.tracker_warning() {
        return Err(other(msg));
    }
    Ok(m)
}

pub(super) fn manifest(files: &Files, links: &Links) -> Result<Manifest> {
    let text = files.get(Path::new("plugin.toml"));
    let text = text.ok_or_else(|| other("No plugin.toml in the folder"))?;
    let text = std::str::from_utf8(text).map_err(|_| other("plugin.toml is not UTF-8"))?;
    let bad = |e: toml::de::Error| other(format!("plugin.toml: {}", e.message()));
    let raw: toml::Table = toml::from_str(text).map_err(bad)?;
    let version = match raw.get("detached").and_then(toml::Value::as_integer) {
        Some(v @ 1..=3) => v,
        Some(4..) => return Err(other("This plugin needs a newer Detached")),
        _ => return Err(other("plugin.toml needs detached = 1, 2 or 3")),
    };
    let m: Manifest = toml::from_str(text).map_err(bad)?;
    if let Some(t) = &m.tracker
        && t.run.is_none()
    {
        return Err(other("[tracker] needs run"));
    }
    if version < 2 && (m.mcp.is_some() || m.docs.is_some() || !m.secrets.is_empty()) {
        return Err(other("[mcp], [docs] and [[secrets]] require detached = 2"));
    }
    if let Some(profile) = m.worktree.as_ref().and_then(|w| w.profile.as_deref()) {
        crate::secrets::check_profile(profile)?;
    }
    let has = |rel: &Path| files.contains_key(rel) || links.contains_key(rel);
    id(&m.id)?;
    let mut tabs = BTreeSet::new();
    for t in &m.tabs {
        id(&t.id)?;
        if !tabs.insert(&t.id) {
            return Err(other(format!("Two tabs are {}", t.id)));
        }
        check_tab(t)?;
    }
    let mut global_actions = BTreeSet::new();
    for a in &m.actions {
        id(&a.id)?;
        if !global_actions.insert(&a.id) {
            return Err(other(format!("Two actions are {}", a.id)));
        }
        if tabs.contains(&a.id) {
            return Err(other(format!("Action {} has the same id as a tab", a.id)));
        }
    }
    let mut schedules = BTreeSet::new();
    for s in &m.schedules {
        id(&s.id)?;
        if !schedules.insert(&s.id) {
            return Err(other(format!("Two schedules are {}", s.id)));
        }
        if s.every_secs < MIN_SCHEDULE_SECS {
            return Err(other(format!(
                "Schedule {}: every_secs must be at least {MIN_SCHEDULE_SECS}",
                s.id
            )));
        }
    }
    if m.detached < 2 && !m.hooks.is_empty() {
        return Err(other("Hooks need detached = 2"));
    }
    let mut hooks = BTreeSet::new();
    for h in &m.hooks {
        id(&h.id)?;
        if !hooks.insert(&h.id) {
            return Err(other(format!("Two hooks are {}", h.id)));
        }
        if h.on.is_empty() {
            return Err(other(format!("Hook {} needs at least one event", h.id)));
        }
        for ev in &h.on {
            if !HOOK_EVENTS.contains(&ev.as_str()) {
                return Err(other(format!("Hook {}: unknown event {ev}", h.id)));
            }
        }
    }
    if !m.binary.is_empty() && m.mcp.as_ref().is_some_and(|mcp| !mcp.binary.is_empty()) {
        return Err(other(
            "Set [binary.<target>] or [mcp.binary.<target>], not both",
        ));
    }
    check_binaries("binary", &m.binary)?;
    let has_binary = !m.binaries().is_empty();
    for argv in m.commands() {
        let program = argv.first().ok_or_else(|| other("A command is empty"))?;
        if program == "{binary}" {
            if !has_binary {
                return Err(other("{binary} requires [binary.<target>]"));
            }
            continue;
        }
        if program.contains('{') {
            return Err(other(format!(
                "{program}: a program cannot be a placeholder"
            )));
        }
        if bare(program) {
            continue;
        }
        let rel = inside(program)?;
        if cfg!(windows)
            && !rel
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(other(format!(
                "{program}: on Windows a program in the folder is an .exe"
            )));
        }
        if !has(&rel) {
            return Err(other(format!("{program} is not in the plugin's folder")));
        }
    }
    for theme in &m.themes {
        if !has(&inside(theme)?) {
            return Err(other(format!("{theme} is not in the plugin's folder")));
        }
    }
    let mut secret_names = BTreeSet::new();
    for secret in &m.secrets {
        crate::secrets::check_var_name(&secret.name)?;
        if secret.name.to_ascii_uppercase().starts_with("DETACHED_") {
            return Err(other(format!(
                "{}: plugin secrets cannot start with DETACHED_",
                secret.name
            )));
        }
        if !secret_names.insert(&secret.name) {
            return Err(other(format!("Two secrets are {}", secret.name)));
        }
        if secret.default.as_deref().is_some_and(|d| d.contains('\0')) {
            return Err(other(format!("{} contains a NUL byte.", secret.name)));
        }
    }
    let mut keys = BTreeSet::new();
    for s in &m.settings {
        setting_key(&s.key)?;
        if !keys.insert(&s.key) {
            return Err(other(format!("Two settings are {}", s.key)));
        }
        if s.title.trim().is_empty() {
            return Err(other(format!("Setting {} needs a title", s.key)));
        }
        match s.kind {
            SettingKind::String => {
                if !s.options.is_empty() {
                    return Err(other(format!("Setting {} cannot have options", s.key)));
                }
                if matches!(s.default, Some(SettingValue::Bool(_))) {
                    return Err(other(format!("Setting {} default must be a string", s.key)));
                }
            }
            SettingKind::Bool => {
                if !s.options.is_empty() {
                    return Err(other(format!("Setting {} cannot have options", s.key)));
                }
                if matches!(s.default, Some(SettingValue::String(_))) {
                    return Err(other(format!(
                        "Setting {} default must be a boolean",
                        s.key
                    )));
                }
            }
            SettingKind::Enum => {
                if s.options.is_empty() {
                    return Err(other(format!("Setting {} needs options", s.key)));
                }
                let mut opts = BTreeSet::new();
                for o in &s.options {
                    if o.is_empty() {
                        return Err(other(format!("Setting {} has an empty option", s.key)));
                    }
                    if !opts.insert(o) {
                        return Err(other(format!("Setting {} repeats option {o}", s.key)));
                    }
                }
                if let Some(d) = &s.default
                    && !s.accepts(d)
                {
                    return Err(other(format!(
                        "Setting {} default must be one of its options",
                        s.key
                    )));
                }
            }
        }
    }
    if let Some(mcp) = &m.mcp {
        if let Some(prefix) = &mcp.prefix
            && (!valid(prefix) || prefix.len() > mcp::MAX_PREFIX)
        {
            return Err(other(format!(
                "{prefix:?} is not an MCP prefix: a-z, 0-9 and -, at most {}",
                mcp::MAX_PREFIX
            )));
        }
        check_runner(&mcp.run, "[mcp]")?;
        let prefix = m.mcp_prefix();
        if let Some(tools) = &mcp.tools {
            for tool in tools {
                if tool.is_empty() {
                    return Err(other("An [mcp] tools entry cannot be empty"));
                }
                mcp::check_exposed_name(prefix, tool)?;
            }
        }
        for tool in &mcp.always_confirm {
            if tool.is_empty() {
                return Err(other("An [mcp] always_confirm entry cannot be empty"));
            }
        }
        check_binaries("mcp.binary", &mcp.binary)?;
    }
    check_docs_and_files(&m, version)?;
    Ok(m)
}

fn check_tab(t: &Tab) -> Result<()> {
    if t.source.is_some() == t.tui.is_some() {
        return Err(other(format!("Tab {} needs one of source and tui", t.id)));
    }
    if t.tui.is_some()
        && !(t.columns.is_empty()
            && t.actions.is_empty()
            && t.detail.is_none()
            && t.url.is_none()
            && t.poll_secs.is_none())
    {
        return Err(other(format!(
            "Tab {}: a TUI has no columns, actions, detail, url or poll_secs",
            t.id
        )));
    }
    if t.detail.as_deref().is_some_and(|f| f.trim().is_empty()) {
        return Err(other(format!("Tab {}: detail field cannot be empty", t.id)));
    }
    if t.url.as_deref().is_some_and(|f| f.trim().is_empty()) {
        return Err(other(format!("Tab {}: url field cannot be empty", t.id)));
    }
    if let Some(secs) = t.poll_secs
        && secs < MIN_POLL_SECS
    {
        return Err(other(format!(
            "Tab {}: poll_secs must be at least {MIN_POLL_SECS}",
            t.id
        )));
    }
    if let Some(problem) = t.icon_problem() {
        return Err(other(problem));
    }
    let mut actions = BTreeSet::new();
    for a in &t.actions {
        id(&a.id)?;
        if !actions.insert(&a.id) {
            return Err(other(format!("Tab {} has two actions {}", t.id, a.id)));
        }
    }
    Ok(())
}

fn check_docs_and_files(m: &Manifest, version: i64) -> Result<()> {
    if let Some(docs) = &m.docs {
        if let Some(run) = &docs.run {
            check_runner(run, "[docs]")?;
        } else if m.mcp.is_none() {
            return Err(other("[docs] needs run or an [mcp] server"));
        }
    }
    if m.files.is_empty() {
        return Ok(());
    }
    if version < 3 {
        return Err(other("[[files]] requires detached = 3"));
    }
    let mut total_exts = 0usize;
    for f in &m.files {
        if f.extensions.is_empty() && f.names.is_empty() {
            return Err(other("[[files]] needs at least one extension or name"));
        }
        total_exts += f.extensions.len();
        if total_exts > MAX_FILE_EXTENSIONS {
            return Err(other(format!(
                "[[files]] can list at most {MAX_FILE_EXTENSIONS} extensions in all"
            )));
        }
        for ext in &f.extensions {
            if !valid_file_ext(ext) {
                return Err(other(format!(
                    "{ext:?} is not a file extension: a-z and 0-9, 1 to {MAX_FILE_EXT_LEN} chars"
                )));
            }
        }
        for name in &f.names {
            if !valid_file_name(name) {
                return Err(other(format!(
                    "{name:?} is not a file name: non-empty with no slashes"
                )));
            }
        }
        if let Some(private) = &f.private
            && !valid_file_name(private)
        {
            return Err(other(format!(
                "{private:?} is not a private name: non-empty with no slashes"
            )));
        }
        if let Some(run) = &f.run {
            check_runner(run, "[[files]]")?;
        } else if m.mcp.is_none() {
            return Err(other("[[files]] needs run or an [mcp] server"));
        }
    }
    Ok(())
}

pub(super) fn valid_file_ext(ext: &str) -> bool {
    (1..=MAX_FILE_EXT_LEN).contains(&ext.len())
        && ext
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

pub(super) fn valid_file_name(name: &str) -> bool {
    !matches!(name.trim(), "" | "." | "..")
        && !name.contains(|c: char| matches!(c, '/' | '\\') || c.is_control())
}

fn check_binaries(section: &str, binaries: &BTreeMap<String, Binary>) -> Result<()> {
    for (target, bin) in binaries {
        if target.is_empty() {
            return Err(other(format!("A [{section}] target cannot be empty")));
        }
        if bin.url.is_empty() {
            return Err(other(format!("[{section}.{target}] needs a url")));
        }
        if bin.size == 0 {
            return Err(other(format!("[{section}.{target}] needs a non-zero size")));
        }
        if !catalog::is_valid_sha256(&bin.sha256) {
            return Err(other(format!(
                "[{section}.{target}] needs a 64-char hex sha256"
            )));
        }
    }
    Ok(())
}

pub(super) fn check_runner(argv: &[String], section: &str) -> Result<()> {
    let stem = argv
        .first()
        .and_then(|p| Path::new(p).file_stem())
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    if stem.eq_ignore_ascii_case("uvx") {
        let pkg = runner_pkg(
            &argv[1..],
            &["--from"],
            &[
                "--with",
                "--python",
                "-p",
                "--directory",
                "--index-url",
                "--extra-index-url",
            ],
        );
        let pinned = pkg.is_some_and(|s| {
            s.split_once("==")
                .is_some_and(|(n, v)| !n.is_empty() && !v.is_empty() && !v.contains('*'))
        });
        if !pinned {
            let base = pkg
                .and_then(|p| p.split(['=', '<', '>', '!', '~']).next())
                .filter(|n| !n.is_empty())
                .unwrap_or("package");
            return Err(other(format!(
                "Pin the uvx package version in {section} run (e.g. {base}==<version>)"
            )));
        }
    } else if stem.eq_ignore_ascii_case("npx") {
        let pkg = runner_pkg(&argv[1..], &["-p", "--package"], &["-c", "--call"]);
        let pinned = pkg.is_some_and(|s| {
            s.rsplit_once('@')
                .is_some_and(|(n, v)| !n.is_empty() && is_pinned_semver(v))
        });
        if !pinned {
            let base = pkg
                .map(|p| match p.rsplit_once('@') {
                    Some((n, _)) if !n.is_empty() => n,
                    _ => p,
                })
                .filter(|n| !n.is_empty() && *n != "@")
                .unwrap_or("package");
            return Err(other(format!(
                "Pin the npx package version in {section} run (e.g. {base}@<version>)"
            )));
        }
    }
    Ok(())
}

fn is_pinned_semver(v: &str) -> bool {
    let core = v.split_once(['-', '+']).map_or(v, |(c, _)| c);
    let mut parts = core.split('.');
    let digits =
        |p: Option<&str>| p.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
    digits(parts.next())
        && digits(parts.next())
        && digits(parts.next())
        && parts.next().is_none()
        && !v
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'|' | b'<' | b'>' | b'*'))
}

fn runner_pkg<'a>(args: &'a [String], pkg_flags: &[&str], value_flags: &[&str]) -> Option<&'a str> {
    let mut positional = None;
    let mut i = 0;
    let mut end_opts = false;
    while i < args.len() {
        let arg = args[i].as_str();
        if !end_opts && arg == "--" {
            end_opts = true;
            i += 1;
            continue;
        }
        if !end_opts {
            if let Some(val) = pkg_flags
                .iter()
                .find_map(|f| arg.strip_prefix(&format!("{f}=")))
            {
                return Some(val);
            }
            if pkg_flags.contains(&arg) {
                return args.get(i + 1).map(String::as_str);
            }
            if value_flags.contains(&arg) {
                i += 2;
                continue;
            }
            if arg.starts_with('-') {
                i += 1;
                continue;
            }
        }
        positional.get_or_insert(arg);
        i += 1;
    }
    positional
}

pub(crate) fn setting_key(k: &str) -> Result<()> {
    let mut bytes = k.bytes();
    let ok = (1..=40).contains(&k.len())
        && bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    match ok {
        true => Ok(()),
        false => Err(other(format!(
            "{k:?} is not a setting key: a-z, 0-9 and _, starting with a-z, at most 40"
        ))),
    }
}

pub(crate) fn id(id: &str) -> Result<()> {
    match valid(id) {
        true => Ok(()),
        false => Err(other(format!(
            "{id:?} is not an id: a-z, 0-9 and -, at most 40"
        ))),
    }
}

pub(crate) fn valid(id: &str) -> bool {
    let char = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=40).contains(&id.len()) && id.bytes().all(char)
}

pub(super) fn bare(program: &str) -> bool {
    Path::new(program).file_name() == Some(program.as_ref())
}

/// `path` relative to the plugin's folder, which it may not leave.
pub(super) fn inside(path: &str) -> Result<PathBuf> {
    let mut rel = PathBuf::new();
    for c in Path::new(path).components() {
        match c {
            Component::Normal(c) => rel.push(c),
            Component::CurDir => {}
            _ => return Err(other(format!("{path} leaves the plugin's folder"))),
        }
    }
    Ok(rel)
}
