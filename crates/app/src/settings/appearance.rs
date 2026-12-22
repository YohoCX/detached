//! Appearance: the theme, light or dark, how big the text is.

use detached_core::api;
use detached_core::settings::{DEFAULT_TEXT_SIZE, MAX_TEXT_SIZE, MIN_TEXT_SIZE};
use gpui_kit::base::{RadioGroup, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div,
};
use kernel::blocking;
use kernel::settings::Settings;
use kit::Tone;
use kit::basis::small;
use kit::controls::{button, segmented};
use kit::patterns::{said, setting, settings, settings_page, theme_tile};
use kit::theme::Colors;
use kit::tokens::{space, width};
use ui::theme::{self, Mode};

use super::notice_failure;
use crate::{actions, appearance};

const MODES: [(Mode, &str); 3] = [
    (Mode::System, "System"),
    (Mode::Light, "Light"),
    (Mode::Dark, "Dark"),
];

/// A theme's name, its colors in the light and in the dark.
type Look = (String, Colors, Colors);

struct Page {
    looks: Vec<Look>,
}

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let core = kernel::core(cx).clone();
        let loaded = blocking::run(cx, move || appearance::previews(&core));
        kernel::spawn_entity(cx, async move |this, cx| {
            let looks = loaded.await.into_iter().map(|(name, light, dark)| {
                let of = |t| theme::kit::colors(t);
                (name, of(&light), of(&dark))
            });
            let looks = looks.collect();
            this.update(cx, |page: &mut Page, cx| {
                page.looks = looks;
                cx.notify();
            })
            .ok();
        })
        .detach();
        Page { looks: vec![] }
    })
    .into()
}

fn open_folder(cx: &mut App) {
    let dir = kernel::core(cx).config_dir.join("themes");
    let opened = blocking::run(cx, move || {
        appearance::seed(&dir)?;
        api::open_folder(&dir.to_string_lossy())
    });
    notice_failure(opened, cx);
}

impl Page {
    fn themes(&self, cx: &App) -> impl IntoElement + use<> {
        let dark = theme::is_dark(cx);
        let (names, current) = theme::names(cx);
        let tiles = names.into_iter().map(|name| {
            let look = self.looks.iter().find(|l| l.0 == name);
            let of = look.map(|l| if dark { l.2 } else { l.1 });
            let id = SharedString::from(format!("settings.theme.{name}"));
            theme_tile(id, name.clone(), of)
                .picked(name == current)
                .on_click(move |_, _, cx| theme::choose(&name, cx))
        });
        RadioGroup::new("settings.theme")
            .aria_label("Theme")
            .grid()
            .grid_cols(4)
            .gap(space::LG)
            .children(tiles)
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = theme::mode(cx);
        let modes = segmented("settings.mode", "Mode", MODES.map(|m| m.1))
            .picked(MODES.iter().position(|m| m.0 == mode).unwrap_or(0))
            .on_pick(|n, window, cx| theme::set_mode(MODES[n].0, window, cx));
        let percent = Settings::get(cx).text_size();
        let size: SharedString = format!("{percent}%").into();
        let act = |id: &'static str, label: &'static str, on: bool| {
            button(id, label)
                .disabled(!on)
                .on_click(move |_, window, cx| actions::dispatch(window, cx, id))
        };
        let shown = div()
            .id("settings.textSize")
            .test_support()
            .aria_label(size.clone())
            .flex_none()
            .min_w(width::letters(5))
            .flex()
            .justify_center()
            .child(small(size));
        let text = setting("settings.text", "Text size")
            .control(act("text.reset", "Reset", percent != DEFAULT_TEXT_SIZE).quiet())
            .control(act("text.decrease", "−", percent > MIN_TEXT_SIZE))
            .control(shown)
            .control(act("text.increase", "+", percent < MAX_TEXT_SIZE));
        let files = setting("settings.files", "Theme files")
            .about("Each file is a theme over the one it extends; an edit shows at once")
            .control(
                button("settings.themes", "Open themes folder")
                    .on_click(|_, _, cx| open_folder(cx)),
            );
        let error = theme::error(cx).map(|e| said("settings.themeError", e, Tone::Waits));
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
                    .child(files),
            )
    }
}
