//! Appearance: the theme, light or dark, how big the text is, what is behind the window.

use std::path::Path;

use detached_core::os;
use detached_core::settings::{DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE};
use gpui_kit::base::RadioGroup;
use gpui_kit::{
    AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::blocking;
use kit::Tone;
use kit::controls::{button, segmented, toggle};
use kit::patterns::{said, setting, settings, settings_page, stepper, theme_tile};
use kit::theme::file::File;
use kit::tokens::space;

use super::ground;
use crate::actions;
use crate::appearance::{self, Mode};
use crate::util::{notice_failure, outside};

const MODES: [(Mode, &str); 3] = [
    (Mode::System, "System"),
    (Mode::Light, "Light"),
    (Mode::Dark, "Dark"),
];

struct Page {
    looks: Vec<(String, File)>,
    _load: Task<()>,
    _sub: Subscription,
}

impl Page {
    fn reload(&mut self, cx: &mut Context<Self>) {
        let core = kernel::core(cx).clone();
        let loaded = blocking::run(cx, move || appearance::previews(&core));
        self._load = kernel::spawn_entity(cx, async move |this, cx| {
            let looks = loaded.await;
            this.update(cx, |page: &mut Page, cx| {
                page.looks = looks;
                cx.notify();
            })
            .ok();
        });
    }
}

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let _sub = appearance::observe_files(cx, Page::reload);
        let mut page = Page {
            looks: vec![],
            _load: Task::ready(()),
            _sub,
        };
        page.reload(cx);
        page
    })
    .into()
}

fn open_folder(cx: &mut App) {
    let dir = kernel::core(cx).config_dir.join("themes");
    let open = |dir: &Path| {
        appearance::seed(dir)?;
        os::open_path(dir)
    };
    notice_failure(outside(dir, open, cx), cx);
}

impl Page {
    fn themes(&self, cx: &App) -> impl IntoElement + use<> {
        let dark = appearance::is_dark(cx);
        let (names, current) = appearance::names(cx);
        let tiles = names.into_iter().map(|name| {
            let look = self.looks.iter().find(|l| l.0 == name);
            let of = look.map(|l| l.1.look(dark).colors);
            let id = SharedString::from(format!("settings.theme.{name}"));
            theme_tile(id, name.clone(), of)
                .picked(name == current)
                .on_click(move |_, _, cx| appearance::choose(&name, cx))
        });
        RadioGroup::new("settings.theme")
            .aria_label("Theme")
            .grid()
            .grid_cols(4)
            .gap(space::LG)
            .children(tiles)
    }
}

fn backgrounds(cx: &App) -> impl IntoElement + use<> {
    let now = ground::background(cx);
    let still = !now.ground.moves();
    let motion = toggle("settings.ground.motion", "Motion")
        .on(now.motion && !still)
        .disabled(still)
        .when(still, |t| t.tip("This background does not move"))
        .on_change(|on, _, cx| {
            let mut to = ground::background(cx);
            to.motion = on;
            ground::set_background(to, cx);
        });
    let behind = toggle("settings.ground.behind", "Behind the chat")
        .on(now.behind_chat)
        .on_change(|on, _, cx| {
            let mut to = ground::background(cx);
            to.behind_chat = on;
            ground::set_background(to, cx);
        });
    settings()
        .title("Background")
        .child(div().py(space::SM).child(ground::tiles(cx)))
        .child(
            setting("settings.ground.motion.row", "Motion")
                .about("Aurora drifts and snow falls while the window can be seen")
                .control(motion),
        )
        .child(
            setting("settings.ground.behind.row", "Behind the chat")
                .about("The background shows through the chat and the panel")
                .control(behind),
        )
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = appearance::mode(cx);
        let modes = segmented("settings.mode", "Mode", MODES.map(|m| m.1))
            .picked(MODES.iter().position(|m| m.0 == mode).unwrap_or(0))
            .on_pick(|n, _, cx| appearance::set_mode(MODES[n].0, cx));
        let percent = appearance::text_size(cx);
        let size: SharedString = format!("{percent}%").into();
        let act = |id: &'static str, label: &'static str, on: bool, why: &'static str| {
            button(id, label)
                .disabled(!on)
                .when(!on, |b| b.tip(why))
                .on_click(move |_, window, cx| actions::dispatch(window, cx, id))
        };
        let step = stepper(
            "settings.textSize",
            size,
            act(
                "text.decrease",
                "−",
                percent > MIN_TEXT_SIZE,
                "It cannot be smaller",
            ),
            act(
                "text.increase",
                "+",
                percent < MAX_TEXT_SIZE,
                "It cannot be larger",
            ),
        );
        let text = setting("settings.text", "Text size")
            .control(
                act(
                    "text.reset",
                    "Reset",
                    percent != DEFAULT_TEXT_SIZE,
                    "It is the usual size",
                )
                .quiet(),
            )
            .control(step);
        let pinches = ["Enlarge the picture", "Change the text size"];
        let pinch = segmented("settings.pinch", "Pinch", pinches)
            .picked(appearance::pinch_text(cx).into())
            .on_pick(|n, window, cx| appearance::set_pinch_text(n == 1, window, cx));
        let files = setting("settings.files", "Theme files")
            .about("Each file is a theme over the one it extends; an edit shows at once")
            .control(
                button("settings.themes", "Open themes folder")
                    .on_click(|_, _, cx| open_folder(cx)),
            );
        let error = appearance::error(cx).map(|e| said("settings.themeError", e, Tone::Waits));
        settings_page("settings.appearance", "Appearance", [])
            .child(
                settings()
                    .title("Theme")
                    .child(div().py(space::SM).child(self.themes(cx)))
                    .children(error),
            )
            .child(
                settings()
                    .child(
                        setting("settings.modes", "Mode")
                            .about("System follows the computer")
                            .control(modes),
                    )
                    .child(text)
                    .child(setting("settings.pinches", "Pinch").control(pinch))
                    .child(files),
            )
            .child(backgrounds(cx))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::{TestAppContext, VisualContext, rgb};
    use kernel::{invalidate, ui_state};

    use super::*;

    fn theme_json(name: &str, color: &str) -> String {
        format!(
            r#"{{"name": "{name}", "light": {{"primary": "{color}"}}, "dark": {{"primary": "{color}"}}}}"#
        )
    }

    fn wait_until(cx: &mut TestAppContext, what: &str, cond: impl Fn(&App) -> bool) {
        let start = Instant::now();
        while !cx.read(&cond) {
            assert!(
                start.elapsed() < detached_core::testutil::scaled(Duration::from_secs(5)),
                "{what}"
            );
            let tick = cx.executor().timer(Duration::from_millis(10));
            cx.foreground_executor().block_test(tick);
            cx.run_until_parked();
        }
    }

    #[gpui_kit::test]
    fn theme_previews_refresh_when_theme_files_are_created_or_edited(cx: &mut TestAppContext) {
        let Sandbox { dir, state } = Sandbox::new();
        let themes = state.config_dir.join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        std::fs::write(themes.join("mine.json"), theme_json("Mine", "#ff0000")).unwrap();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            ui_state::init(dir.path(), cx);
            kernel::init(Arc::new(state), cx);
            invalidate::watch(cx);
            appearance::init(cx);
            appearance::choose("Mine", cx);
        });
        wait_until(cx, "watcher and initial theme ready", |cx| {
            invalidate::watching(cx)
                && appearance::ready(cx)
                && kit::colors(cx).pri == rgb(0xff0000).into()
        });
        let window = cx.add_empty_window().window_handle();
        let view = cx
            .update_window(window, |_, window, cx| {
                page(window, cx).downcast::<Page>().unwrap()
            })
            .unwrap();
        let pri = |name: &'static str| {
            let view = view.clone();
            move |cx: &App| {
                view.read(cx)
                    .looks
                    .iter()
                    .find(|(n, _)| n == name)
                    .map(|(_, f)| f.light.colors.pri)
            }
        };
        wait_until(cx, "initial Mine preview", |cx| {
            pri("Mine")(cx) == Some(rgb(0xff0000).into())
        });

        std::fs::write(themes.join("mine.json"), theme_json("Mine", "#00ff00")).unwrap();
        std::fs::write(themes.join("added.json"), theme_json("Added", "#0000ff")).unwrap();
        wait_until(cx, "appearance reloaded edited and added themes", |cx| {
            appearance::names(cx).0.iter().any(|n| n == "Added")
                && kit::colors(cx).pri == rgb(0x00ff00).into()
        });
        wait_until(cx, "Mine preview updated and Added preview loaded", |cx| {
            pri("Mine")(cx) == Some(rgb(0x00ff00).into())
                && pri("Added")(cx) == Some(rgb(0x0000ff).into())
        });
        cx.update(kernel::end);
    }
}
