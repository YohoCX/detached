//! The Appearance page of Settings: the theme, light or dark, and the folder of theme files.

use std::path::{Path, PathBuf};

use detached_core::api;
use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::settings::{DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE, TEXT_SIZE_STEP};
use detached_core::state::AppState;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, BoxShadow, Context, FontWeight, Global, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Task, Window, div, prelude::FluentBuilder, px, relative,
};
use kernel::blocking;
use kernel::invalidate;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state::UiState;
use ui::key_hints::HintClick;
use ui::page::{button, card, item, labeled, layout, toggle};
use ui::theme::{Mode, Theme, space};
use ui::{Icon, radius, segmented, text, theme};

use crate::actions::{self, Group, Registration};
use crate::shell::popups::waiting_hud;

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

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let core = kernel::core(cx).clone();
        let loaded = blocking::run(cx, move || previews(&core));
        kernel::spawn_entity(cx, async move |this, cx| {
            let previews = loaded.await;
            let _ = this.update(cx, |a: &mut Appearance, cx| {
                a.previews = previews;
                cx.notify();
            });
        })
        .detach();
        Appearance { previews: vec![] }
    })
    .into()
}

struct Appearance {
    previews: Vec<(String, Theme, Theme)>,
}

impl Appearance {
    /// A radio card for theme `name`, its preview drawn in that theme's own tokens.
    fn swatch(&self, name: String, on: bool, cx: &App) -> impl IntoElement + use<> {
        let t = theme(cx);
        let own = self.previews.iter().find(|p| p.0 == name);
        let own = own.map(|p| if theme::is_dark(cx) { &p.2 } else { &p.1 });
        let bar = |w: f32, h: f32| div().w(relative(w)).h(px(h)).rounded_full();
        let preview = own.map(|o| {
            div()
                .flex()
                .h(px(72.))
                .pt(space::MD)
                .pr(space::MD)
                .pl(space::XL)
                .rounded(radius::ICON_BUTTON)
                .bg(o.window_bg)
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(space::SM)
                        .p(space::MD)
                        .rounded_t(radius::KBD)
                        .bg(o.panel_bg)
                        .child(bar(0.4, 6.).bg(o.accent))
                        .child(bar(0.8, 4.).bg(o.muted.opacity(0.6)))
                        .child(bar(0.6, 4.).bg(o.muted.opacity(0.6))),
                )
        });
        let ring = BoxShadow::new(px(0.), px(0.), t.selected_ring).spread_radius(px(1.));
        let chosen = name.clone();
        div()
            .id(SharedString::from(format!("settings.theme.{name}")))
            .test_support()
            .role(Role::RadioButton)
            .aria_label(name.clone())
            .aria_toggled(on.into())
            .tooltip(ui::tooltip::for_text(name.clone()))
            .flex()
            .flex_col()
            .gap(space::MD)
            .min_w_0()
            .pt(space::MD)
            .px(space::MD)
            .pb(space::LG)
            .rounded(radius::FIELD)
            .border_1()
            .border_color(if on { t.selected_ring } else { t.line })
            .bg(t.header_bg)
            .cursor_pointer()
            .when(on, |c| c.shadow(vec![ring]))
            .when(!on, |c| c.hover(|s| s.bg(t.hover)))
            .on_hint_click(move |_, _, cx| theme::choose(&chosen, cx))
            .child(preview.unwrap_or_else(|| div().h(px(72.))))
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .px(space::XS)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .when(on, |d| {
                        d.text_color(t.fg).child(
                            div()
                                .id("settings.theme.selected")
                                .test_support()
                                .flex_none()
                                .text_color(t.accent)
                                .child(Icon::Check),
                        )
                    }),
            )
    }
}

impl Render for Appearance {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dir = kernel::core(cx).config_dir.join("themes");
        let error = theme::error(cx).map(|e| {
            labeled("settings.themeError", e)
                .text_color(theme(cx).warning)
                .text_size(text::small())
        });
        let (names, current) = theme::names(cx);
        let swatches = names.into_iter().map(|n| {
            let on = n == current;
            self.swatch(n, on, cx)
        });
        let themes = div()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .px(space::XXS)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Theme"),
            )
            .child(
                div()
                    .id("settings.theme")
                    .test_support()
                    .role(Role::RadioGroup)
                    .aria_label("Theme")
                    .grid()
                    .grid_cols(3)
                    .gap(space::LG)
                    .children(swatches),
            );
        let modes = [
            (Mode::System, "System"),
            (Mode::Light, "Light"),
            (Mode::Dark, "Dark"),
        ];
        let mode = item("Mode", Some("System follows the OS".into()), cx).child(segmented(
            "settings.mode",
            &modes,
            theme::mode(cx),
            theme::set_mode,
            cx,
        ));
        let percent = Settings::get(cx).text_size();
        let change = |id, label, enabled| {
            button(id, label, enabled, cx, move |_, w, cx| {
                actions::dispatch(w, cx, id)
            })
        };
        let percent_label = format!("{percent}%");
        let text_size = item("Text size", None, cx).child(
            div()
                .flex()
                .items_center()
                .gap(space::MD)
                .child(change("text.decrease", "−", percent > MIN_TEXT_SIZE))
                .child(
                    ui::metric(percent_label.clone(), theme::settings::text_size_min(), cx)
                        .id("settings.textSize")
                        .test_support()
                        .aria_label(percent_label)
                        .text_center(),
                )
                .child(change("text.increase", "+", percent < MAX_TEXT_SIZE))
                .child(change("text.reset", "Reset", percent != DEFAULT_TEXT_SIZE)),
        );
        let detail = "Each file is a theme over the one it extends; an edit shows at once";
        let folder = item("Theme files", Some(detail.into()), cx).child(button(
            "settings.themes",
            "Open folder",
            true,
            cx,
            move |_, _, cx| {
                let dir = dir.clone();
                let opened = blocking::run(cx, move || {
                    seed(&dir)?;
                    api::open_folder(&dir.to_string_lossy())
                });
                kernel::spawn(cx, async move |cx| {
                    if let Err(e) = opened.await {
                        cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                    }
                })
                .detach();
            },
        ));
        let alerts = waiting_hud::enabled(cx);
        let needs_you = item(
            "Background Needs you alerts",
            Some("Show waiting items while Detached is in the background.".into()),
            cx,
        )
        .child(
            toggle(
                "settings.waitingAlerts",
                alerts,
                "Background Needs you alerts",
                window,
                cx,
            )
            .on_hint_click(move |_, w, cx| {
                waiting_hud::set_enabled(!alerts, cx);
                w.refresh();
            }),
        );
        let rows = [mode, text_size, folder, needs_you]
            .into_iter()
            .chain(error.map(|e| item(e, None, cx)));
        layout(
            "settings.appearance",
            "Appearance",
            "How Detached looks.",
            None,
            cx,
        )
        .child(themes)
        .child(card(None, None, rows, cx))
    }
}
