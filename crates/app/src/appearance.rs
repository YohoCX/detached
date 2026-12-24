//! The theme in use: chosen among the kit's, the user's files and the plugins', in the light or in
//! the dark, and how big the text is.

mod files;

use std::path::{Path, PathBuf};
use std::time::Duration;

use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::settings::{DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE, TEXT_SIZE_STEP};
use detached_core::state::AppState;
use detached_core::themes::{self, Stamp};
// The window's edge and the size of a rem are gpui-component's, which has a theme of its own.
use gpui_kit::component::{Theme as Frame, ThemeMode};
use gpui_kit::{App, Global, Task, TouchPhase, Window, WindowAppearance, px};
use kernel::blocking;
use kernel::invalidate;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state::{self, UiState};
use kit::theme::file::{self, File};
use serde::{Deserialize, Serialize};

use crate::actions::{self, Group, Registration};

const NAME: &str = "theme.name";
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

#[derive(Default)]
struct TextSizeSave(Option<Task<()>>);

impl Global for TextSizeSave {}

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
}

struct Active {
    dir: PathBuf,
    names: Vec<String>,
    name: String,
    file: File,
    error: Option<String>,
    system_dark: bool,
    seen: Option<Seen>,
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

/// Shows the chosen theme and follows its file, the plugins and the choice.
pub fn init(cx: &mut App) {
    if cx.has_global::<Active>() {
        return;
    }
    if let Err(e) = kit::theme::load_fonts(cx) {
        eprintln!("detached: the fonts did not load: {e}");
    }
    let name = chosen(cx);
    let file = file::bundled(&name).cloned().unwrap_or_default();
    let dir = kernel::core(cx).config_dir.join("themes");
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
        system_dark: is_night(cx.window_appearance()),
        seen: None,
        path: None,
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
        let frame = Frame::global_mut(cx);
        frame.mode = match theme.colors.dark() {
            true => ThemeMode::Dark,
            false => ThemeMode::Light,
        };
        frame.font_family = theme.font.clone();
        frame.font_size = px(theme.text);
        frame.foreground = theme.colors.t1;
        frame.tokens.background = theme.colors.bg.into();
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

/// Puts a theme to edit into the user's folder when it has none.
pub fn seed(dir: &Path) -> std::io::Result<()> {
    themes::seed(dir, &file::starter())
}

fn reload(cx: &mut App) {
    let Some(active) = cx.try_global::<Active>() else {
        return;
    };
    let list = active.plugins.read(cx).value.as_deref().unwrap_or_default();
    let plugins: Vec<_> = plugin_themes(list)
        .map(|(hash, path)| (hash.to_owned(), path))
        .collect();
    let (dir, was, last) = (active.dir.clone(), active.seen.clone(), active.path.clone());
    let name = chosen(cx);
    let read = blocking::run(cx, move || {
        let own = themes::stamp(&dir);
        let seen = Seen { name, own, plugins };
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
    let active = cx.global_mut::<Active>();
    let name = match names.contains(&seen.name) {
        true => seen.name.clone(),
        false => file::current(&seen.name).into(),
    };
    (active.names, active.seen) = (names, Some(seen));
    match found {
        Ok(found) => {
            (active.name, active.file, active.path) = (name, found.file, found.path);
            active.error = None;
            show(cx);
        }
        Err(e) => {
            let text = format!("Theme {name} not loaded, keeping the last one: {e}");
            active.error = Some(text.clone());
            kernel::activity::say(text, true, cx);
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

pub fn set_pinch_text(on: bool, window: &mut Window, cx: &mut App) {
    ui_state::set(PINCH_TEXT, on, cx);
    kit::frame::whole(window);
    cx.refresh_windows();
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

fn change_text_size(change: fn(i32) -> i32, cx: &mut App) {
    save_pinched(cx);
    save_text_size(change, cx);
}

fn save_text_size(change: impl FnOnce(i32) -> i32 + Send + 'static, cx: &mut App) {
    let previous = cx.default_global::<TextSizeSave>().0.take();
    let core = kernel::core(cx).clone();
    let save = kernel::spawn(cx, async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let saved = cx.update(|cx| blocking::run(cx, move || core.change_text_size(change)));
        if let Err(error) = saved.await {
            cx.update(|cx| {
                show_saved(cx);
                kernel::activity::say(error.to_string(), true, cx)
            });
        }
    });
    cx.default_global::<TextSizeSave>().0 = Some(save);
}

pub(crate) fn register(cx: &mut App) -> Vec<Registration> {
    let mut register = |id, title, change: fn(i32) -> i32| {
        actions::register(cx, id, title, Group::View, move |_, cx| {
            change_text_size(change, cx)
        })
    };
    let mut all = vec![
        register("text.increase", "Increase text size", |n| {
            n + TEXT_SIZE_STEP
        }),
        register("text.decrease", "Decrease text size", |n| {
            n - TEXT_SIZE_STEP
        }),
    ];
    let reset = |window: &mut Window, cx: &mut App| {
        if !kit::frame::whole(window) {
            change_text_size(|_| DEFAULT_TEXT_SIZE, cx)
        }
    };
    let title = "Reset text size";
    all.push(actions::register(
        cx,
        "text.reset",
        title,
        Group::View,
        reset,
    ));
    all
}
