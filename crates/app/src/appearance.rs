//! The theme in use: chosen among the kit's, the user's files and the plugins', in the light or in
//! the dark, and how big the text is.

mod files;

use std::path::{Path, PathBuf};
use std::time::Duration;

use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::settings::{DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE, TEXT_SIZE_STEP};
use detached_core::state::AppState;
use detached_core::themes::{self, Stamp};
use gpui_kit::{App, Context, Global, Subscription, Task, TouchPhase, Window, WindowAppearance};
use kernel::activity::{Activity, Level, Notice};
use kernel::blocking;
use kernel::invalidate;
use kernel::resource::{Interest, Known};
use kernel::settings::Settings;
use kernel::ui_state::{self, UiState};
use kit::theme::file::{self, File};
use serde::{Deserialize, Serialize};

use crate::actions::{self, Registration};

const NAME: &str = "theme.name";
const PATH: &str = "theme.path";
const MODE: &str = "theme.mode";
const PINCH_TEXT: &str = "pinch.text";
/// A cancelled pinch comes without an end on macOS.
const PINCH_END: Duration = Duration::from_millis(500);

/// Light, dark, or as the system is.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

/// The size a pinch gave the text, until the settings have it.
#[derive(Default)]
struct Pinched {
    size: Option<i32>,
    /// There until the size goes to the settings.
    save: Option<Task<()>>,
}

impl Global for Pinched {}

/// The size of the text until the settings are read.
struct StartSize(i32);

impl Global for StartSize {}

/// What a reading of the files was for; the same again needs none.
#[derive(Clone, PartialEq)]
struct Seen {
    name: String,
    own: Stamp,
    /// A plugin's hash and its file.
    plugins: Vec<(String, PathBuf)>,
    plugins_reading: bool,
}

struct Active {
    dir: PathBuf,
    names: Vec<String>,
    name: String,
    file: File,
    error: Option<String>,
    notice: Option<u64>,
    system_dark: bool,
    seen: Option<Seen>,
    files_rev: u64,
    /// The file the theme in use is from.
    path: Option<PathBuf>,
    plugins: Interest<Vec<Plugin>>,
    _reading: Option<Task<()>>,
}

impl Global for Active {}

fn plugin_themes(plugins: &[Plugin]) -> impl Iterator<Item = (&str, PathBuf)> {
    plugins
        .iter()
        .filter(|p| p.state == PluginState::On)
        .flat_map(|p| {
            p.manifest
                .themes
                .iter()
                .map(|file| (p.hash.as_str(), p.dir.join(file)))
        })
}

pub fn seed_text_size(percent: i32, cx: &mut App) {
    cx.set_global(StartSize(percent));
}

fn start_file(dir: &Path, name: &str, saved: Option<PathBuf>) -> (File, Option<PathBuf>) {
    if let Some(path) = &saved {
        let one = themes::read_file(dir, path);
        if let (_, Ok(found)) = files::find(&[one], name, None) {
            return (found.file, found.path);
        }
    } else if file::bundled(name).is_none() {
        let all = themes::read_files(&themes::stamp(dir), &[]);
        if let (_, Ok(found)) = files::find(&all, name, None) {
            return (found.file, found.path);
        }
    }
    (file::bundled(name).cloned().unwrap_or_default(), saved)
}

/// Shows the chosen theme and follows its file, the plugins and the choice.
pub fn init(cx: &mut App) {
    if cx.has_global::<Active>() {
        return;
    }
    if let Err(e) = kit::theme::load_fonts(cx) {
        detached_core::logger::again("app", format!("the fonts did not load: {e}"));
    }
    let name = chosen(cx);
    let dir = kernel::core(cx).config_dir.join("themes");
    let saved = ui_state::get::<String>(PATH, cx).map(PathBuf::from);
    let (file, path) = start_file(&dir, &name, saved);
    let plugins = kernel::plugins::list(cx, kernel::calls::Scope::local(String::new()));
    let plugins = Interest::new(plugins, cx);
    cx.observe(plugins.resource(), |_, cx| reload(cx)).detach();
    invalidate::on_activated_app(cx, reload).detach();
    invalidate::watch_dir(&dir, reload, cx);
    cx.set_global(Active {
        dir,
        names: file::names().map(String::from).collect(),
        name,
        file,
        error: None,
        notice: None,
        system_dark: is_night(cx.window_appearance()),
        seen: None,
        files_rev: 0,
        path,
        plugins,
        _reading: None,
    });
    show(cx);
    // The mode, the ground behind the window and the size of the text.
    cx.observe_global::<UiState>(show).detach();
    cx.observe(&Settings::global(cx), |_, cx| show_saved(cx))
        .detach();
    reload(cx);
}

fn is_night(appearance: WindowAppearance) -> bool {
    matches!(
        appearance,
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// Gives the kit the theme when it is another than it has.
fn show(cx: &mut App) {
    let Some(active) = cx.try_global::<Active>() else {
        return;
    };
    let text = kit::tokens::BODY * text_size(cx) as f32 / 100.;
    let over_ground = kernel::ground::ground(cx).shows_through();
    let theme = kit::Theme::new(&active.file, is_dark(cx), over_ground, text);
    if *kit::theme(cx) != theme {
        #[cfg(target_os = "macos")]
        let text_changed = kit::theme(cx).text != theme.text;
        theme.install(cx);
        #[cfg(target_os = "macos")]
        if text_changed {
            position_lights(cx);
        }
    }
}

#[cfg(target_os = "macos")]
fn position_lights(cx: &mut App) {
    cx.defer(|cx| {
        let pos = kit::frame::traffic_light_position();
        for handle in cx.windows() {
            _ = handle.update(cx, |_, window, _| {
                window.set_traffic_light_position(pos);
            });
        }
    });
}

pub fn mode(cx: &App) -> Mode {
    ui_state::get(MODE, cx).unwrap_or_default()
}

pub fn set_mode(mode: Mode, cx: &mut App) {
    ui_state::set(MODE, mode, cx);
}

pub fn is_dark(cx: &App) -> bool {
    match mode(cx) {
        Mode::System => cx.try_global::<Active>().is_some_and(|a| a.system_dark),
        Mode::Light => false,
        Mode::Dark => true,
    }
}

/// Takes the appearance the system has given `window`.
pub fn follow(window: &Window, cx: &mut App) {
    cx.global_mut::<Active>().system_dark = is_night(window.appearance());
    show(cx);
}

fn chosen(cx: &App) -> String {
    ui_state::get(NAME, cx).unwrap_or(file::DEFAULT.into())
}

/// Every theme by name and the one in use.
pub fn names(cx: &App) -> (Vec<String>, String) {
    let active = cx.global::<Active>();
    (active.names.clone(), active.name.clone())
}

pub fn choose(name: &str, cx: &mut App) {
    if cx.has_global::<Active>() && cx.global::<Active>().name != name {
        cx.global_mut::<Active>().path = None;
    }
    ui_state::set(NAME, name, cx);
    reload(cx);
}

/// Why the chosen theme is not shown, if it is not.
pub fn error(cx: &App) -> Option<String> {
    cx.global::<Active>().error.clone()
}

/// Whether the files have been read once.
pub fn ready(cx: &App) -> bool {
    (cx.try_global::<Active>()).is_some_and(|a| a.seen.is_some())
}

/// Calls `f` when the user's or plugins' theme files are read anew.
pub(crate) fn observe_files<V: 'static>(
    cx: &mut Context<V>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    let rev = |cx: &App| cx.try_global::<Active>().map_or(0, |a| a.files_rev);
    let seen = std::cell::Cell::new(rev(cx));
    cx.observe_global::<Active>(move |v, cx| {
        let now = rev(cx);
        if seen.replace(now) != now {
            f(v, cx);
        }
    })
}

/// Puts a theme to edit into the user's folder when it has none.
pub fn seed(dir: &Path) -> std::io::Result<()> {
    themes::seed(dir, &file::starter())
}

fn reload(cx: &mut App) {
    let Some(active) = cx.try_global::<Active>() else {
        return;
    };
    let (plugins, plugins_reading) = match active.plugins.known(cx) {
        Known::Reading => (vec![], true),
        Known::Failed(_) => (vec![], false),
        Known::Is(list, _) => (
            plugin_themes(list)
                .map(|(hash, path)| (hash.to_owned(), path))
                .collect(),
            false,
        ),
    };
    let name = chosen(cx);
    let last = (active.name == name).then(|| active.path.clone()).flatten();
    let (dir, was) = (active.dir.clone(), active.seen.clone());
    let read = blocking::run(cx, move || {
        let own = themes::stamp(&dir);
        let seen = Seen {
            name,
            own,
            plugins,
            plugins_reading,
        };
        if was.as_ref() == Some(&seen) {
            return None;
        }
        let paths: Vec<_> = seen.plugins.iter().map(|(_, path)| path.clone()).collect();
        let files = themes::read_files(&seen.own, &paths);
        let (names, found) = files::find(&files, &seen.name, last.as_deref());
        Some((seen, names, found))
    });
    let task = kernel::spawn(cx, async move |cx| {
        let Some((seen, names, found)) = read.await else {
            return;
        };
        cx.update(|cx| take(seen, names, found, cx));
    });
    cx.global_mut::<Active>()._reading = Some(task);
}

/// Shows what was `found`, or keeps the last good theme and says why.
fn take(seen: Seen, names: Vec<String>, found: Result<files::Found, String>, cx: &mut App) {
    let reading = seen.plugins_reading;
    let active = cx.global_mut::<Active>();
    if active
        .seen
        .as_ref()
        .is_none_or(|was| was.own != seen.own || was.plugins != seen.plugins)
    {
        active.files_rev += 1;
    }
    let name = match names.contains(&seen.name) {
        true => seen.name.clone(),
        false => file::current(&seen.name).into(),
    };
    (active.names, active.seen) = (names, Some(seen));
    match found {
        Ok(found) => {
            let old = active.notice.take();
            let saved = found
                .path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned());
            (active.name, active.file, active.path) = (name, found.file, found.path);
            active.error = None;
            show(cx);
            if let Some(id) = old {
                Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
            }
            if ui_state::get::<String>(PATH, cx) != saved {
                match saved {
                    Some(path) => ui_state::set(PATH, path, cx),
                    None => ui_state::remove(PATH, cx),
                }
            }
        }
        Err(_) if reading => {}
        Err(e) => {
            let old = active.notice.take();
            let text = format!("Theme {name} not loaded, keeping the last one: {e}");
            active.error = Some(text.clone());
            let id = kernel::activity::notify(
                Notice {
                    window: kernel::workspace::window(cx),
                    level: Level::Error,
                    title: text,
                    ..Notice::default()
                },
                cx,
            );
            cx.global_mut::<Active>().notice = Some(id);
            if let Some(id) = old {
                Activity::global(cx).update(cx, |a, cx| a.dismiss(id, cx));
            }
        }
    }
    cx.refresh_windows();
}

/// Every theme that can be shown, by name.
pub fn previews(core: &AppState) -> Vec<(String, File)> {
    let plugins = detached_core::plugins::list(core, None).unwrap_or_default();
    let paths: Vec<_> = plugin_themes(&plugins).map(|(_, path)| path).collect();
    let files = themes::read_files(&themes::stamp(&core.config_dir.join("themes")), &paths);
    let (names, _) = files::find(&files, file::DEFAULT, None);
    let load = |name: String| {
        let found = files::find(&files, &name, None).1.ok()?;
        Some((name, found.file))
    };
    names.into_iter().filter_map(load).collect()
}

/// The size of the text on screen, in percent.
pub fn text_size(cx: &App) -> i32 {
    if let Some(size) = cx.try_global::<Pinched>().and_then(|p| p.size) {
        return size;
    }
    match (Settings::ready(cx), cx.try_global::<StartSize>()) {
        (false, Some(start)) => start.0,
        _ => Settings::get(cx).text_size(),
    }
}

/// Whether a pinch changes the size of the text, not of the picture.
pub fn pinch_text(cx: &App) -> bool {
    ui_state::get(PINCH_TEXT, cx).unwrap_or_default()
}

pub fn set_pinch_text(on: bool, cx: &mut App) {
    ui_state::set(PINCH_TEXT, on, cx);
    cx.defer(|cx| {
        for handle in cx.windows() {
            _ = handle.update(cx, |_, window, _| kit::frame::whole(window));
        }
        cx.refresh_windows();
    });
}

/// Shows the text `steps` larger at once and saves its size when the fingers let go.
pub fn pinched(steps: i32, phase: TouchPhase, cx: &mut App) {
    let old = text_size(cx);
    let size = (old + steps * TEXT_SIZE_STEP).clamp(MIN_TEXT_SIZE, MAX_TEXT_SIZE);
    if size != old {
        let save = kernel::spawn(cx, async move |cx| {
            cx.background_executor().timer(PINCH_END).await;
            cx.update(save_pinched);
        });
        cx.set_global(Pinched {
            size: Some(size),
            save: Some(save),
        });
        show(cx);
    }
    if matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled) {
        save_pinched(cx);
    }
}

fn save_pinched(cx: &mut App) {
    let pinched = cx.default_global::<Pinched>();
    if let (Some(_), Some(size)) = (pinched.save.take(), pinched.size) {
        save_text_size(move |_| size, cx);
    }
}

/// Shows the size in the settings, unless a pinch has one to save.
fn show_saved(cx: &mut App) {
    let pinched = cx.default_global::<Pinched>();
    if pinched.save.is_none() {
        pinched.size = None;
    }
    show(cx);
}

pub(crate) fn reset_text_size(cx: &mut App) {
    change_text_size(|_| DEFAULT_TEXT_SIZE, cx);
}

fn change_text_size(change: fn(i32) -> i32, cx: &mut App) {
    save_pinched(cx);
    save_text_size(change, cx);
}

fn save_text_size(change: impl FnOnce(i32) -> i32 + Send + 'static, cx: &mut App) {
    let core = kernel::core(cx).clone();
    let saved = blocking::save(cx, move || core.change_text_size(change));
    kernel::spawn(cx, async move |cx| {
        if let Err(error) = saved.await {
            cx.update(|cx| {
                show_saved(cx);
                kernel::activity::say(error.to_string(), true, cx)
            });
        }
    })
    .detach();
}

pub(crate) fn register(cx: &mut App) -> Vec<Registration> {
    let mut register = |id, change: fn(i32) -> i32| {
        actions::register(cx, id, move |_, cx| change_text_size(change, cx))
    };
    let mut all = vec![
        register("text.increase", |n| n + TEXT_SIZE_STEP),
        register("text.decrease", |n| n - TEXT_SIZE_STEP),
    ];
    let reset = |window: &mut Window, cx: &mut App| {
        if !kit::frame::whole(window) {
            reset_text_size(cx);
        }
    };
    all.push(actions::register(cx, "text.reset", reset));
    all
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, mpsc};

    use detached_core::git::testutil::Sandbox;
    use detached_core::plugins::{self, Scope};
    use gpui_kit::{AppContext, TestAppContext, rgb};
    use kernel::resource::{Policy, Resource};

    use super::*;

    #[gpui_kit::test]
    fn plugin_theme_waits_for_plugins_and_dismisses_notice_when_loaded(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let dir = sb.path("colors");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest =
            "detached = 2\nid = \"colors\"\nname = \"Colors\"\nthemes = [\"ocean.json\"]\n";
        let theme = r##"{"name": "Ocean", "light": {"primary": "#123456"}, "dark": {"primary": "#123456"}}"##;
        std::fs::write(dir.join("plugin.toml"), manifest).unwrap();
        std::fs::write(dir.join("ocean.json"), theme).unwrap();
        let p = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
        plugins::accept(&sb.state, &p).unwrap();
        plugins::set_on(&sb.state, &p, true).unwrap();

        let core = Arc::new(sb.state);
        let _dir = sb.dir;
        let (gate_tx, gate_rx) = mpsc::channel::<()>();
        let gate = Arc::new(Mutex::new(gate_rx));
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            ui_state::init(&core.config_dir, cx);
            ui_state::set(NAME, "Ocean", cx);
            kernel::init(core.clone(), cx);
            let plugins_core = core.clone();
            let res = cx.new(|_| {
                Resource::new(
                    Policy {
                        fresh_for: None,
                        poll: None,
                    },
                    move |_| {
                        let gate = gate.clone();
                        let core = plugins_core.clone();
                        move || {
                            _ = gate.lock().unwrap().recv();
                            plugins::list(&core, None)
                        }
                    },
                )
            });
            let plugins = Interest::new(res, cx);
            cx.observe(plugins.resource(), |_, cx| reload(cx)).detach();
            cx.set_global(Active {
                dir: core.config_dir.join("themes"),
                names: file::names().map(String::from).collect(),
                name: "Ocean".into(),
                file: File::default(),
                error: None,
                notice: None,
                system_dark: false,
                seen: None,
                files_rev: 0,
                path: None,
                plugins,
                _reading: None,
            });
            reload(cx);
        });

        kernel::wait_until(cx, ready);
        cx.read(|cx| {
            assert_eq!(error(cx), None);
            assert!(Activity::global(cx).read(cx).notices.is_empty());
        });

        drop(gate_tx);
        kernel::wait_until(cx, |cx| kit::colors(cx).pri == rgb(0x123456).into());
        cx.read(|cx| {
            assert_eq!(names(cx).1, "Ocean");
            assert_eq!(error(cx), None);
            assert!(Activity::global(cx).read(cx).notices.is_empty());
        });

        cx.update(|cx| choose("Missing", cx));
        kernel::wait_until(cx, |cx| error(cx).is_some());
        cx.read(|cx| assert_eq!(Activity::global(cx).read(cx).notices.len(), 1));

        cx.update(|cx| choose("Ocean", cx));
        kernel::wait_until(cx, |cx| error(cx).is_none());
        cx.read(|cx| assert!(Activity::global(cx).read(cx).notices.is_empty()));
    }

    #[gpui_kit::test]
    fn reload_applies_same_length_same_mtime_theme_edit(cx: &mut TestAppContext) {
        use std::io::Write;

        let Sandbox { dir, state } = Sandbox::new();
        let themes = state.config_dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let path = themes.join("mine.json");
        let first = r##"{"name": "Mine", "light": {"primary": "#ff0000"}, "dark": {"primary": "#ff0000"}}"##;
        let second = r##"{"name": "Mine", "light": {"primary": "#00ff00"}, "dark": {"primary": "#00ff00"}}"##;
        assert_eq!(first.len(), second.len());
        std::fs::write(&path, first).unwrap();
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();

        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            ui_state::init(dir.path(), cx);
            kernel::init(Arc::new(state), cx);
            init(cx);
            choose("Mine", cx);
        });
        kernel::wait_until(cx, |cx| {
            cx.try_global::<Active>()
                .and_then(|a| a.seen.as_ref())
                .is_some_and(|s| !s.plugins_reading)
                && kit::colors(cx).pri == rgb(0xff0000).into()
        });

        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(second.as_bytes()).unwrap();
        file.set_modified(mtime).unwrap();
        drop(file);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime);

        cx.update(reload);
        kernel::wait_until(cx, |cx| kit::colors(cx).pri == rgb(0x00ff00).into());
        cx.update(kernel::end);
    }
}
