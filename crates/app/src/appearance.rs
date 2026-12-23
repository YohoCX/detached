//! The theme in use: read from the app, the user's folder and plugins, and how big the text is.

use std::path::{Path, PathBuf};

use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::settings::{DEFAULT_TEXT_SIZE, TEXT_SIZE_STEP};
use detached_core::state::AppState;
use gpui_kit::{App, Global, Task};
use kernel::blocking;
use kernel::invalidate;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state::UiState;
pub(crate) use ui::theme;
use ui::theme::Theme;

use crate::actions::{self, Group, Registration};

#[derive(Default)]
struct TextSizeSave(Option<Task<()>>);

impl Global for TextSizeSave {}

struct Watch {
    dir: PathBuf,
    seen: Option<theme::Seen>,
    last: Option<PathBuf>,
    plugins: Interest<Vec<Plugin>>,
    _task: Option<Task<()>>,
}

impl Global for Watch {}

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

/// Loads the chosen theme and reloads it when theme files, plugins, or selection change.
pub fn init(cx: &mut App) {
    let text_size = Settings::ready(cx).then(|| Settings::get(cx).text_size());
    if !theme::init_active(text_size, cx) {
        return;
    }
    follow_ground(cx);
    cx.observe_global::<UiState>(follow_ground).detach();
    cx.observe(&Settings::global(cx), |settings, cx| {
        theme::set_text_size(settings.read(cx).text_size(), cx);
    })
    .detach();
    let dir = kernel::core(cx).config_dir.join("themes");
    let plugins = Interest::new(
        kernel::plugins::list(cx, kernel::calls::Scope::local(String::new())),
        cx,
    );
    cx.observe(plugins.resource(), |_, cx| reload(cx)).detach();
    invalidate::on_activated_app(cx, reload).detach();
    invalidate::watch_dir(&dir, reload, cx);
    cx.set_global(Watch {
        dir,
        seen: None,
        last: None,
        plugins,
        _task: None,
    });
    reload(cx);
}

fn follow_ground(cx: &mut App) {
    theme::set_over_ground(kernel::ground::ground(cx).shows_through(), cx);
}

fn read_sources(user: &theme::Stamp, plugins: &[PathBuf]) -> Vec<theme::ThemeSource> {
    detached_core::themes::read_files(user, plugins)
        .into_iter()
        .map(|f| theme::ThemeSource {
            path: f.path,
            own: f.own,
            text: f.text,
        })
        .collect()
}

/// Ensures the user's themes folder exists, seeding a starter copy when empty.
pub fn seed(dir: &Path) -> std::io::Result<()> {
    detached_core::themes::seed(dir, &theme::default_template())
}

pub(crate) fn reload(cx: &mut App) {
    let Some(w) = cx.try_global::<Watch>() else {
        return;
    };
    let list = w.plugins.read(cx).value.as_deref().unwrap_or_default();
    let themes: Vec<_> = plugin_themes(list)
        .map(|(hash, path)| (hash.to_owned(), path))
        .collect();
    let (dir, name, seen, last) = (
        w.dir.clone(),
        theme::chosen(cx),
        w.seen.clone(),
        w.last.clone(),
    );
    let load = blocking::run(cx, move || {
        let stamp = detached_core::themes::stamp(&dir);
        theme::scan(
            stamp,
            name,
            themes,
            seen.as_ref(),
            last.as_deref(),
            read_sources,
        )
    });
    let task = kernel::spawn(cx, async move |cx| {
        let Some(scanned) = load.await else {
            return;
        };
        cx.update(|cx| {
            let Some(applied) = theme::apply_scan(scanned, cx) else {
                return;
            };
            if cx.has_global::<Watch>() {
                let w = cx.global_mut::<Watch>();
                w.seen = Some(applied.seen);
                if applied.loaded {
                    w.last = applied.file;
                }
            }
        });
    });
    if cx.has_global::<Watch>() {
        cx.global_mut::<Watch>()._task = Some(task);
    }
}

/// Every theme that loads, by name, with its light and dark tokens.
pub fn previews(core: &AppState) -> Vec<(String, Theme, Theme)> {
    let dir = core.config_dir.join("themes");
    let plugins = detached_core::plugins::list(core, None).unwrap_or_default();
    let paths: Vec<_> = plugin_themes(&plugins).map(|(_, path)| path).collect();
    let user = detached_core::themes::stamp(&dir);
    let sources = read_sources(&user, &paths);
    theme::previews(&sources)
}

fn change_text_size(change: fn(i32) -> i32, cx: &mut App) {
    let previous = cx.default_global::<TextSizeSave>().0.take();
    let core = kernel::core(cx).clone();
    let save = kernel::spawn(cx, async move |cx| {
        if let Some(previous) = previous {
            previous.await;
        }
        let saved = cx.update(|cx| blocking::run(cx, move || core.change_text_size(change)));
        if let Err(error) = saved.await {
            cx.update(|cx| kernel::activity::say(error.to_string(), true, cx));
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
    vec![
        register("text.increase", "Increase Text Size", |n| {
            n + TEXT_SIZE_STEP
        }),
        register("text.decrease", "Decrease Text Size", |n| {
            n - TEXT_SIZE_STEP
        }),
        register("text.reset", "Reset Text Size", |_| DEFAULT_TEXT_SIZE),
    ]
}
