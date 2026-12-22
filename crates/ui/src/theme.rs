//! Colors from theme files, the bundled ones and the user's `themes/*.json`, light or dark as the
//! mode says. A file only needs the tokens it changes; the rest come from `extends`.

mod bundled;
mod ground;
pub mod kit;
mod layout;
mod metrics;
mod parse;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use gpui_kit::component::highlighter::ThemeStyle;
use gpui_kit::component::{Theme as Kit, ThemeMode};
use gpui_kit::{App, Global, Hsla, Pixels, SharedString, Window, px};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use bundled::ensure_nerd_font;
pub use layout::*;
pub use metrics::*;
pub use parse::{Syntax, Theme};

use bundled::{BUNDLED, FALLBACK, bundled, bundled_names, current, load_bundled, load_fonts};
use parse::pair;
#[cfg(test)]
use parse::{hex, parse};

use super::host;

pub const DEFAULT: &str = "Graphite";
const DEFAULT_TEXT_SIZE: i32 = 100;
const BASE_FONT_SIZE: Pixels = px(13.);
const KEY: &str = "theme.name";
const MODE: &str = "theme.mode";

thread_local! {
    static TEXT_SIZE: Cell<i32> = const { Cell::new(DEFAULT_TEXT_SIZE) };
}

pub fn scale(size: Pixels) -> Pixels {
    size * (TEXT_SIZE.get() as f32 / 100.)
}

struct StartupTextSize(i32);

impl Global for StartupTextSize {}

pub fn seed_text_size(percent: i32, cx: &mut App) {
    cx.set_global(StartupTextSize(percent));
}

pub fn set_text_size(percent: i32, cx: &mut App) {
    if TEXT_SIZE.replace(percent) != percent {
        sync_kit(cx);
    }
}

/// When each user theme file last changed.
pub type Stamp = Vec<(PathBuf, Option<SystemTime>, u64)>;

/// A theme file read off the UI thread.
pub struct ThemeSource {
    pub path: PathBuf,
    pub own: bool,
    pub text: Result<String, String>,
}

struct Loaded {
    light: Theme,
    dark: Theme,
    /// The UI and the mono family; None keeps the system's.
    font: Option<SharedString>,
    mono: Option<SharedString>,
    /// The user's file it came from.
    file: Option<PathBuf>,
}

type Found = Result<Loaded, String>;

/// Every theme's name, bundled ones first, and theme `name` with its file or why it can't be had.
/// `last` is the file it came from before: if that no longer parses, that is why.
fn find(sources: &[ThemeSource], name: &str, last: Option<&Path>) -> (Vec<String>, Found) {
    let bases = bundled();
    let mut names = bundled_names().to_vec();
    let mut found = bases
        .get(current(name))
        .map(|v| (name.to_string(), v.clone(), None));
    let mut broken = None;
    for source in sources {
        let path = &source.path;
        let own_file = source.own;
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let file = if own_file {
            format!(
                "themes/{}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )
        } else {
            path.display().to_string()
        };
        let parsed = source
            .text
            .as_deref()
            .map_err(String::clone)
            .and_then(|t| serde_json::from_str::<Value>(t).map_err(|e| e.to_string()));
        match parsed {
            Ok(v) => {
                let own = v["name"].as_str().map_or(stem, String::from);
                if own == name && (own_file || found.is_none()) {
                    found = Some((file, v, Some(path.clone())));
                }
                if !names.contains(&own) {
                    names.push(own);
                }
            }
            Err(e) if stem == name || last == Some(path.as_path()) => {
                broken = Some(format!("{file}: {e}"))
            }
            Err(_) => {}
        }
    }
    let theme = match (broken, found) {
        (Some(e), _) => Err(e),
        (None, Some((file, v, path))) => pair(&v, bases)
            .map(|(light, dark)| {
                let font = |k: &str| v[k].as_str().map(|f| SharedString::from(f.to_string()));
                let (font, mono) = (font("font"), font("mono_font"));
                Loaded {
                    light,
                    dark,
                    font,
                    mono,
                    file: path,
                }
            })
            .map_err(|e| format!("{file}: {e}")),
        (None, None) => Err(format!("there is no theme named {name}")),
    };
    (names, theme)
}

#[derive(Clone, PartialEq, Eq)]
pub struct Seen {
    name: String,
    stamp: Stamp,
    themes: Vec<(String, PathBuf)>,
}

pub struct Scanned {
    name: String,
    seen: Seen,
    names: Vec<String>,
    found: Found,
}

pub struct AppliedScan {
    pub seen: Seen,
    pub loaded: bool,
    pub file: Option<PathBuf>,
}

/// One appearance of a theme, on a sheet and on the ground behind the window.
struct Shade {
    solid: Arc<Theme>,
    over: Arc<Theme>,
}

impl Shade {
    fn pair(light: Theme, dark: Theme) -> (Self, Self) {
        let shade = |t: Theme, dark| Self {
            over: Arc::new(t.clone().over_ground(dark)),
            solid: Arc::new(t),
        };
        (shade(light, false), shade(dark, true))
    }
}

fn fallback() -> (Shade, Shade) {
    let (light, dark) = &*FALLBACK;
    Shade::pair((**light).clone(), (**dark).clone())
}

struct Active {
    name: String,
    names: Vec<String>,
    shades: (Shade, Shade),
    /// Single preview slot; replacing or clearing drops the previous tokens.
    preview: Option<(Shade, Shade)>,
    over_ground: bool,
    font: SharedString,
    mono: SharedString,
    system: (SharedString, SharedString),
    error: Option<String>,
    ready: bool,
}

impl Global for Active {}

/// Initializes active theme state from bundled themes; returns false if already initialized.
pub fn init_active(text_size: Option<i32>, cx: &mut App) -> bool {
    if cx.has_global::<Active>() {
        return false;
    }
    let startup = cx
        .has_global::<StartupTextSize>()
        .then(|| cx.remove_global::<StartupTextSize>().0);
    TEXT_SIZE.set(text_size.or(startup).unwrap_or(DEFAULT_TEXT_SIZE));
    load_fonts(cx);
    let name = chosen(cx);
    let k = Kit::global(cx);
    let system = (k.font_family.clone(), k.mono_font_family.clone());
    let (shades, font, mono) = match load_bundled(&name) {
        Some(loaded) => (
            Shade::pair(loaded.light, loaded.dark),
            loaded.font.unwrap_or_else(|| system.0.clone()),
            loaded.mono.unwrap_or_else(|| system.1.clone()),
        ),
        None => (fallback(), system.0.clone(), system.1.clone()),
    };
    cx.set_global(Active {
        name,
        names: bundled_names().to_vec(),
        shades,
        preview: None,
        over_ground: false,
        font,
        mono,
        system,
        error: None,
        ready: false,
    });
    sync_kit(cx);
    true
}

/// Whether the initial user/plugin theme scan has completed.
pub fn ready(cx: &App) -> bool {
    cx.try_global::<Active>().is_none_or(|a| a.ready)
}

/// Parses changed theme files supplied by `read`; returns `None` when nothing changed since `seen`.
pub fn scan(
    stamp: Stamp,
    name: String,
    themes: Vec<(String, PathBuf)>,
    seen: Option<&Seen>,
    last: Option<&Path>,
    read: impl FnOnce(&Stamp, &[PathBuf]) -> Vec<ThemeSource>,
) -> Option<Scanned> {
    let now = Seen {
        name: name.clone(),
        stamp,
        themes,
    };
    if seen == Some(&now) {
        return None;
    }
    let files: Vec<_> = now.themes.iter().map(|(_, path)| path.clone()).collect();
    let sources = read(&now.stamp, &files);
    let (names, found) = find(&sources, &now.name, last);
    let name = match names.contains(&name) {
        true => name,
        false => current(&name).into(),
    };
    Some(Scanned {
        name,
        seen: now,
        names,
        found,
    })
}

/// Applies a completed scan result and returns its updated stamp and source file metadata.
pub fn apply_scan(scanned: Scanned, cx: &mut App) -> Option<AppliedScan> {
    if !cx.has_global::<Active>() {
        return None;
    }
    let (loaded, file) = match &scanned.found {
        Ok(f) => (true, f.file.clone()),
        Err(_) => (false, None),
    };
    let a = cx.global_mut::<Active>();
    a.names = scanned.names;
    a.ready = true;
    apply(scanned.name, scanned.found, cx);
    Some(AppliedScan {
        seen: scanned.seen,
        loaded,
        file,
    })
}

pub fn chosen(cx: &App) -> String {
    host::state(KEY, cx).unwrap_or(DEFAULT.into())
}

/// Shows `found`, or keeps the last good theme and says why.
fn apply(name: String, found: Found, cx: &mut App) {
    match found {
        Ok(l) => {
            let a = cx.global_mut::<Active>();
            a.shades = Shade::pair(l.light, l.dark);
            a.font = l.font.unwrap_or(a.system.0.clone());
            a.mono = l.mono.unwrap_or(a.system.1.clone());
            a.name = name;
            a.error = None;
            sync_kit(cx);
            cx.refresh_windows();
        }
        Err(e) => {
            let text = format!("Theme {name} not loaded, keeping the last one: {e}");
            cx.global_mut::<Active>().error = Some(text.clone());
            host::notice(text, true, cx);
        }
    }
}

/// Whether screens stand on the ground behind the window and not on a solid sheet.
pub fn set_over_ground(on: bool, cx: &mut App) {
    if !cx.has_global::<Active>() || cx.global::<Active>().over_ground == on {
        return;
    }
    cx.global_mut::<Active>().over_ground = on;
    sync_kit(cx);
    cx.refresh_windows();
}

/// Installs a live preview in the single preview slot, dropping any previous preview.
pub fn preview(light: Theme, dark: Theme, cx: &mut App) {
    if !cx.has_global::<Active>() {
        let system = cx
            .try_global::<Kit>()
            .map(|k| (k.font_family.clone(), k.mono_font_family.clone()))
            .unwrap_or_default();
        cx.set_global(Active {
            name: DEFAULT.into(),
            names: vec![DEFAULT.into()],
            shades: fallback(),
            preview: None,
            over_ground: false,
            font: system.0.clone(),
            mono: system.1.clone(),
            system,
            error: None,
            ready: true,
        });
    }
    cx.global_mut::<Active>().preview = Some(Shade::pair(light, dark));
    sync_kit(cx);
    cx.refresh_windows();
}

/// Drops the active preview and restores the selected theme.
pub fn clear_preview(cx: &mut App) {
    if !cx.has_global::<Active>() {
        return;
    }
    cx.global_mut::<Active>().preview = None;
    sync_kit(cx);
    cx.refresh_windows();
}

/// Starter `my-theme.json` content extending the default theme.
pub fn default_template() -> String {
    BUNDLED[0].replacen(
        &format!("\"name\": \"{DEFAULT}\""),
        &format!("\"name\": \"My theme\",\n  \"extends\": \"{DEFAULT}\""),
        1,
    )
}

/// Every theme by name and the one in use.
pub fn names(cx: &App) -> (Vec<String>, String) {
    match cx.try_global::<Active>() {
        Some(a) => (a.names.clone(), a.name.clone()),
        None => (vec![DEFAULT.into()], DEFAULT.into()),
    }
}

/// Every theme that loads from `sources`, by name, with its light and dark tokens.
pub fn previews(sources: &[ThemeSource]) -> Vec<(String, Theme, Theme)> {
    let (names, _) = find(sources, DEFAULT, None);
    let load = |n: String| find(sources, &n, None).1.ok().map(|l| (n, l.light, l.dark));
    names.into_iter().filter_map(load).collect()
}

/// Switches to theme `name` and reloads it.
pub fn choose(name: &str, cx: &mut App) {
    host::set_state(KEY, name, cx);
    host::reload_theme(cx);
}

/// Why the chosen theme did not load, if it did not.
pub fn error(cx: &App) -> Option<String> {
    cx.try_global::<Active>()?.error.clone()
}

/// Whether the kit's theme last synced to dark.
pub fn is_dark(cx: &App) -> bool {
    cx.try_global::<Kit>().is_some_and(|k| k.is_dark())
}

/// The tokens for the appearance the kit's theme last synced to.
pub fn theme(cx: &App) -> Arc<Theme> {
    shade(over_ground(cx), cx)
}

fn over_ground(cx: &App) -> bool {
    cx.try_global::<Active>().is_some_and(|a| a.over_ground)
}

fn shade(over_ground: bool, cx: &App) -> Arc<Theme> {
    let dark = is_dark(cx);
    let Some(a) = cx.try_global::<Active>() else {
        return Arc::clone(if dark { &FALLBACK.1 } else { &FALLBACK.0 });
    };
    let (light, night) = a.preview.as_ref().unwrap_or(&a.shades);
    let shade = if dark { night } else { light };
    Arc::clone(if over_ground {
        &shade.over
    } else {
        &shade.solid
    })
}

/// The theme's monospace family, or the platform's, which the kit makes sure is installed.
pub fn mono(cx: &App) -> SharedString {
    Kit::global(cx).mono_font_family.clone()
}

/// The family the window's text is set in.
pub fn sans(cx: &App) -> SharedString {
    Kit::global(cx).font_family.clone()
}

/// Light, dark, or the window's appearance.
#[derive(Clone, Copy, Default, PartialEq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    System,
    Light,
    Dark,
}

pub fn mode(cx: &App) -> Mode {
    host::state(MODE, cx).unwrap_or_default()
}

pub fn set_mode(mode: Mode, window: &mut Window, cx: &mut App) {
    host::set_state(MODE, mode, cx);
    sync(window, cx);
}

/// Sets the kit's appearance from the mode and gives its widgets our colors and text size.
pub fn sync(window: &mut Window, cx: &mut App) {
    match mode(cx) {
        Mode::System => Kit::sync_system_appearance(Some(window), cx),
        Mode::Light => Kit::change(ThemeMode::Light, Some(window), cx),
        Mode::Dark => Kit::change(ThemeMode::Dark, Some(window), cx),
    }
    sync_kit(cx);
}

pub fn sync_headless(cx: &mut App) {
    match mode(cx) {
        Mode::System => {}
        Mode::Light => Kit::change(ThemeMode::Light, None, cx),
        Mode::Dark => Kit::change(ThemeMode::Dark, None, cx),
    }
    sync_kit(cx);
}

fn sync_kit(cx: &mut App) {
    if !cx.has_global::<Kit>() {
        return;
    }
    let t = theme(cx);
    let fonts = cx
        .try_global::<Active>()
        .map(|a| (a.font.clone(), a.mono.clone()));
    Kit::update(cx, |k| {
        if let Some((font, mono)) = fonts {
            (k.font_family, k.mono_font_family) = (font, mono);
        }
        k.font_size = text::body();
        k.mono_font_size = k.font_size;
        k.background = t.window_bg;
        k.foreground = t.fg;
        k.muted_foreground = t.muted;
        k.border = t.line;
        k.input = t.ring;
        k.ring = t.selected_ring;
        k.focus_ring = false;
        k.radius = radius::ITEM;
        k.radius_lg = radius::GLASS;
        k.selection = t.text_selection;
        k.accent = t.hover;
        k.accent_foreground = t.fg;
        k.popover = t.popover_bg;
        k.popover_foreground = t.fg;
        k.list_hover = t.hover;
        k.list_active = t.active_bg;
        k.primary = t.primary;
        k.primary_foreground = t.primary_fg;
        k.danger = t.error;
        k.warning = t.warning;
        k.success = t.success;
        let mut code = (*k.highlight_theme).clone();
        code.style.editor_foreground = Some(t.fg);
        code.style.editor_background = Some(t.code);
        code.style.editor_gutter_background = Some(t.code);
        code.style.editor_active_line = Some(t.line_highlight);
        let token = |c: Hsla| -> Option<ThemeStyle> {
            serde_json::from_value(serde_json::json!({ "color": c })).ok()
        };
        let s = t.syntax;
        let syn = &mut code.style.syntax;
        syn.keyword = token(s.keyword);
        syn.preproc = token(s.keyword);
        syn.tag = token(s.keyword);
        syn.string = token(s.string);
        syn.string_escape = token(s.constant);
        syn.string_regex = token(s.string);
        syn.string_special = token(s.string);
        syn.string_special_symbol = token(s.constant);
        syn.type_ = token(s.type_);
        syn.constructor = token(s.type_);
        syn.enum_ = token(s.type_);
        syn.function = token(s.function);
        syn.number = token(s.number);
        syn.boolean = token(s.constant);
        syn.constant = token(s.constant);
        syn.attribute = token(s.constant);
        syn.comment = token(s.comment);
        syn.comment_doc = token(s.comment);
        syn.variable = token(t.fg);
        syn.property = token(t.fg);
        syn.operator = token(t.muted);
        syn.punctuation = token(t.muted);
        syn.punctuation_bracket = token(t.muted);
        syn.punctuation_delimiter = token(t.muted);
        k.highlight_theme = Arc::new(code);
    });
    kit::share(&shade(false, cx), over_ground(cx), cx);
}
