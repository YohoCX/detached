use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::super::mcp;
use super::super::{
    Binary, DaemonDef, GlobalAction, HOOK_EVENTS, Hook, MAX_FILE_EXT_LEN, MAX_FILE_EXTENSIONS,
    MIN_POLL_SECS, MIN_SCHEDULE_SECS, Manifest, Schedule, Secret, SettingDef, SettingKind,
    SettingValue, Tab, Worktree, bare, check_runner, id, inside, setting_key, valid,
    valid_file_ext, valid_file_name,
};
use super::{Problem, has_path, push};
use crate::store::{Files, Links};

pub(super) fn check_version(raw: &toml::Table, problems: &mut Vec<Problem>) -> Option<i64> {
    let version = match raw.get("detached").and_then(toml::Value::as_integer) {
        Some(v @ 1..=3) => Some(v),
        Some(4..) => {
            push(problems, "detached", "This plugin needs a newer Detached");
            None
        }
        _ => {
            push(
                problems,
                "detached",
                "plugin.toml needs detached = 1, 2 or 3",
            );
            None
        }
    };
    if version == Some(1) {
        for (key, msg) in [
            ("mcp", "[mcp] requires detached = 2"),
            ("docs", "[docs] requires detached = 2"),
            ("secrets", "[[secrets]] requires detached = 2"),
            ("hooks", "Hooks need detached = 2"),
        ] {
            if raw.contains_key(key) {
                push(problems, key, msg);
            }
        }
    }
    if version.is_some_and(|v| v < 3) && raw.contains_key("files") {
        push(problems, "files", "[[files]] requires detached = 3");
    }
    version
}

pub(super) fn validate_binaries(m: &Manifest, problems: &mut Vec<Problem>) {
    if !m.binary.is_empty() && m.mcp.as_ref().is_some_and(|mcp| !mcp.binary.is_empty()) {
        push(
            problems,
            "binary",
            "Set [binary.<target>] or [mcp.binary.<target>], not both",
        );
    }
    validate_binary_map("binary", &m.binary, problems);
    if let Some(mcp_def) = &m.mcp {
        validate_binary_map("mcp.binary", &mcp_def.binary, problems);
    }
}

fn validate_binary_map(
    section: &str,
    binaries: &BTreeMap<String, Binary>,
    problems: &mut Vec<Problem>,
) {
    for (target, bin) in binaries {
        let bk = format!("{section}.{target}");
        if target.is_empty() {
            push(
                problems,
                section,
                format!("A [{section}] target cannot be empty"),
            );
        }
        if bin.url.is_empty() {
            push(problems, format!("{bk}.url"), format!("[{bk}] needs a url"));
        }
        if bin.size == 0 {
            push(
                problems,
                format!("{bk}.size"),
                format!("[{bk}] needs a non-zero size"),
            );
        }
        if !super::super::catalog::is_valid_sha256(&bin.sha256) {
            push(
                problems,
                format!("{bk}.sha256"),
                format!("[{bk}] needs a 64-char hex sha256"),
            );
        }
    }
}

pub(super) fn validate_worktree(
    wt: &Worktree,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    if let Some(profile) = wt.profile.as_deref()
        && let Err(e) = crate::secrets::check_profile(profile)
    {
        push(problems, "worktree.profile", e.to_string());
    }
    check_argv(
        "worktree.install",
        &wt.install,
        has_binary,
        files,
        links,
        problems,
    );
    check_argv(
        "worktree.teardown",
        &wt.teardown,
        has_binary,
        files,
        links,
        problems,
    );
}

pub(super) fn validate_tabs<'a>(
    tabs: &'a [Tab],
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    for (i, t) in tabs.iter().enumerate() {
        let tk = format!("tabs[{i}]");
        if let Err(e) = id(&t.id) {
            push(problems, format!("{tk}.id"), e.to_string());
        } else if !seen.insert(t.id.as_str()) {
            push(
                problems,
                format!("{tk}.id"),
                format!("Two tabs are {}", t.id),
            );
        }
        if let Some(problem) = t.icon_problem() {
            push(problems, format!("{tk}.icon"), problem);
        }
        validate_tab(&tk, t, has_binary, files, links, problems);
    }
    seen
}

fn validate_tab(
    tk: &str,
    t: &Tab,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    if t.source.is_some() == t.tui.is_some() {
        push(
            problems,
            tk,
            format!("Tab {} needs one of source and tui", t.id),
        );
    }
    if t.tui.is_some() {
        if !t.columns.is_empty() {
            push(
                problems,
                format!("{tk}.columns"),
                format!("Tab {}: a TUI has no columns", t.id),
            );
        }
        if !t.actions.is_empty() {
            push(
                problems,
                format!("{tk}.actions"),
                format!("Tab {}: a TUI has no actions", t.id),
            );
        }
        if t.detail.is_some() {
            push(
                problems,
                format!("{tk}.detail"),
                format!("Tab {}: a TUI has no detail", t.id),
            );
        }
        if t.url.is_some() {
            push(
                problems,
                format!("{tk}.url"),
                format!("Tab {}: a TUI has no url", t.id),
            );
        }
        if t.poll_secs.is_some() {
            push(
                problems,
                format!("{tk}.poll_secs"),
                format!("Tab {}: a TUI has no poll_secs", t.id),
            );
        }
    }
    if t.detail.as_deref().is_some_and(|f| f.trim().is_empty()) {
        push(
            problems,
            format!("{tk}.detail"),
            format!("Tab {}: detail field cannot be empty", t.id),
        );
    }
    if t.url.as_deref().is_some_and(|f| f.trim().is_empty()) {
        push(
            problems,
            format!("{tk}.url"),
            format!("Tab {}: url field cannot be empty", t.id),
        );
    }
    if let Some(secs) = t.poll_secs
        && secs < MIN_POLL_SECS
    {
        push(
            problems,
            format!("{tk}.poll_secs"),
            format!("Tab {}: poll_secs must be at least {MIN_POLL_SECS}", t.id),
        );
    }
    if let Some(src) = &t.source {
        check_argv(
            &format!("{tk}.source"),
            src,
            has_binary,
            files,
            links,
            problems,
        );
    }
    if let Some(tui) = &t.tui {
        check_argv(
            &format!("{tk}.tui"),
            tui,
            has_binary,
            files,
            links,
            problems,
        );
    }
    let mut actions = BTreeSet::new();
    for (j, a) in t.actions.iter().enumerate() {
        let ak = format!("{tk}.actions[{j}]");
        if let Err(e) = id(&a.id) {
            push(problems, format!("{ak}.id"), e.to_string());
        } else if !actions.insert(&a.id) {
            push(
                problems,
                format!("{ak}.id"),
                format!("Tab {} has two actions {}", t.id, a.id),
            );
        }
        check_argv(
            &format!("{ak}.run"),
            &a.run,
            has_binary,
            files,
            links,
            problems,
        );
    }
}

pub(super) fn validate_actions(
    actions: &[GlobalAction],
    tabs: &BTreeSet<&str>,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let mut seen = BTreeSet::new();
    for (i, a) in actions.iter().enumerate() {
        let ak = format!("actions[{i}]");
        if let Err(e) = id(&a.id) {
            push(problems, format!("{ak}.id"), e.to_string());
        } else if !seen.insert(&a.id) {
            push(
                problems,
                format!("{ak}.id"),
                format!("Two actions are {}", a.id),
            );
        } else if tabs.contains(a.id.as_str()) {
            push(
                problems,
                format!("{ak}.id"),
                format!("Action {} has the same id as a tab", a.id),
            );
        }
        check_argv(
            &format!("{ak}.run"),
            &a.run,
            has_binary,
            files,
            links,
            problems,
        );
    }
}

pub(super) fn validate_schedules(
    schedules: &[Schedule],
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let mut seen = BTreeSet::new();
    for (i, s) in schedules.iter().enumerate() {
        let sk = format!("schedules[{i}]");
        if let Err(e) = id(&s.id) {
            push(problems, format!("{sk}.id"), e.to_string());
        } else if !seen.insert(&s.id) {
            push(
                problems,
                format!("{sk}.id"),
                format!("Two schedules are {}", s.id),
            );
        }
        if s.every_secs < MIN_SCHEDULE_SECS {
            push(
                problems,
                format!("{sk}.every_secs"),
                format!(
                    "Schedule {}: every_secs must be at least {MIN_SCHEDULE_SECS}",
                    s.id
                ),
            );
        }
        check_argv(
            &format!("{sk}.run"),
            &s.run,
            has_binary,
            files,
            links,
            problems,
        );
    }
}

pub(super) fn validate_tracker(
    tracker: &DaemonDef,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    match &tracker.run {
        None => push(problems, "tracker.run", "[tracker] needs run"),
        Some(run) => {
            check_argv("tracker.run", run, has_binary, files, links, problems);
            if let Err(e) = check_runner(run, "[tracker]") {
                push(problems, "tracker.run", e.to_string());
            }
        }
    }
}

pub(super) fn validate_hooks(
    hooks: &[Hook],
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let mut seen = BTreeSet::new();
    for (i, h) in hooks.iter().enumerate() {
        let hk = format!("hooks[{i}]");
        if let Err(e) = id(&h.id) {
            push(problems, format!("{hk}.id"), e.to_string());
        } else if !seen.insert(&h.id) {
            push(
                problems,
                format!("{hk}.id"),
                format!("Two hooks are {}", h.id),
            );
        }
        if h.on.is_empty() {
            push(
                problems,
                format!("{hk}.on"),
                format!("Hook {} needs at least one event", h.id),
            );
        }
        for (j, ev) in h.on.iter().enumerate() {
            if !HOOK_EVENTS.contains(&ev.as_str()) {
                push(
                    problems,
                    format!("{hk}.on[{j}]"),
                    format!("Hook {}: unknown event {ev}", h.id),
                );
            }
        }
        check_argv(
            &format!("{hk}.run"),
            &h.run,
            has_binary,
            files,
            links,
            problems,
        );
    }
}

pub(super) fn validate_themes(
    themes: &[String],
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    for (i, theme) in themes.iter().enumerate() {
        let key = format!("themes[{i}]");
        match inside(theme) {
            Ok(rel) => {
                if !has_path(files, links, &rel) {
                    push(
                        problems,
                        key,
                        format!("{theme} is not in the plugin's folder"),
                    );
                }
            }
            Err(e) => push(problems, key, e.to_string()),
        }
    }
}

pub(super) fn validate_secrets(secrets: &[Secret], problems: &mut Vec<Problem>) {
    let mut seen = BTreeSet::new();
    for (i, secret) in secrets.iter().enumerate() {
        let sk = format!("secrets[{i}]");
        if let Err(e) = crate::secrets::check_var_name(&secret.name) {
            push(problems, format!("{sk}.name"), e.to_string());
        } else if secret.name.to_ascii_uppercase().starts_with("DETACHED_") {
            push(
                problems,
                format!("{sk}.name"),
                format!(
                    "{}: plugin secrets cannot start with DETACHED_",
                    secret.name
                ),
            );
        } else if !seen.insert(&secret.name) {
            push(
                problems,
                format!("{sk}.name"),
                format!("Two secrets are {}", secret.name),
            );
        }
        if secret.default.as_deref().is_some_and(|d| d.contains('\0')) {
            push(
                problems,
                format!("{sk}.default"),
                format!("{} contains a NUL byte.", secret.name),
            );
        }
    }
}

pub(super) fn validate_settings(settings: &[SettingDef], problems: &mut Vec<Problem>) {
    let mut seen = BTreeSet::new();
    for (i, s) in settings.iter().enumerate() {
        let sk = format!("settings[{i}]");
        if let Err(e) = setting_key(&s.key) {
            push(problems, format!("{sk}.key"), e.to_string());
        } else if !seen.insert(&s.key) {
            push(
                problems,
                format!("{sk}.key"),
                format!("Two settings are {}", s.key),
            );
        }
        if s.title.trim().is_empty() {
            push(
                problems,
                format!("{sk}.title"),
                format!("Setting {} needs a title", s.key),
            );
        }
        match s.kind {
            SettingKind::String => {
                if !s.options.is_empty() {
                    push(
                        problems,
                        format!("{sk}.options"),
                        format!("Setting {} cannot have options", s.key),
                    );
                }
                if matches!(s.default, Some(SettingValue::Bool(_))) {
                    push(
                        problems,
                        format!("{sk}.default"),
                        format!("Setting {} default must be a string", s.key),
                    );
                }
            }
            SettingKind::Bool => {
                if !s.options.is_empty() {
                    push(
                        problems,
                        format!("{sk}.options"),
                        format!("Setting {} cannot have options", s.key),
                    );
                }
                if matches!(s.default, Some(SettingValue::String(_))) {
                    push(
                        problems,
                        format!("{sk}.default"),
                        format!("Setting {} default must be a boolean", s.key),
                    );
                }
            }
            SettingKind::Enum => {
                if s.options.is_empty() {
                    push(
                        problems,
                        format!("{sk}.options"),
                        format!("Setting {} needs options", s.key),
                    );
                }
                let mut opts = BTreeSet::new();
                for o in &s.options {
                    if o.is_empty() {
                        push(
                            problems,
                            format!("{sk}.options"),
                            format!("Setting {} has an empty option", s.key),
                        );
                    } else if !opts.insert(o) {
                        push(
                            problems,
                            format!("{sk}.options"),
                            format!("Setting {} repeats option {o}", s.key),
                        );
                    }
                }
                if let Some(d) = &s.default
                    && !s.accepts(d)
                {
                    push(
                        problems,
                        format!("{sk}.default"),
                        format!("Setting {} default must be one of its options", s.key),
                    );
                }
            }
        }
    }
}

pub(super) fn validate_mcp(
    m: &Manifest,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let Some(mcp_def) = &m.mcp else {
        return;
    };
    if let Some(prefix) = &mcp_def.prefix
        && (!valid(prefix) || prefix.len() > mcp::MAX_PREFIX)
    {
        push(
            problems,
            "mcp.prefix",
            format!(
                "{prefix:?} is not an MCP prefix: a-z, 0-9 and -, at most {}",
                mcp::MAX_PREFIX
            ),
        );
    }
    check_argv("mcp.run", &mcp_def.run, has_binary, files, links, problems);
    if let Err(e) = check_runner(&mcp_def.run, "[mcp]") {
        push(problems, "mcp.run", e.to_string());
    }
    let prefix = m.mcp_prefix();
    if mcp_def.prefix.is_none() && prefix.len() + 2 >= mcp::MAX_EXPOSED_NAME {
        push(
            problems,
            "mcp.prefix",
            format!(
                "Plugin id {prefix:?} leaves no room under the {}-character tool name limit; set a shorter [mcp] prefix",
                mcp::MAX_EXPOSED_NAME
            ),
        );
    }
    if let Some(tools) = &mcp_def.tools {
        for (i, tool) in tools.iter().enumerate() {
            let key = format!("mcp.tools[{i}]");
            if tool.is_empty() {
                push(problems, key, "An [mcp] tools entry cannot be empty");
            } else if let Err(e) = mcp::check_exposed_name(prefix, tool) {
                push(problems, key, e.to_string());
            }
        }
    }
    for (i, tool) in mcp_def.always_confirm.iter().enumerate() {
        if tool.is_empty() {
            push(
                problems,
                format!("mcp.always_confirm[{i}]"),
                "An [mcp] always_confirm entry cannot be empty",
            );
        }
    }
}

pub(super) fn validate_docs(
    m: &Manifest,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let Some(docs) = &m.docs else {
        return;
    };
    if let Some(run) = &docs.run {
        check_argv("docs.run", run, has_binary, files, links, problems);
        if let Err(e) = check_runner(run, "[docs]") {
            push(problems, "docs.run", e.to_string());
        }
    } else if m.mcp.is_none() {
        push(problems, "docs", "[docs] needs run or an [mcp] server");
    }
}

pub(super) fn validate_files(
    m: &Manifest,
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let mut total_exts = 0usize;
    let mut cap_reported = false;
    for (i, f) in m.files.iter().enumerate() {
        let fk = format!("files[{i}]");
        if f.extensions.is_empty() && f.names.is_empty() {
            push(
                problems,
                &fk,
                "[[files]] needs at least one extension or name",
            );
        }
        total_exts += f.extensions.len();
        if total_exts > MAX_FILE_EXTENSIONS && !cap_reported {
            cap_reported = true;
            push(
                problems,
                format!("{fk}.extensions"),
                format!("[[files]] can list at most {MAX_FILE_EXTENSIONS} extensions in all"),
            );
        }
        for (j, ext) in f.extensions.iter().enumerate() {
            if !valid_file_ext(ext) {
                push(
                    problems,
                    format!("{fk}.extensions[{j}]"),
                    format!(
                        "{ext:?} is not a file extension: a-z and 0-9, 1 to {MAX_FILE_EXT_LEN} chars"
                    ),
                );
            }
        }
        for (j, name) in f.names.iter().enumerate() {
            if !valid_file_name(name) {
                push(
                    problems,
                    format!("{fk}.names[{j}]"),
                    format!("{name:?} is not a file name: non-empty with no slashes"),
                );
            }
        }
        if let Some(private) = &f.private
            && !valid_file_name(private)
        {
            push(
                problems,
                format!("{fk}.private"),
                format!("{private:?} is not a private name: non-empty with no slashes"),
            );
        }
        if let Some(run) = &f.run {
            let rk = format!("{fk}.run");
            check_argv(&rk, run, has_binary, files, links, problems);
            if let Err(e) = check_runner(run, "[[files]]") {
                push(problems, rk, e.to_string());
            }
        } else if m.mcp.is_none() {
            push(problems, &fk, "[[files]] needs run or an [mcp] server");
        }
    }
}

fn check_argv(
    key: &str,
    argv: &[String],
    has_binary: bool,
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let Some(prog) = argv.first() else {
        push(problems, key, "A command is empty");
        return;
    };
    if prog == "{binary}" {
        if !has_binary {
            push(
                problems,
                format!("{key}[0]"),
                "{binary} requires [binary.<target>]",
            );
        }
    } else if prog.contains('{') {
        push(
            problems,
            format!("{key}[0]"),
            format!("{prog}: a program cannot be a placeholder"),
        );
    } else if !bare(prog) {
        match inside(prog) {
            Ok(rel) => {
                if cfg!(windows)
                    && !rel
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    push(
                        problems,
                        format!("{key}[0]"),
                        format!("{prog}: on Windows a program in the folder is an .exe"),
                    );
                } else if !has_path(files, links, &rel) {
                    push(
                        problems,
                        format!("{key}[0]"),
                        format!("{prog} is not in the plugin's folder"),
                    );
                }
            }
            Err(e) => push(problems, format!("{key}[0]"), e.to_string()),
        }
    }
    check_argv_args(key, argv, files, links, problems);
}

fn check_argv_args(
    key: &str,
    argv: &[String],
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    for (idx, arg) in argv.iter().enumerate().skip(1) {
        if let Some(rel_str) = plugin_dir_rel(arg) {
            match inside(rel_str) {
                Ok(rel) => {
                    if !rel.as_os_str().is_empty() && !has_path_or_dir(files, links, &rel) {
                        push(
                            problems,
                            format!("{key}[{idx}]"),
                            format!("{rel_str} is not in the plugin's folder"),
                        );
                    }
                }
                Err(e) => push(problems, format!("{key}[{idx}]"), e.to_string()),
            }
        }
    }
}

fn plugin_dir_rel(arg: &str) -> Option<&str> {
    let (_, after) = arg.split_once("{plugin_dir}")?;
    after.strip_prefix(['/', '\\'])
}

fn has_path_or_dir(files: &Files, links: &Links, rel: &Path) -> bool {
    has_path(files, links, rel) || files.keys().chain(links.keys()).any(|p| p.starts_with(rel))
}
