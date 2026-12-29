//! UI state that persists, in `ui.json` in the config dir. Keys carry their owner's prefix
//! (`sidebar.`, `size.`, `tree.`, `viewer.`, ...); ranges are the owner's to clamp.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use detached_core::error::Result;
use detached_core::settings::{FileProblem, read_json};
use detached_core::{logger, store};
use gpui::{App, Global, Subscription, Task};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::blocking;
use crate::doc::Doc;

const DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct UiState {
    file: Option<PathBuf>,
    values: Map<String, Value>,
    /// Grows with each change.
    version: u64,
    on_disk: Arc<Mutex<u64>>,
    dirty: bool,
    pending: Option<Task<()>>,
    /// The first change that is not on its way to the disk.
    first: Option<Instant>,
    /// The last write failed, and the person was told.
    failed: bool,
    quitting: bool,
    _quit: Option<Subscription>,
}

impl Global for UiState {}

impl UiState {
    /// Writes the values as they are now, unless newer ones are on disk by the time it runs.
    fn write(&self) -> impl FnOnce() -> Result<()> + use<> {
        let (file, values) = (self.file.clone(), self.values.clone());
        let (version, on_disk) = (self.version, self.on_disk.clone());
        move || {
            let mut on_disk = on_disk.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(file) = file
                && *on_disk < version
            {
                write(&file, &values)?;
                *on_disk = version;
            }
            Ok(())
        }
    }
}

pub fn load(dir: &Path) -> (UiState, Option<FileProblem>) {
    let file = dir.join("ui.json");
    match read_json(&file, true) {
        Ok(values) => {
            let mut values = values.unwrap_or_default();
            let renamed = council(&mut values);
            let dirty = archive(&mut values) | queues(&mut values) || renamed;
            (
                UiState {
                    file: Some(file),
                    values,
                    dirty,
                    ..UiState::default()
                },
                None,
            )
        }
        Err(problem) => {
            let file = problem.backup.as_ref().map(|_| file);
            (
                UiState {
                    file,
                    ..UiState::default()
                },
                Some(problem),
            )
        }
    }
}

pub fn install(mut state: UiState, cx: &mut App) {
    let dirty = std::mem::take(&mut state.dirty);
    state._quit = Some(cx.on_app_quit(|cx| {
        if cx.has_global::<UiState>() {
            cx.global_mut::<UiState>().quitting = true;
            flush(cx);
        }
        std::future::ready(())
    }));
    cx.set_global(state);
    if dirty {
        schedule_write(cx);
    }
}

pub fn init(dir: &Path, cx: &mut App) {
    let (state, problem) = load(dir);
    install(state, cx);
    if let Some(problem) = problem {
        crate::activity::Activity::config_problem(&problem, cx);
    }
}

/// None when unset or of another type.
pub fn get<T: DeserializeOwned>(key: &str, cx: &App) -> Option<T> {
    T::deserialize(value(key, cx)?).ok()
}

pub fn value<'a>(key: &str, cx: &'a App) -> Option<&'a Value> {
    cx.try_global::<UiState>()?.values.get(key)
}

pub fn values(cx: &App) -> impl Iterator<Item = (&String, &Value)> {
    cx.try_global::<UiState>()
        .into_iter()
        .flat_map(|s| &s.values)
}

/// Whether the list of names under `key` has `name`.
pub fn has(key: &str, name: &str, cx: &App) -> bool {
    value(key, cx)
        .and_then(Value::as_array)
        .is_some_and(|names| names.iter().any(|n| n == name))
}

/// Puts `name` in the list under `key`, or takes it out.
pub fn keep(key: &str, name: &str, on: bool, cx: &mut App) {
    let mut names: Vec<String> = get(key, cx).unwrap_or_default();
    names.retain(|n| n != name);
    if on {
        names.push(name.into());
    }
    set(key, names, cx);
}

/// Stores `value` in memory and writes `ui.json` off the UI thread after a short debounce.
pub fn set(key: &str, value: impl Serialize, cx: &mut App) {
    let Ok(value) = serde_json::to_value(value) else {
        return;
    };
    let s = cx.default_global::<UiState>();
    if s.values.get(key) == Some(&value) {
        return;
    }
    s.values.insert(key.into(), value);
    schedule_write(cx);
}

/// Forgets `key` in memory and writes `ui.json` off the UI thread after a short debounce.
pub fn remove(key: &str, cx: &mut App) {
    if value(key, cx).is_some() {
        cx.global_mut::<UiState>().values.remove(key);
        schedule_write(cx);
    }
}

fn schedule_write(cx: &mut App) {
    let s = cx.default_global::<UiState>();
    if s.file.is_none() {
        return;
    }
    s.version += 1;
    if s.quitting {
        return flush(cx);
    }
    let mut first = s.first;
    let rest = blocking::until_rest(&mut first, DEBOUNCE, cx);
    let task = crate::spawn(cx, async move |cx| {
        cx.background_executor().timer(rest).await;
        let done = cx.update(|cx| {
            cx.try_global::<UiState>()?;
            let s = cx.global_mut::<UiState>();
            s.first = None;
            let write = s.write();
            Some(blocking::save(cx, write))
        });
        if let Some(done) = done {
            let written = done.await;
            cx.update(|cx| {
                let s = cx.default_global::<UiState>();
                s.pending = None;
                let told = std::mem::replace(&mut s.failed, written.is_err());
                if let Err(e) = written
                    && !told
                {
                    let e = format!("Could not save drafts and the layout to ui.json: {e}");
                    crate::activity::say(e, true, cx);
                }
            });
        }
    });
    let s = cx.default_global::<UiState>();
    (s.pending, s.first) = (Some(task), first);
}

/// Writes what is not on disk yet, before it returns.
pub fn flush(cx: &mut App) {
    if !cx.has_global::<UiState>() {
        return;
    }
    let s = cx.global_mut::<UiState>();
    (s.pending, s.first) = (None, None);
    if let Err(e) = s.write()() {
        logger::warn("ui.json", format!("Could not save it: {e}"));
    }
}

const ARCHIVE_TABS: &str = "archive.tabs";

#[derive(Deserialize, Serialize)]
pub struct ArchivedTab {
    pub workspace: Option<String>,
    pub doc: Doc,
}

pub fn archived_tabs(cx: &App) -> Vec<ArchivedTab> {
    get(ARCHIVE_TABS, cx).unwrap_or_default()
}

pub fn assign_archived_tabs(workspace: Option<String>, cx: &mut App) {
    if let Some(workspace) = workspace {
        let mut tabs = archived_tabs(cx);
        if tabs.iter().any(|tab| tab.workspace.is_none()) {
            for tab in &mut tabs {
                tab.workspace.get_or_insert_with(|| workspace.clone());
            }
            set(ARCHIVE_TABS, tabs, cx);
        }
    }
}

pub fn forget_archived_tabs(workspace: &str, cx: &mut App) {
    let mut tabs = archived_tabs(cx);
    let before = tabs.len();
    tabs.retain(|tab| tab.workspace.as_deref() != Some(workspace));
    if tabs.len() != before {
        set(ARCHIVE_TABS, tabs, cx);
    }
}

fn archive(values: &mut Map<String, Value>) -> bool {
    fn collect(panel: &Value, tabs: &mut Vec<ArchivedTab>) {
        if panel.get("panel_name").and_then(Value::as_str) == Some("doc")
            && let Some(saved) = panel.pointer("/info/panel")
            && saved.get("session").is_none()
        {
            let mut saved = saved.clone();
            if let Some(doc) = saved.get_mut("doc").and_then(Value::as_object_mut) {
                for (old, new) in [
                    ("Panel", "Council"),
                    ("PanelTask", "CouncilTask"),
                    ("PanelStats", "CouncilStats"),
                ] {
                    if let Some(value) = doc.remove(old) {
                        doc.insert(new.into(), value);
                    }
                }
            }
            if let Ok(tab) = serde_json::from_value::<ArchivedTab>(saved)
                && !matches!(tab.doc, Doc::NewTab | Doc::PastChat { .. })
            {
                tabs.push(tab);
            }
        }
        if let Some(children) = panel.get("children").and_then(Value::as_array) {
            for child in children {
                collect(child, tabs);
            }
        }
    }

    if values.contains_key(ARCHIVE_TABS) {
        return false;
    }
    let Some(layout) = values.get("dock.layout") else {
        return false;
    };
    let mut tabs = vec![];
    for path in [
        "/center",
        "/left_dock/panel",
        "/right_dock/panel",
        "/bottom_dock/panel",
    ] {
        if let Some(root) = layout.pointer(path) {
            collect(root, &mut tabs);
        }
    }
    if let Ok(tabs) = serde_json::to_value(tabs) {
        values.insert(ARCHIVE_TABS.into(), tabs);
        return true;
    }
    false
}

fn council(values: &mut Map<String, Value>) -> bool {
    let old: Vec<_> = values
        .keys()
        .filter_map(|k| renamed(k).map(|n| (k.clone(), n)))
        .collect();
    let moved = !old.is_empty();
    for (k, new) in old {
        if let Some(v) = values.remove(&k) {
            values.entry(new).or_insert(v);
        }
    }
    moved
}

/// A chat's queue was kept as texts beside the draft.
fn queues(values: &mut Map<String, Value>) -> bool {
    let mut moved = vec![];
    for (key, value) in values.iter_mut() {
        if let Some(chat) = key.strip_prefix("chat.kept.")
            && let Some(Value::Array(texts)) = value.as_object_mut().and_then(|v| v.remove("queue"))
            && !texts.is_empty()
        {
            let queue = texts
                .iter()
                .map(|text| json!({"text": text, "waits": true}));
            let queue = json!({"queue": queue.collect::<Vec<_>>()});
            moved.push((format!("chat.queue.{chat}"), queue));
        }
    }
    let any = !moved.is_empty();
    values.extend(moved);
    any
}

fn renamed(key: &str) -> Option<String> {
    [("panels.", "council."), ("size.panel.", "size.council.")]
        .into_iter()
        .find_map(|(old, new)| Some(format!("{new}{}", key.strip_prefix(old)?)))
}

fn write(file: &Path, values: &Map<String, Value>) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(values)?;
    store::atomic(file, &bytes)
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn keeps_values_across_launches(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            assert_eq!(get::<f64>("size.repos", cx), None);
            set("size.repos", 320.0, cx);
            set("sidebar.collapsed", ["workspace:Default"], cx);
            assert_eq!(
                get::<bool>("size.repos", cx),
                None,
                "another type reads as unset"
            );
            flush(cx);
            init(dir.path(), cx);
            assert_eq!(get::<f64>("size.repos", cx), Some(320.0));
            assert_eq!(
                get::<Vec<String>>("sidebar.collapsed", cx).unwrap(),
                ["workspace:Default"]
            );
            remove("size.repos", cx);
            assert_eq!(get::<f64>("size.repos", cx), None);
            flush(cx);
            init(dir.path(), cx);
            assert_eq!(get::<f64>("size.repos", cx), None);
        });
    }

    #[gpui::test]
    async fn one_who_types_without_a_rest_is_written_too(cx: &mut TestAppContext) {
        cx.update(blocking::init);
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| init(dir.path(), cx));
        cx.executor().allow_parking();
        for n in 0..20 {
            cx.update(|cx| set("today.draft", format!("{n} words"), cx));
            cx.executor().advance_clock(DEBOUNCE / 2);
            cx.run_until_parked();
        }
        cx.update(|cx| blocking::save(cx, || ())).await;
        let written = std::fs::read_to_string(dir.path().join("ui.json")).unwrap();
        assert!(written.contains("words"));
    }

    #[gpui::test]
    fn a_slow_write_puts_nothing_older_over_what_the_quit_wrote(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            set("size.repos", 320.0, cx);
            let slow = cx.global::<UiState>().write();
            set("size.repos", 400.0, cx);
            flush(cx);
            slow().unwrap();
            init(dir.path(), cx);
            assert_eq!(get::<f64>("size.repos", cx), Some(400.0));
        });
    }

    #[gpui::test]
    fn migrates_archived_tabs_once_and_keeps_old_layout_keys(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let doc = serde_json::json!({"Panel": {"repo": "/r", "task": "t", "round": "01"}});
        let tab = |doc| {
            serde_json::json!({"panel_name": "doc", "children": [],
                "info": {"panel": {"doc": doc, "keep": true}}})
        };
        let app =
            serde_json::json!({"panel_name": "panels", "children": [], "info": {"panel": null}});
        let old = serde_json::json!({
            "panels.mode": 1,
            "panels.expanded./r.t.bugs": true,
            "size.panel.findings.list": 400.0,
            "size.repos": 320.0,
            "dock.layout": {"center": {"panel_name": "TabPanel", "children": [
                tab(doc.clone()),
                tab(serde_json::json!({"PanelTask": {"repo": "/r", "task": "t"}})),
                tab(serde_json::json!({"PanelStats": {"repo": "/r"}})),
                tab(serde_json::json!({"Gone": {"repo": "/r"}})),
                serde_json::json!({"panel_name": "doc", "info": {"panel": {
                    "doc": {"PanelStats": {"repo": "/live"}}, "session": "main"
                }}}),
                app,
            ]}},
            "tabs.ws1": {"category": "chats", "selected": {"chats": doc}},
        });
        std::fs::write(dir.path().join("ui.json"), old.to_string()).unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            init(dir.path(), cx);
            assert_eq!(get::<u32>("council.mode", cx), Some(1));
            assert_eq!(get::<bool>("council.expanded./r.t.bugs", cx), Some(true));
            assert_eq!(get::<f64>("size.council.findings.list", cx), Some(400.0));
            assert_eq!(get::<f64>("size.repos", cx), Some(320.0));
            assert_eq!(get::<u32>("panels.mode", cx), None);
            let tabs = archived_tabs(cx);
            assert_eq!(tabs.len(), 3);
            let layout = get::<Value>(ARCHIVE_TABS, cx).unwrap().to_string();
            for name in [r#""Council":"#, r#""CouncilTask":"#, r#""CouncilStats":"#] {
                assert!(layout.contains(name), "{name} in {layout}");
            }
            assert!(!layout.contains("\"Panel") && !layout.contains("\"panels\""));
            assert_eq!(get::<Value>("dock.layout", cx).unwrap(), old["dock.layout"]);
            assert_eq!(get::<Value>("tabs.ws1", cx).unwrap(), old["tabs.ws1"]);
            assign_archived_tabs(Some("ws1".into()), cx);
            assert!(
                archived_tabs(cx)
                    .iter()
                    .all(|tab| tab.workspace.as_deref() == Some("ws1"))
            );
            forget_archived_tabs("ws1", cx);
            flush(cx);
            init(dir.path(), cx);
            assert!(archived_tabs(cx).is_empty());
        });
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("ui.json")).unwrap()).unwrap();
        assert!(saved.get("council.mode").is_some(), "written back");
    }

    #[gpui::test]
    fn the_texts_of_an_old_queue_move_to_the_queue_of_their_chat(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let old = json!({
            "chat.kept.ws.main./r.0": {"text": "a draft", "files": ["/r/a.txt"], "queue": ["one", "two"]},
            "chat.kept.ws.main./r.1": {"text": "", "queue": [], "cut": true},
        });
        std::fs::write(dir.path().join("ui.json"), old.to_string()).unwrap();
        cx.update(|cx| {
            init(dir.path(), cx);
            let kept = json!({"text": "a draft", "files": ["/r/a.txt"]});
            assert_eq!(value("chat.kept.ws.main./r.0", cx), Some(&kept));
            let queue = json!({"queue": [
                {"text": "one", "waits": true},
                {"text": "two", "waits": true},
            ]});
            assert_eq!(value("chat.queue.ws.main./r.0", cx), Some(&queue));
            assert_eq!(value("chat.queue.ws.main./r.1", cx), None);
        });
    }

    #[gpui::test]
    fn a_broken_file_is_backed_up_and_the_defaults_can_be_saved(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let bad = "{not json";
        std::fs::write(dir.path().join("ui.json"), bad).unwrap();
        cx.update(|cx| {
            crate::activity::init(cx);
            init(dir.path(), cx);
            let activity = crate::activity::Activity::global(cx);
            let backup = dir.path().join("ui.json.bad");
            assert_eq!(activity.read(cx).notices[0].reveal.as_ref(), Some(&backup));
            assert_eq!(std::fs::read_to_string(backup).unwrap(), bad);
            assert_eq!(get::<bool>("tree.nesting", cx), None);
            set("tree.nesting", false, cx);
            flush(cx);
            init(dir.path(), cx);
            assert_eq!(get::<bool>("tree.nesting", cx), Some(false));
        });
    }

    #[gpui::test]
    fn setting_an_equal_value_skips_disk_write(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        cx.update(|cx| {
            init(dir.path(), cx);
            set("size.repos", 320.0, cx);
            flush(cx);
        });
        std::fs::remove_file(&file).unwrap();
        cx.update(|cx| {
            set("size.repos", 320.0, cx);
            assert!(cx.global::<UiState>().pending.is_none());
        });
        cx.executor().advance_clock(DEBOUNCE * 2);
        cx.run_until_parked();
        assert!(!file.exists());
    }

    #[gpui::test]
    fn burst_sets_debounce_into_one_background_write(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        cx.executor().allow_parking();
        cx.update(|cx| {
            init(dir.path(), cx);
            set("a", 1, cx);
            set("b", 2, cx);
            set("a", 3, cx);
        });
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        assert!(!file.exists());

        cx.update(|cx| set("c", 4, cx));
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
        assert!(!file.exists());

        cx.executor().advance_clock(Duration::from_millis(250));
        crate::wait_until(cx, |cx| cx.global::<UiState>().pending.is_none());
        let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["a"], 3);
        assert_eq!(saved["b"], 2);
        assert_eq!(saved["c"], 4);
    }

    #[gpui::test]
    fn a_write_that_failed_is_told_of_and_made_at_the_quit(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        cx.update(|cx| {
            crate::activity::init(cx);
            init(dir.path(), cx);
        });
        std::fs::create_dir(&file).unwrap();
        for n in 0..2 {
            cx.update(|cx| set("a", n, cx));
            cx.executor().advance_clock(DEBOUNCE);
            crate::wait_until(cx, |cx| cx.global::<UiState>().pending.is_none());
        }
        cx.read(|cx| {
            let log = &crate::activity::Activity::global(cx).read(cx).log;
            assert_eq!(log.len(), 1);
            assert_eq!(log[0].count, 1);
            assert!(log[0].text.contains("ui.json"), "{}", log[0].text);
        });
        std::fs::remove_dir(&file).unwrap();
        cx.update(|cx| cx.shutdown());
        let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["a"], 1);
    }

    #[gpui::test]
    fn quit_flushes_pending_and_later_quit_hook_writes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ui.json");
        cx.update(|cx| {
            init(dir.path(), cx);
            cx.on_app_quit(|cx| {
                set("dock.layout", "saved-on-quit", cx);
                async {}
            })
            .detach();
            set("before.quit", 1, cx);
        });
        assert!(!file.exists());
        cx.update(|cx| cx.shutdown());
        let saved: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["before.quit"], 1);
        assert_eq!(saved["dock.layout"], "saved-on-quit");
    }
}
