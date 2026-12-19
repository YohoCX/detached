//! UI state that persists, in `ui.json` in the config dir. Keys carry their owner's prefix
//! (`sidebar.`, `size.`, `tree.`, `viewer.`, ...); ranges are the owner's to clamp.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::settings::{FileProblem, read_json};
use detached_core::store;
use futures::channel::oneshot;
use gpui::{App, Global, Task};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::blocking;
use crate::doc::Doc;

const DEBOUNCE: Duration = Duration::from_millis(500);

static GENERATION: AtomicU64 = AtomicU64::new(0);

struct QuitHook;

impl Global for QuitHook {}

#[derive(Default)]
struct Writer {
    last: Mutex<u64>,
    #[cfg(test)]
    writes: AtomicU64,
}

struct WriteJob {
    file: PathBuf,
    version: u64,
    values: Map<String, Value>,
}

struct QuitFlush {
    job: Option<WriteJob>,
    started: bool,
}

#[derive(Default)]
pub struct UiState {
    file: Option<PathBuf>,
    values: Map<String, Value>,
    generation: u64,
    version: u64,
    dirty: bool,
    writing: bool,
    quitting: bool,
    pending: Option<Task<()>>,
    quit_flush: Option<Arc<Mutex<QuitFlush>>>,
    writer: Arc<Writer>,
}

impl Global for UiState {}

pub fn load(dir: &Path) -> (UiState, Option<FileProblem>) {
    let file = dir.join("ui.json");
    match read_json(&file, true) {
        Ok(values) => {
            let mut values = values.unwrap_or_default();
            let renamed = council(&mut values);
            if archive(&mut values) || renamed {
                let _ = write(&file, &values);
            }
            (
                UiState {
                    file: Some(file),
                    values,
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
    state.generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    cx.set_global(state);
    if !cx.has_global::<QuitHook>() {
        cx.set_global(QuitHook);
        cx.on_app_quit(|cx| {
            let flush = if cx.has_global::<UiState>() {
                let s = cx.global_mut::<UiState>();
                s.pending = None;
                s.quitting = true;
                let job = if s.dirty || s.writing {
                    s.dirty = false;
                    s.file.clone().map(|file| WriteJob {
                        file,
                        version: s.version,
                        values: s.values.clone(),
                    })
                } else {
                    None
                };
                let slot = Arc::new(Mutex::new(QuitFlush {
                    job,
                    started: false,
                }));
                s.quit_flush = Some(slot.clone());
                Some((s.writer.clone(), slot))
            } else {
                None
            };
            async move {
                let Some((writer, slot)) = flush else {
                    return;
                };
                let job = {
                    let mut q = slot.lock().unwrap_or_else(|e| e.into_inner());
                    q.started = true;
                    q.job.take()
                };
                let Some(job) = job else {
                    return;
                };
                let (done, wait) = oneshot::channel();
                // Wait directly on the worker; shutdown holds App and cannot run cx.spawn.
                blocking::submit(Box::new(move || {
                    write_version(&writer, &job.file, job.version, &job.values);
                    let _ = done.send(());
                }));
                let _ = wait.await;
            }
        })
        .detach();
    }
}

pub fn generation(cx: &App) -> u64 {
    cx.try_global::<UiState>().map_or(0, |s| s.generation)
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
    let Some(file) = s.file.clone() else {
        return;
    };
    s.version += 1;
    if s.quitting {
        let job = WriteJob {
            file,
            version: s.version,
            values: s.values.clone(),
        };
        if let Some(slot) = &s.quit_flush {
            let mut q = slot.lock().unwrap_or_else(|e| e.into_inner());
            if !q.started {
                q.job = Some(job);
                return;
            }
        }
        let writer = s.writer.clone();
        write_version(&writer, &job.file, job.version, &job.values);
        return;
    }
    s.dirty = true;
    let task = crate::spawn(cx, async move |cx| {
        cx.background_executor().timer(DEBOUNCE).await;
        cx.update(save_async);
    });
    cx.default_global::<UiState>().pending = Some(task);
}

fn save_async(cx: &mut App) {
    if !cx.has_global::<UiState>() {
        return;
    }
    let s = cx.global_mut::<UiState>();
    s.pending = None;
    if !s.dirty || s.writing || s.quitting {
        return;
    }
    let Some(file) = s.file.clone() else {
        return;
    };
    let version = s.version;
    let values = s.values.clone();
    let writer = s.writer.clone();
    s.dirty = false;
    s.writing = true;
    let done = blocking::run(cx, move || {
        write_version(&writer, &file, version, &values);
        writer
    });
    crate::spawn(cx, async move |cx| {
        let writer = done.await;
        cx.update(|cx| {
            if !cx.has_global::<UiState>() {
                return;
            }
            let s = cx.global_mut::<UiState>();
            if !Arc::ptr_eq(&s.writer, &writer) {
                return;
            }
            s.writing = false;
            if s.dirty && s.pending.is_none() && !s.quitting {
                save_async(cx);
            }
        });
    })
    .detach();
}

/// Writes any pending UI state to disk synchronously (called in tests).
pub fn flush(cx: &mut App) {
    if !cx.has_global::<UiState>() {
        return;
    }
    let s = cx.global_mut::<UiState>();
    s.pending = None;
    let queued = s.quit_flush.as_ref().is_some_and(|slot| {
        slot.lock()
            .unwrap_or_else(|e| e.into_inner())
            .job
            .take()
            .is_some()
    });
    if !s.dirty && !s.writing && !queued {
        return;
    }
    let Some(file) = s.file.clone() else {
        return;
    };
    let version = s.version;
    let values = s.values.clone();
    let writer = s.writer.clone();
    s.dirty = false;
    write_version(&writer, &file, version, &values);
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
                && !matches!(tab.doc, Doc::SessionArchive | Doc::PastChat { .. })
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

fn renamed(key: &str) -> Option<String> {
    [("panels.", "council."), ("size.panel.", "size.council.")]
        .into_iter()
        .find_map(|(old, new)| Some(format!("{new}{}", key.strip_prefix(old)?)))
}

fn write(file: &Path, values: &Map<String, Value>) -> detached_core::error::Result<()> {
    let bytes = serde_json::to_vec_pretty(values)?;
    store::atomic(file, &bytes)
}

fn write_version(writer: &Writer, file: &Path, version: u64, values: &Map<String, Value>) {
    let Ok(bytes) = serde_json::to_vec_pretty(values) else {
        return;
    };
    let mut last = writer.last.lock().unwrap_or_else(|e| e.into_inner());
    if version <= *last {
        return;
    }
    if store::atomic(file, &bytes).is_ok() {
        *last = version;
        #[cfg(test)]
        writer.writes.fetch_add(1, Ordering::Relaxed);
    }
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
        let writer = cx.update(|cx| {
            init(dir.path(), cx);
            set("size.repos", 320.0, cx);
            flush(cx);
            cx.global::<UiState>().writer.clone()
        });
        assert_eq!(writer.writes.load(Ordering::Relaxed), 1);
        cx.update(|cx| {
            set("size.repos", 320.0, cx);
            let s = cx.global::<UiState>();
            assert!(!s.dirty && s.pending.is_none());
        });
        cx.executor().advance_clock(DEBOUNCE * 2);
        cx.run_until_parked();
        assert_eq!(writer.writes.load(Ordering::Relaxed), 1);
    }

    #[gpui::test]
    fn burst_sets_debounce_into_one_background_write(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.executor().allow_parking();
        let writer = cx.update(|cx| {
            init(dir.path(), cx);
            cx.global::<UiState>().writer.clone()
        });
        cx.update(|cx| {
            set("a", 1, cx);
            set("b", 2, cx);
            set("a", 3, cx);
        });
        assert!(!dir.path().join("ui.json").exists());
        assert_eq!(writer.writes.load(Ordering::Relaxed), 0);

        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        assert_eq!(writer.writes.load(Ordering::Relaxed), 0);

        cx.update(|cx| set("c", 4, cx));
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
        assert_eq!(writer.writes.load(Ordering::Relaxed), 0);

        cx.executor().advance_clock(Duration::from_millis(250));
        crate::wait_until(cx, |_| writer.writes.load(Ordering::Relaxed) == 1);
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("ui.json")).unwrap()).unwrap();
        assert_eq!(saved["a"], 3);
        assert_eq!(saved["b"], 2);
        assert_eq!(saved["c"], 4);
    }

    #[gpui::test]
    fn quit_flushes_pending_and_later_quit_hook_writes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.executor().allow_parking();
        let writer = cx.update(|cx| {
            init(dir.path(), cx);
            cx.on_app_quit(|cx| {
                set("dock.layout", "saved-on-quit", cx);
                async {}
            })
            .detach();
            set("before.quit", 1, cx);
            cx.global::<UiState>().writer.clone()
        });
        assert!(!dir.path().join("ui.json").exists());

        cx.update(|cx| cx.shutdown());

        assert_eq!(writer.writes.load(Ordering::Relaxed), 1);
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("ui.json")).unwrap()).unwrap();
        assert_eq!(saved["before.quit"], 1);
        assert_eq!(saved["dock.layout"], "saved-on-quit");
    }

    #[gpui::test]
    fn flush_and_quit_do_not_skip_an_in_flight_write(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        cx.executor().allow_parking();
        cx.update(|cx| {
            init(dir.path(), cx);
            set("a", 1, cx);
            let s = cx.global_mut::<UiState>();
            s.pending = None;
            s.dirty = false;
            s.writing = true;
            flush(cx);
        });
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("ui.json")).unwrap()).unwrap();
        assert_eq!(saved["a"], 1);

        cx.update(|cx| {
            set("a", 2, cx);
            let s = cx.global_mut::<UiState>();
            s.pending = None;
            s.dirty = false;
            s.writing = true;
            cx.shutdown();
        });
        let saved: Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("ui.json")).unwrap()).unwrap();
        assert_eq!(saved["a"], 2);
    }
}
