//! Headless plugin scaffold, strict manifest validator, and fake-host MCP runner.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::mcp::{self, Server, ToolInfo};
use super::{
    HOOK_EVENTS, MAX, MIN_POLL_SECS, MIN_SCHEDULE_SECS, Manifest, SettingKind, SettingValue, bare,
    check_runner, expand_plugin_dir, id, inside, manifest, other, program, setting_key, valid,
};
use crate::error::Result;
use crate::proc;
use crate::state::Cancel;
use crate::store::{self, Files, Links};

pub const SUPPORTED_TEMPLATES: &str = "mcp, table";
pub const SKIPPED_TEMPLATES_NOTE: &str =
    "templates: mcp, table (hook, skills, tracker are not on this branch yet)";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    Mcp,
    Table,
}

impl Template {
    pub fn parse(name: &str) -> Result<Self> {
        match name {
            "mcp" => Ok(Self::Mcp),
            "table" => Ok(Self::Table),
            "hook" | "skills" | "tracker" => Err(other(format!(
                "Template {name:?} is not available on this branch yet (supported: {SUPPORTED_TEMPLATES})"
            ))),
            _ => Err(other(format!(
                "Unknown template {name:?} (supported: {SUPPORTED_TEMPLATES})"
            ))),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub key: String,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct TestOptions {
    pub env: Vec<(String, String)>,
    pub call: Option<(String, Value)>,
    pub hook: Option<String>,
    pub timeout: Option<Duration>,
}

#[derive(Clone, Debug)]
pub struct CallReport {
    pub tool: String,
    pub result: Value,
    pub is_error: bool,
}

#[derive(Clone, Debug)]
pub struct TestReport {
    pub plugin_id: String,
    pub prefix: String,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub protocol_version: Option<String>,
    pub init_latency: Duration,
    pub op_latency: Duration,
    pub total_latency: Duration,
    pub tools: Vec<ToolInfo>,
    pub call: Option<CallReport>,
    pub stderr: String,
}

/// Creates a ready-to-run plugin folder `<parent>/<plugin_id>`.
pub fn scaffold(parent: &Path, plugin_id: &str, template: Template) -> Result<PathBuf> {
    id(plugin_id)?;
    let dir = parent.join(plugin_id);
    if dir.try_exists()? {
        return Err(other(format!("{} already exists", dir.display())));
    }
    let title = title_from_id(plugin_id);
    fs::create_dir_all(&dir)?;
    let write = |name: &str, body: &str| fs::write(dir.join(name), body);
    let result = match template {
        Template::Mcp => {
            let prefix_line = if plugin_id.len() + 2 + "echo".len() > mcp::MAX_EXPOSED_NAME {
                let short = short_prefix(plugin_id);
                format!("prefix = \"{short}\"\n")
            } else {
                String::new()
            };
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"MCP tools for {title}.\"\n\
                 version     = \"0.1.0\"\n\
                 \n\
                 [mcp]\n\
                 run   = [\"python3\", \"{{plugin_dir}}/server.py\"]\n\
                 {prefix_line}tools = [\"echo\"]\n\
                 \n\
                 [[secrets]]\n\
                 name        = \"API_TOKEN\"\n\
                 title       = \"API token\"\n\
                 description = \"Optional token passed to the MCP server.\"\n\
                 required    = false\n"
            );
            write("plugin.toml", &toml)
                .and_then(|()| write("server.py", &mcp_server_script(plugin_id)))
                .and_then(|()| write("README.md", &plugin_readme(plugin_id, &title, template)))
        }
        Template::Table => {
            let toml = format!(
                "detached    = 2\n\
                 id          = \"{plugin_id}\"\n\
                 name        = \"{title}\"\n\
                 description = \"Table tab for {title}.\"\n\
                 version     = \"0.1.0\"\n\
                 \n\
                 [[tabs]]\n\
                 id      = \"items\"\n\
                 title   = \"{title}\"\n\
                 source  = [\"python3\", \"{{plugin_dir}}/items.py\"]\n\
                 columns = [[\"name\", \"Name\"], [\"status\", \"Status\"]]\n"
            );
            write("plugin.toml", &toml)
                .and_then(|()| write("items.py", TABLE_SCRIPT))
                .and_then(|()| write("README.md", &plugin_readme(plugin_id, &title, template)))
        }
    };
    if let Err(e) = result {
        let _ = fs::remove_dir_all(&dir);
        return Err(e.into());
    }
    Ok(dir)
}

fn title_from_id(plugin_id: &str) -> String {
    plugin_id
        .split('-')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn short_prefix(plugin_id: &str) -> String {
    let cut: String = plugin_id
        .chars()
        .take(mcp::MAX_PREFIX)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned();
    if cut.is_empty() { "p".into() } else { cut }
}

fn mcp_server_script(plugin_id: &str) -> String {
    format!(
        "#!/usr/bin/env python3\n\
         import json\n\
         import os\n\
         import sys\n\
         \n\
         TOOLS = [\n\
             {{\n\
                 \"name\": \"echo\",\n\
                 \"description\": \"Echo text back.\",\n\
                 \"inputSchema\": {{\n\
                     \"type\": \"object\",\n\
                     \"properties\": {{\"text\": {{\"type\": \"string\"}}}},\n\
                     \"required\": [\"text\"],\n\
                 }},\n\
                 \"annotations\": {{\"readOnlyHint\": True}},\n\
             }}\n\
         ]\n\
         \n\
         \n\
         def handle(msg):\n\
             method = msg.get(\"method\", \"\")\n\
             params = msg.get(\"params\") or {{}}\n\
             if method == \"initialize\":\n\
                 return {{\n\
                     \"protocolVersion\": params.get(\"protocolVersion\", \"2025-06-18\"),\n\
                     \"capabilities\": {{\"tools\": {{}}}},\n\
                     \"serverInfo\": {{\"name\": \"{plugin_id}\", \"version\": \"0.1.0\"}},\n\
                 }}\n\
             if method == \"ping\":\n\
                 return {{}}\n\
             if method == \"tools/list\":\n\
                 return {{\"tools\": TOOLS}}\n\
             if method == \"tools/call\":\n\
                 name = params.get(\"name\")\n\
                 args = params.get(\"arguments\") or {{}}\n\
                 if name == \"echo\":\n\
                     text = str(args.get(\"text\", \"\"))\n\
                     token = \" (token set)\" if os.environ.get(\"API_TOKEN\") else \"\"\n\
                     return {{\n\
                         \"content\": [{{\"type\": \"text\", \"text\": f\"{{text}}{{token}}\"}}],\n\
                         \"isError\": False,\n\
                     }}\n\
                 return {{\n\
                     \"content\": [{{\"type\": \"text\", \"text\": f\"Unknown tool: {{name}}\"}}],\n\
                     \"isError\": True,\n\
                 }}\n\
             return None\n\
         \n\
         \n\
         def main():\n\
             for line in sys.stdin:\n\
                 line = line.strip()\n\
                 if not line:\n\
                     continue\n\
                 try:\n\
                     msg = json.loads(line)\n\
                 except json.JSONDecodeError:\n\
                     continue\n\
                 if \"id\" not in msg:\n\
                     continue\n\
                 result = handle(msg)\n\
                 if result is None:\n\
                     reply = {{\n\
                         \"jsonrpc\": \"2.0\",\n\
                         \"id\": msg[\"id\"],\n\
                         \"error\": {{\"code\": -32601, \"message\": f\"No method {{msg.get('method')}}\"}},\n\
                     }}\n\
                 else:\n\
                     reply = {{\"jsonrpc\": \"2.0\", \"id\": msg[\"id\"], \"result\": result}}\n\
                 sys.stdout.write(json.dumps(reply) + \"\\n\")\n\
                 sys.stdout.flush()\n\
         \n\
         \n\
         if __name__ == \"__main__\":\n\
             main()\n"
    )
}

const TABLE_SCRIPT: &str = "#!/usr/bin/env python3\n\
import json\n\
\n\
rows = [\n\
    {\"name\": \"example\", \"status\": \"ready\"},\n\
]\n\
print(json.dumps(rows))\n";

fn plugin_readme(plugin_id: &str, title: &str, template: Template) -> String {
    let extra = match template {
        Template::Mcp => format!(
            "Run the MCP server through the headless fake host:\n\n\
             ```sh\n\
             detached-cli plugin test ./{plugin_id}\n\
             detached-cli plugin test ./{plugin_id} --env API_TOKEN=secret --call echo '{{\"text\":\"hi\"}}'\n\
             ```\n"
        ),
        Template::Table => format!(
            "Test MCP servers (when `[mcp]` is configured) with:\n\n\
             ```sh\n\
             detached-cli plugin test ./{plugin_id} [--env K=V] [--call <tool> '<json>']\n\
             ```\n"
        ),
    };
    format!(
        "# {title}\n\n\
         A Detached plugin (`{plugin_id}`).\n\n\
         ## CLI commands\n\n\
         Scaffold a new plugin folder (`mcp` or `table`):\n\n\
         ```sh\n\
         detached-cli plugin new {plugin_id} --template mcp\n\
         ```\n\n\
         Validate `plugin.toml`, paths, pinned `uvx`/`npx` versions, tool names, and skill front matter:\n\n\
         ```sh\n\
         detached-cli plugin check ./{plugin_id}\n\
         ```\n\n\
         {extra}\n\
         ## Install in Detached\n\n\
         1. Open **Settings › Plugins**.\n\
         2. Click **Add a plugin…** and select this folder.\n\
         3. Review the command and click **Allow**.\n"
    )
}

/// Strictly validates a plugin folder and returns every problem with its key.
pub fn check(dir: &Path) -> Vec<Problem> {
    let canon = match crate::os::canonical(dir) {
        Ok(p) => p,
        Err(e) => {
            return vec![Problem {
                key: "plugin".into(),
                message: format!("{}: {e}", dir.display()),
            }];
        }
    };
    let (files, links) = match store::read_capped(&canon, MAX) {
        Ok(read) => read,
        Err(e) => {
            return vec![Problem {
                key: "plugin".into(),
                message: e.to_string(),
            }];
        }
    };
    let mut problems = Vec::new();
    let Some(bytes) = files.get(Path::new("plugin.toml")) else {
        problems.push(Problem {
            key: "plugin.toml".into(),
            message: "No plugin.toml in the folder".into(),
        });
        check_skills(&canon, &files, &links, &mut problems);
        return problems;
    };
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(_) => {
            problems.push(Problem {
                key: "plugin.toml".into(),
                message: "plugin.toml is not UTF-8".into(),
            });
            check_skills(&canon, &files, &links, &mut problems);
            return problems;
        }
    };
    let raw: toml::Table = match toml::from_str(text) {
        Ok(t) => t,
        Err(e) => {
            problems.push(Problem {
                key: "plugin.toml".into(),
                message: e.message().to_owned(),
            });
            check_skills(&canon, &files, &links, &mut problems);
            return problems;
        }
    };

    let mut stripped = raw.clone();
    check_unknown_keys(&mut stripped, &mut problems);

    let version = match raw.get("detached").and_then(toml::Value::as_integer) {
        Some(v @ (1 | 2)) => Some(v),
        Some(3..) => {
            problems.push(Problem {
                key: "detached".into(),
                message: "This plugin needs a newer Detached".into(),
            });
            None
        }
        _ => {
            problems.push(Problem {
                key: "detached".into(),
                message: "plugin.toml needs detached = 1 or 2".into(),
            });
            None
        }
    };
    if version == Some(1) {
        if raw.contains_key("mcp") {
            problems.push(Problem {
                key: "mcp".into(),
                message: "[mcp] requires detached = 2".into(),
            });
        }
        if raw.contains_key("docs") {
            problems.push(Problem {
                key: "docs".into(),
                message: "[docs] requires detached = 2".into(),
            });
        }
        if raw.contains_key("secrets") {
            problems.push(Problem {
                key: "secrets".into(),
                message: "[[secrets]] requires detached = 2".into(),
            });
        }
        if raw.contains_key("hooks") {
            problems.push(Problem {
                key: "hooks".into(),
                message: "Hooks need detached = 2".into(),
            });
        }
    }

    if version.is_none() {
        stripped.insert("detached".into(), toml::Value::Integer(2));
    }
    match toml::Value::Table(stripped).try_into::<Manifest>() {
        Ok(m) => validate_manifest(&m, &files, &links, &mut problems),
        Err(e) => {
            let mut missing_req = false;
            for req in ["id", "name"] {
                if !raw.contains_key(req) {
                    problems.push(Problem {
                        key: req.into(),
                        message: format!("missing required field `{req}`"),
                    });
                    missing_req = true;
                }
            }
            if !missing_req {
                problems.push(Problem {
                    key: "plugin.toml".into(),
                    message: e.message().to_owned(),
                });
            }
        }
    }

    check_skills(&canon, &files, &links, &mut problems);
    problems
}

fn check_unknown_keys(table: &mut toml::Table, problems: &mut Vec<Problem>) {
    const ROOT: &[&str] = &[
        "detached",
        "id",
        "name",
        "description",
        "version",
        "themes",
        "tabs",
        "actions",
        "schedules",
        "worktree",
        "tracker",
        "mcp",
        "docs",
        "secrets",
        "hooks",
        "settings",
    ];
    const MCP: &[&str] = &["run", "prefix", "tools", "always_confirm", "binary"];
    const DOCS: &[&str] = &["run"];
    const BINARY: &[&str] = &["url", "sha256", "size"];
    const WORKTREE: &[&str] = &[
        "install", "teardown", "profile", "base", "copies", "removes",
    ];
    const TAB: &[&str] = &[
        "id",
        "title",
        "source",
        "columns",
        "actions",
        "tui",
        "detail",
        "url",
        "poll_secs",
    ];
    const ACTION: &[&str] = &["id", "title", "run", "confirm"];
    const GLOBAL_ACTION: &[&str] = &["id", "title", "run", "confirm", "output"];
    const SCHEDULE: &[&str] = &["id", "every_secs", "run"];
    const TRACKER: &[&str] = &["run"];
    const SECRET: &[&str] = &["name", "title", "description", "required", "default"];
    const HOOK: &[&str] = &["id", "on", "branches", "run"];
    const SETTING: &[&str] = &["key", "title", "kind", "options", "default"];

    strip_unknown(table, "", ROOT, problems);
    if let Some(toml::Value::Table(mcp)) = table.get_mut("mcp") {
        strip_unknown(mcp, "mcp", MCP, problems);
        if let Some(toml::Value::Table(bins)) = mcp.get_mut("binary") {
            for (target, item) in bins.iter_mut() {
                if let toml::Value::Table(bin) = item {
                    strip_unknown(bin, &format!("mcp.binary.{target}"), BINARY, problems);
                }
            }
        }
    }
    if let Some(toml::Value::Table(wt)) = table.get_mut("worktree") {
        strip_unknown(wt, "worktree", WORKTREE, problems);
    }
    if let Some(toml::Value::Table(tracker)) = table.get_mut("tracker") {
        strip_unknown(tracker, "tracker", TRACKER, problems);
    }
    if let Some(toml::Value::Table(docs)) = table.get_mut("docs") {
        strip_unknown(docs, "docs", DOCS, problems);
    }
    if let Some(toml::Value::Array(tabs)) = table.get_mut("tabs") {
        for (i, item) in tabs.iter_mut().enumerate() {
            if let toml::Value::Table(tab) = item {
                let prefix = format!("tabs[{i}]");
                strip_unknown(tab, &prefix, TAB, problems);
                if let Some(toml::Value::Array(actions)) = tab.get_mut("actions") {
                    for (j, act) in actions.iter_mut().enumerate() {
                        if let toml::Value::Table(a) = act {
                            strip_unknown(a, &format!("{prefix}.actions[{j}]"), ACTION, problems);
                        }
                    }
                }
            }
        }
    }
    if let Some(toml::Value::Array(actions)) = table.get_mut("actions") {
        for (i, item) in actions.iter_mut().enumerate() {
            if let toml::Value::Table(act) = item {
                strip_unknown(act, &format!("actions[{i}]"), GLOBAL_ACTION, problems);
            }
        }
    }
    if let Some(toml::Value::Array(schedules)) = table.get_mut("schedules") {
        for (i, item) in schedules.iter_mut().enumerate() {
            if let toml::Value::Table(sched) = item {
                strip_unknown(sched, &format!("schedules[{i}]"), SCHEDULE, problems);
            }
        }
    }
    if let Some(toml::Value::Array(secrets)) = table.get_mut("secrets") {
        for (i, item) in secrets.iter_mut().enumerate() {
            if let toml::Value::Table(sec) = item {
                strip_unknown(sec, &format!("secrets[{i}]"), SECRET, problems);
            }
        }
    }
    if let Some(toml::Value::Array(hooks)) = table.get_mut("hooks") {
        for (i, item) in hooks.iter_mut().enumerate() {
            if let toml::Value::Table(hook) = item {
                strip_unknown(hook, &format!("hooks[{i}]"), HOOK, problems);
            }
        }
    }
    if let Some(toml::Value::Array(settings)) = table.get_mut("settings") {
        for (i, item) in settings.iter_mut().enumerate() {
            if let toml::Value::Table(s) = item {
                strip_unknown(s, &format!("settings[{i}]"), SETTING, problems);
            }
        }
    }
}

fn strip_unknown(
    table: &mut toml::Table,
    prefix: &str,
    allowed: &[&str],
    problems: &mut Vec<Problem>,
) {
    let unknown: Vec<String> = table
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .cloned()
        .collect();
    for k in unknown {
        table.remove(&k);
        let key = if prefix.is_empty() {
            k
        } else {
            format!("{prefix}.{k}")
        };
        problems.push(Problem {
            key,
            message: "unknown key".into(),
        });
    }
}

fn push(problems: &mut Vec<Problem>, key: impl Into<String>, message: impl Into<String>) {
    problems.push(Problem {
        key: key.into(),
        message: message.into(),
    });
}

fn validate_manifest(m: &Manifest, files: &Files, links: &Links, problems: &mut Vec<Problem>) {
    if let Err(e) = id(&m.id) {
        push(problems, "id", e.to_string());
    }
    if m.name.trim().is_empty() {
        push(problems, "name", "name cannot be empty");
    }
    if let Some(wt) = &m.worktree {
        if let Some(profile) = wt.profile.as_deref()
            && let Err(e) = crate::secrets::check_profile(profile)
        {
            push(problems, "worktree.profile", e.to_string());
        }
        check_argv("worktree.install", &wt.install, files, links, problems);
        check_argv("worktree.teardown", &wt.teardown, files, links, problems);
    }

    let mut tabs = BTreeSet::new();
    for (i, t) in m.tabs.iter().enumerate() {
        let tk = format!("tabs[{i}]");
        if let Err(e) = id(&t.id) {
            push(problems, format!("{tk}.id"), e.to_string());
        } else if !tabs.insert(&t.id) {
            push(
                problems,
                format!("{tk}.id"),
                format!("Two tabs are {}", t.id),
            );
        }
        if t.source.is_some() == t.tui.is_some() {
            push(
                problems,
                &tk,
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
            check_argv(&format!("{tk}.source"), src, files, links, problems);
        }
        if let Some(tui) = &t.tui {
            check_argv(&format!("{tk}.tui"), tui, files, links, problems);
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
            check_argv(&format!("{ak}.run"), &a.run, files, links, problems);
        }
    }

    let mut global_actions = BTreeSet::new();
    for (i, a) in m.actions.iter().enumerate() {
        let ak = format!("actions[{i}]");
        if let Err(e) = id(&a.id) {
            push(problems, format!("{ak}.id"), e.to_string());
        } else if !global_actions.insert(&a.id) {
            push(
                problems,
                format!("{ak}.id"),
                format!("Two actions are {}", a.id),
            );
        } else if tabs.contains(&a.id) {
            push(
                problems,
                format!("{ak}.id"),
                format!("Action {} has the same id as a tab", a.id),
            );
        }
        check_argv(&format!("{ak}.run"), &a.run, files, links, problems);
    }

    let mut schedules = BTreeSet::new();
    for (i, s) in m.schedules.iter().enumerate() {
        let sk = format!("schedules[{i}]");
        if let Err(e) = id(&s.id) {
            push(problems, format!("{sk}.id"), e.to_string());
        } else if !schedules.insert(&s.id) {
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
        check_argv(&format!("{sk}.run"), &s.run, files, links, problems);
    }

    if let Some(tracker) = &m.tracker {
        match &tracker.run {
            None => push(problems, "tracker.run", "[tracker] needs run"),
            Some(run) => check_argv("tracker.run", run, files, links, problems),
        }
    }

    let mut hooks = BTreeSet::new();
    for (i, h) in m.hooks.iter().enumerate() {
        let hk = format!("hooks[{i}]");
        if let Err(e) = id(&h.id) {
            push(problems, format!("{hk}.id"), e.to_string());
        } else if !hooks.insert(&h.id) {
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
        check_argv(&format!("{hk}.run"), &h.run, files, links, problems);
    }

    for (i, theme) in m.themes.iter().enumerate() {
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

    let mut secret_names = BTreeSet::new();
    for (i, secret) in m.secrets.iter().enumerate() {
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
        } else if !secret_names.insert(&secret.name) {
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

    let mut setting_keys = BTreeSet::new();
    for (i, s) in m.settings.iter().enumerate() {
        let sk = format!("settings[{i}]");
        if let Err(e) = setting_key(&s.key) {
            push(problems, format!("{sk}.key"), e.to_string());
        } else if !setting_keys.insert(&s.key) {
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

    if let Some(mcp) = &m.mcp {
        if let Some(prefix) = &mcp.prefix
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
        if mcp.run.first().is_some_and(|p| p == "{binary}") {
            if mcp.binary.is_empty() {
                push(
                    problems,
                    "mcp.run[0]",
                    "{binary} requires [mcp.binary.<target>]",
                );
            }
            check_argv_args("mcp.run", &mcp.run, files, links, problems);
        } else {
            check_argv("mcp.run", &mcp.run, files, links, problems);
        }
        if let Err(e) = check_runner(&mcp.run, "[mcp]") {
            push(problems, "mcp.run", e.to_string());
        }
        for (target, bin) in &mcp.binary {
            let bk = format!("mcp.binary.{target}");
            if target.is_empty() {
                push(
                    problems,
                    "mcp.binary",
                    "An [mcp.binary] target cannot be empty",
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
            if !super::catalog::is_valid_sha256(&bin.sha256) {
                push(
                    problems,
                    format!("{bk}.sha256"),
                    format!("[{bk}] needs a 64-char hex sha256"),
                );
            }
        }
        let prefix = m.mcp_prefix();
        if mcp.prefix.is_none() && prefix.len() + 2 >= mcp::MAX_EXPOSED_NAME {
            push(
                problems,
                "mcp.prefix",
                format!(
                    "Plugin id {prefix:?} leaves no room under the {}-character tool name limit; set a shorter [mcp] prefix",
                    mcp::MAX_EXPOSED_NAME
                ),
            );
        }
        if let Some(tools) = &mcp.tools {
            for (i, tool) in tools.iter().enumerate() {
                let key = format!("mcp.tools[{i}]");
                if tool.is_empty() {
                    push(problems, key, "An [mcp] tools entry cannot be empty");
                } else if let Err(e) = mcp::check_exposed_name(prefix, tool) {
                    push(problems, key, e.to_string());
                }
            }
        }
        for (i, tool) in mcp.always_confirm.iter().enumerate() {
            if tool.is_empty() {
                push(
                    problems,
                    format!("mcp.always_confirm[{i}]"),
                    "An [mcp] always_confirm entry cannot be empty",
                );
            }
        }
    }
    if let Some(docs) = &m.docs {
        if let Some(run) = &docs.run {
            check_argv("docs.run", run, files, links, problems);
            if let Err(e) = check_runner(run, "[docs]") {
                push(problems, "docs.run", e.to_string());
            }
        } else if m.mcp.is_none() {
            push(problems, "docs", "[docs] needs run or an [mcp] server");
        }
    }
}

fn check_argv(
    key: &str,
    argv: &[String],
    files: &Files,
    links: &Links,
    problems: &mut Vec<Problem>,
) {
    let Some(prog) = argv.first() else {
        problems.push(Problem {
            key: key.into(),
            message: "A command is empty".into(),
        });
        return;
    };
    if prog.contains('{') {
        problems.push(Problem {
            key: format!("{key}[0]"),
            message: format!("{prog}: a program cannot be a placeholder"),
        });
    } else if !bare(prog) {
        match inside(prog) {
            Ok(rel) => {
                if cfg!(windows)
                    && !rel
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
                {
                    problems.push(Problem {
                        key: format!("{key}[0]"),
                        message: format!("{prog}: on Windows a program in the folder is an .exe"),
                    });
                } else if !has_path(files, links, &rel) {
                    problems.push(Problem {
                        key: format!("{key}[0]"),
                        message: format!("{prog} is not in the plugin's folder"),
                    });
                }
            }
            Err(e) => problems.push(Problem {
                key: format!("{key}[0]"),
                message: e.to_string(),
            }),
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
                        problems.push(Problem {
                            key: format!("{key}[{idx}]"),
                            message: format!("{rel_str} is not in the plugin's folder"),
                        });
                    }
                }
                Err(e) => problems.push(Problem {
                    key: format!("{key}[{idx}]"),
                    message: e.to_string(),
                }),
            }
        }
    }
}

fn plugin_dir_rel(arg: &str) -> Option<&str> {
    let (_, after) = arg.split_once("{plugin_dir}")?;
    after.strip_prefix(['/', '\\'])
}

fn has_path(files: &Files, links: &Links, rel: &Path) -> bool {
    files.contains_key(rel) || links.contains_key(rel)
}

fn has_path_or_dir(files: &Files, links: &Links, rel: &Path) -> bool {
    has_path(files, links, rel) || files.keys().chain(links.keys()).any(|p| p.starts_with(rel))
}

fn check_skills(canon: &Path, files: &Files, links: &Links, problems: &mut Vec<Problem>) {
    let mut dirs = BTreeSet::new();
    for path in files.keys().chain(links.keys()) {
        let mut comps = path.components();
        let Some(Component::Normal(first)) = comps.next() else {
            continue;
        };
        if first != "skills" {
            continue;
        }
        let Some(Component::Normal(skill)) = comps.next() else {
            continue;
        };
        if comps.next().is_some()
            && let Some(name) = skill.to_str()
        {
            dirs.insert(name.to_owned());
        }
    }
    for name in dirs {
        let rel = Path::new("skills").join(&name).join("SKILL.md");
        let key = format!("skills/{name}/SKILL.md");
        if !has_path(files, links, &rel) {
            problems.push(Problem {
                key: format!("skills/{name}"),
                message: "missing SKILL.md".into(),
            });
            continue;
        }
        let bytes = match files.get(&rel) {
            Some(b) => b.clone(),
            None => match fs::read(canon.join(&rel)) {
                Ok(b) => b,
                Err(e) => {
                    problems.push(Problem {
                        key,
                        message: e.to_string(),
                    });
                    continue;
                }
            },
        };
        let Ok(text) = std::str::from_utf8(&bytes) else {
            problems.push(Problem {
                key,
                message: "SKILL.md is not UTF-8".into(),
            });
            continue;
        };
        validate_skill_front_matter(&name, &key, text, problems);
    }
}

fn validate_skill_front_matter(dir_name: &str, key: &str, text: &str, problems: &mut Vec<Problem>) {
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"));
    let Some(rest) = rest else {
        problems.push(Problem {
            key: key.into(),
            message: "SKILL.md must start with YAML front matter (---)".into(),
        });
        return;
    };
    let mut front_lines = Vec::new();
    let mut closed = false;
    for line in rest.lines() {
        if line.trim_end() == "---" {
            closed = true;
            break;
        }
        front_lines.push(line);
    }
    if !closed {
        problems.push(Problem {
            key: key.into(),
            message: "SKILL.md front matter is missing a closing ---".into(),
        });
        return;
    }
    let name = front_field(&front_lines, "name");
    let description = front_field(&front_lines, "description");
    match name {
        None => problems.push(Problem {
            key: key.into(),
            message: "SKILL.md front matter needs a non-empty `name`".into(),
        }),
        Some(n) if n != dir_name => problems.push(Problem {
            key: key.into(),
            message: format!("SKILL.md `name` ({n:?}) does not match folder {dir_name:?}"),
        }),
        Some(_) => {}
    }
    if description.is_none() {
        problems.push(Problem {
            key: key.into(),
            message: "SKILL.md front matter needs a non-empty `description`".into(),
        });
    }
}

fn front_field(lines: &[&str], field: &str) -> Option<String> {
    let prefix = format!("{field}:");
    let (idx, raw) = lines
        .iter()
        .enumerate()
        .find_map(|(i, l)| l.strip_prefix(&prefix).map(|v| (i, v.trim())))?;
    let val = raw.trim_matches('"').trim_matches('\'').trim();
    if matches!(val, ">" | "|" | ">-" | "|-") {
        let next = lines
            .get(idx + 1)
            .filter(|l| l.starts_with([' ', '\t']))
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())?;
        return Some(next.to_owned());
    }
    (!val.is_empty()).then(|| val.to_owned())
}

/// Starts the plugin's MCP server headlessly, validates protocol responses, and returns latency and redacted stderr.
pub fn test_plugin(dir: &Path, opts: &TestOptions, cancel: &Cancel) -> Result<TestReport> {
    if opts.hook.is_some() {
        return Err(other(
            "Hook testing (--hook) is not available on this branch yet: [[hooks]] is not supported",
        ));
    }
    let dir = crate::os::canonical(dir)?;
    let (files, links) = store::read_capped(&dir, MAX)?;
    let m = manifest(&files, &links)?;
    let mcp_def = m
        .mcp
        .as_ref()
        .ok_or_else(|| other(format!("Plugin {} has no [mcp] section to test", m.id)))?;
    if let Some((tool, args)) = &opts.call {
        if !args.is_object() {
            return Err(other("--call arguments must be a JSON object"));
        }
        if let Some(allow) = &mcp_def.tools
            && !allow.iter().any(|name| name == tool)
        {
            return Err(other(format!("{} does not expose tool {tool}", m.name)));
        }
        mcp::check_exposed_name(m.mcp_prefix(), tool)?;
    }

    let TestEnv { vars: env, redact } = test_env(&m, &opts.env)?;
    let path = env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.as_os_str())
        .unwrap_or_default();
    let spec = proc::Spec {
        program: program(&dir, &mcp_def.run[0], path)?,
        args: mcp_def.run[1..]
            .iter()
            .map(|a| expand_plugin_dir(a, &dir))
            .collect(),
        cwd: dir,
        env,
        temporary_dir: None,
    };
    let timeout = opts.timeout.unwrap_or(mcp::DEFAULT_TIMEOUT);
    let stop = Cancel::default();
    let started = Instant::now();
    let (server, init) = Server::start_with(&spec, None, redact, timeout, cancel, &stop)?;
    let init_latency = started.elapsed();
    let (server_name, server_version, protocol_version) = validate_init(&init)?;

    let op_start = Instant::now();
    let (tools, call) = match &opts.call {
        None => {
            let raw = fetch_tools_strict(&server, timeout, cancel)?;
            let tools = mcp::apply_manifest_def(&m, raw)?;
            (tools, None)
        }
        Some((tool, args)) => {
            let params = json!({"name": tool, "arguments": args});
            let result = server.request("tools/call", params, timeout, cancel, None)?;
            let is_error = validate_call_result(&result)?;
            (
                vec![],
                Some(CallReport {
                    tool: tool.clone(),
                    result,
                    is_error,
                }),
            )
        }
    };
    let op_latency = op_start.elapsed();
    let stderr = server.finish();
    let total_latency = started.elapsed();

    Ok(TestReport {
        plugin_id: m.id.clone(),
        prefix: m.mcp_prefix().to_owned(),
        server_name,
        server_version,
        protocol_version,
        init_latency,
        op_latency,
        total_latency,
        tools,
        call,
        stderr,
    })
}

struct TestEnv {
    vars: Vec<(String, OsString)>,
    redact: Vec<String>,
}

fn test_env(manifest: &Manifest, extra: &[(String, String)]) -> Result<TestEnv> {
    let norm = |k: &str| {
        if cfg!(windows) {
            k.to_ascii_uppercase()
        } else {
            k.to_owned()
        }
    };
    let mut all: BTreeMap<String, OsString> = std::env::vars_os()
        .filter_map(|(k, v)| Some((norm(&k.into_string().ok()?), v)))
        .collect();
    let mut overrides: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in extra {
        if k.is_empty() {
            return Err(other("--env variable name cannot be empty"));
        }
        if k.to_ascii_uppercase().starts_with("DETACHED_") {
            return Err(other(format!(
                "{k}: plugin env cannot start with DETACHED_"
            )));
        }
        overrides.insert(norm(k), v.clone());
    }
    for def in &manifest.settings {
        all.insert(norm(&def.env_key()), def.default_value().as_str().into());
    }
    for (k, v) in &overrides {
        all.insert(k.clone(), v.into());
    }
    for secret in &manifest.secrets {
        let key = norm(&secret.name);
        let value = overrides
            .get(&key)
            .filter(|v| !v.is_empty())
            .or(secret.default.as_ref());
        let Some(value) = value else {
            if secret.required {
                return Err(other(format!(
                    "{} requires secret {} (pass --env {}=<value>)",
                    manifest.name, secret.name, secret.name
                )));
            }
            all.remove(&key);
            continue;
        };
        all.insert(key, value.into());
    }
    if let Some(path) = all.get_mut("PATH") {
        let dirs: Vec<_> = std::env::split_paths(path)
            .filter(|d| d.is_absolute())
            .collect();
        *path = std::env::join_paths(dirs).unwrap_or_default();
    }
    if cfg!(windows) {
        all.insert("NODEFAULTCURRENTDIRECTORYINEXEPATH".into(), "1".into());
    }
    all.retain(|k, _| !k.to_ascii_uppercase().starts_with("DETACHED_"));
    let redact = crate::processes::redactions(
        extra
            .iter()
            .filter(|(k, _)| !k.eq_ignore_ascii_case("PATH"))
            .map(|(_, v)| v.as_str()),
    );
    Ok(TestEnv {
        vars: all.into_iter().collect(),
        redact,
    })
}

fn validate_init(init: &Value) -> Result<(Option<String>, Option<String>, Option<String>)> {
    let Some(obj) = init.as_object() else {
        return Err(other("MCP initialize result must be a JSON object"));
    };
    let protocol_version = match obj.get("protocolVersion") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        _ => {
            return Err(other(
                "MCP initialize result is missing a string protocolVersion",
            ));
        }
    };
    if let Some(caps) = obj.get("capabilities")
        && !caps.is_object()
    {
        return Err(other("MCP initialize capabilities must be a JSON object"));
    }
    let info = obj.get("serverInfo");
    if let Some(info) = info
        && !info.is_object()
    {
        return Err(other("MCP initialize serverInfo must be a JSON object"));
    }
    let name = info
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let version = info
        .and_then(|v| v.get("version"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok((name, version, protocol_version))
}

fn fetch_tools_strict(
    server: &Server,
    timeout: Duration,
    cancel: &Cancel,
) -> Result<Vec<ToolInfo>> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..mcp::MAX_PAGES {
        let params = match &cursor {
            Some(c) => json!({"cursor": c}),
            None => json!({}),
        };
        let result = server.request("tools/list", params, timeout, cancel, None)?;
        let Some(obj) = result.as_object() else {
            return Err(other("MCP tools/list result must be a JSON object"));
        };
        let Some(items) = obj.get("tools").and_then(Value::as_array) else {
            return Err(other("MCP tools/list result is missing a `tools` array"));
        };
        for (i, item) in items.iter().enumerate() {
            let Some(tool_obj) = item.as_object() else {
                return Err(other(format!("tools[{i}] must be a JSON object")));
            };
            let Some(name) = tool_obj
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Err(other(format!(
                    "tools[{i}] is missing a non-empty string `name`"
                )));
            };
            let description = match tool_obj.get("description") {
                None => String::new(),
                Some(Value::String(s)) => s.clone(),
                Some(_) => {
                    return Err(other(format!("tools[{i}].description must be a string")));
                }
            };
            let input_schema = match tool_obj.get("inputSchema") {
                None => json!({"type": "object", "properties": {}}),
                Some(v) if v.is_object() => v.clone(),
                Some(_) => {
                    return Err(other(format!(
                        "tools[{i}].inputSchema must be a JSON object"
                    )));
                }
            };
            let read_only = item["annotations"]["readOnlyHint"].as_bool() == Some(true);
            let destructive = item["annotations"]["destructiveHint"].as_bool() == Some(true);
            tools.push(ToolInfo {
                name: name.to_owned(),
                description,
                input_schema,
                read_only: read_only && !destructive,
                always_confirm: destructive,
            });
        }
        match obj
            .get("nextCursor")
            .and_then(Value::as_str)
            .filter(|c| !c.is_empty())
        {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    Ok(tools)
}

fn validate_call_result(result: &Value) -> Result<bool> {
    let Some(obj) = result.as_object() else {
        return Err(other("MCP tools/call result must be a JSON object"));
    };
    let Some(content) = obj.get("content").and_then(Value::as_array) else {
        return Err(other("MCP tools/call result is missing a `content` array"));
    };
    for (i, item) in content.iter().enumerate() {
        let Some(entry) = item.as_object() else {
            return Err(other(format!("content[{i}] must be a JSON object")));
        };
        if !entry.get("type").is_some_and(Value::is_string) {
            return Err(other(format!("content[{i}] is missing a string `type`")));
        }
    }
    let is_error = match obj.get("isError") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(other("MCP tools/call `isError` must be a boolean")),
    };
    Ok(is_error)
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;

    use super::*;

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn path_with(bin: &Path) -> String {
        let mut dirs = vec![bin.to_path_buf()];
        if let Some(existing) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&existing));
        }
        std::env::join_paths(dirs)
            .unwrap()
            .to_string_lossy()
            .into_owned()
    }

    fn fake_mcp_bin(root: &Path) -> PathBuf {
        let bin = root.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(
            crate::testutil::fake_mcp(),
            bin.join(format!("fake-mcp{EXE_SUFFIX}")),
        )
        .unwrap();
        bin
    }

    #[test]
    fn scaffold_creates_valid_mcp_and_table_plugins_and_rejects_unimplemented_templates() {
        let dir = tempfile::tempdir().unwrap();
        for (id, tpl, script) in [
            ("demo-mcp", Template::Mcp, "server.py"),
            ("demo-table", Template::Table, "items.py"),
            (
                "very-long-plugin-identifier-for-mcp-test",
                Template::Mcp,
                "server.py",
            ),
        ] {
            let out = scaffold(dir.path(), id, tpl).unwrap();
            assert!(out.join("plugin.toml").is_file());
            assert!(out.join(script).is_file());
            assert!(out.join("README.md").is_file());
            let readme = fs::read_to_string(out.join("README.md")).unwrap();
            assert!(readme.contains("detached-cli plugin new"));
            assert!(readme.contains("detached-cli plugin check"));
            assert!(readme.contains("detached-cli plugin test"));
            let problems = check(&out);
            assert!(problems.is_empty(), "{id}: {problems:?}");
        }
        assert!(scaffold(dir.path(), "demo-mcp", Template::Mcp).is_err());
        for skipped in ["hook", "skills", "tracker"] {
            let err = Template::parse(skipped).unwrap_err().to_string();
            assert!(err.contains("not available on this branch"), "{err}");
        }
    }

    #[test]
    fn check_accepts_good_manifests_and_reports_all_bad_keys() {
        for example in ["outline", "slack-ci", "linear"] {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../docs/plugins")
                .join(example);
            assert!(check(&dir).is_empty(), "{example}: {:?}", check(&dir));
        }

        let good = tempfile::tempdir().unwrap();
        put(
            &good.path().join("plugin.toml"),
            "detached = 2\nid = \"good\"\nname = \"Good\"\n[mcp]\nrun = [\"python3\", \"{plugin_dir}/srv.py\"]\ntools = [\"ping\"]\n",
        );
        put(&good.path().join("srv.py"), "");
        put(
            &good.path().join("skills/find-docs/SKILL.md"),
            "---\nname: find-docs\ndescription: \"Search docs\"\n---\nUse it.\n",
        );
        assert!(check(good.path()).is_empty(), "{:?}", check(good.path()));

        let bad = tempfile::tempdir().unwrap();
        put(
            &bad.path().join("plugin.toml"),
            "detached = 2\n\
             id = \"Bad_Id\"\n\
             name = \"\"\n\
             extra_root = 1\n\
             themes = [\"missing.json\"]\n\
             [mcp]\n\
             run = [\"uvx\", \"mcp-outline\", \"{plugin_dir}/missing.py\"]\n\
             tools = [\"a_very_long_tool_name_that_exceeds_limit\"]\n\
             bogus_mcp = true\n\
             [[secrets]]\n\
             name = \"DETACHED_LEAK\"\n\
             title = \"Leak\"\n\
             extra_sec = 2\n",
        );
        put(
            &bad.path().join("skills/broken/SKILL.md"),
            "---\nname: wrong-name\n---\nNo description.\n",
        );
        put(&bad.path().join("skills/no-md/notes.txt"), "hi");

        let problems = check(bad.path());
        let keys: Vec<&str> = problems.iter().map(|p| p.key.as_str()).collect();
        for expected in [
            "extra_root",
            "mcp.bogus_mcp",
            "secrets[0].extra_sec",
            "id",
            "name",
            "themes[0]",
            "mcp.run",
            "mcp.run[2]",
            "mcp.tools[0]",
            "secrets[0].name",
            "skills/broken/SKILL.md",
            "skills/no-md",
        ] {
            assert!(
                keys.contains(&expected),
                "missing key {expected} in {problems:?}"
            );
        }

        // Long id with [mcp], no prefix, and no tools cannot expose any tool under 36 chars.
        let long_id = "a-long-plugin-id-with-34-chars-xyz";
        assert_eq!(long_id.len(), 34);
        let long_id_dir = tempfile::tempdir().unwrap();
        put(
            &long_id_dir.path().join("plugin.toml"),
            &format!(
                "detached = 2\nid = \"{long_id}\"\nname = \"Long\"\n[mcp]\nrun = [\"python3\", \"{{plugin_dir}}/srv.py\"]\n"
            ),
        );
        put(&long_id_dir.path().join("srv.py"), "");
        let long_problems = check(long_id_dir.path());
        assert!(
            long_problems.iter().any(|p| p.key == "mcp.prefix"),
            "expected mcp.prefix problem in {long_problems:?}"
        );
    }

    #[test]
    fn test_plugin_runs_fake_mcp_validates_responses_and_redacts_stderr() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = fake_mcp_bin(tmp.path());
        let path_env = path_with(&bin);

        let plugin_dir = tmp.path().join("demo");
        put(
            &plugin_dir.join("plugin.toml"),
            "detached = 2\n\
             id = \"demo\"\n\
             name = \"Demo\"\n\
             [mcp]\n\
             run = [\"fake-mcp\", \"{plugin_dir}/arg.txt\"]\n\
             tools = [\"read_item\", \"write_item\"]\n\
             always_confirm = [\"write_item\"]\n\
             [[secrets]]\n\
             name = \"API_TOKEN\"\n\
             title = \"Token\"\n\
             required = true\n\
             [[secrets]]\n\
             name = \"API_URL\"\n\
             title = \"URL\"\n\
             default = \"https://default.example/api\"\n\
             [[secrets]]\n\
             name = \"OPTIONAL_KEY\"\n\
             title = \"Optional\"\n\
             required = false\n",
        );
        put(&plugin_dir.join("arg.txt"), "ok");

        let cancel = Cancel::default();
        // Missing required secret fails cleanly.
        let missing = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![("PATH".into(), path_env.clone())],
                ..Default::default()
            },
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(missing.contains("requires secret API_TOKEN"), "{missing}");

        // tools/list works headlessly with env and reports latency + server info.
        let secret = "super-secret-token-1234";
        let list_report = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![
                    ("PATH".into(), path_env.clone()),
                    ("API_TOKEN".into(), secret.into()),
                ],
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        assert_eq!(list_report.server_name.as_deref(), Some("fake-mcp"));
        assert_eq!(list_report.tools.len(), 2);
        assert!(list_report.tools[0].read_only);
        assert!(list_report.tools[1].always_confirm);
        assert!(list_report.stderr.contains("fake_mcp ready"));

        // --call executes one tool, passes secret & default, and redacts secret from stderr.
        let call_report = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![
                    ("PATH".into(), path_env.clone()),
                    ("API_TOKEN".into(), secret.into()),
                ],
                call: Some(("read_item".into(), json!({"key": "stderr_env:API_TOKEN"}))),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        let call = call_report.call.as_ref().unwrap();
        assert!(!call.is_error);
        assert_eq!(call.result["content"][0]["text"], "logged");
        assert!(
            call_report.stderr.contains("leaked: [redacted]"),
            "{}",
            call_report.stderr
        );
        assert!(!call_report.stderr.contains(secret));
        assert!(call_report.total_latency >= call_report.init_latency);

        // Empty --env overrides fall back to secret defaults and keep empty optional secrets unset.
        let env_report = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![
                    ("PATH".into(), path_env.clone()),
                    ("API_TOKEN".into(), secret.into()),
                    ("API_URL".into(), String::new()),
                    ("OPTIONAL_KEY".into(), String::new()),
                ],
                call: Some(("read_item".into(), json!({"key": "env"}))),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        let child_env: BTreeMap<String, String> = serde_json::from_str(
            env_report.call.unwrap().result["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            child_env.get("API_URL").map(String::as_str),
            Some("https://default.example/api")
        );
        assert!(!child_env.contains_key("OPTIONAL_KEY"));

        // {plugin_dir} expands to the canonical plugin path in MCP args.
        let args_report = test_plugin(
            &plugin_dir,
            &TestOptions {
                env: vec![
                    ("PATH".into(), path_env.clone()),
                    ("API_TOKEN".into(), secret.into()),
                ],
                call: Some(("read_item".into(), json!({"key": "args"}))),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
        let child_args: Vec<String> = serde_json::from_str(
            args_report.call.unwrap().result["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        let expected_arg = crate::os::canonical(&plugin_dir)
            .unwrap()
            .join("arg.txt")
            .to_string_lossy()
            .into_owned();
        assert_eq!(child_args, vec![expected_arg]);

        // --hook reports cleanly that hooks are not on this branch.
        let hook_err = test_plugin(
            &plugin_dir,
            &TestOptions {
                hook: Some("pipeline.failed".into()),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(
            hook_err.contains("not available on this branch"),
            "{hook_err}"
        );

        // Exposed tool name over 36 chars fails tools/list validation.
        let long_dir = tmp.path().join("long-name-plugin");
        put(
            &long_dir.join("plugin.toml"),
            "detached = 2\nid = \"long-name-plugin\"\nname = \"Long\"\n[mcp]\nrun = [\"fake-mcp\", \"--long-tool\"]\n",
        );
        let long_err = test_plugin(
            &long_dir,
            &TestOptions {
                env: vec![("PATH".into(), path_env)],
                ..Default::default()
            },
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(long_err.contains("max 36"), "{long_err}");
    }
}
