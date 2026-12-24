//! Asks you first: the short list of acts an agent never does without a yes, and what is allowed
//! already.

use detached_core::asks::{self, Row, Rule, Rules};
use gpui_kit::{
    AnyView, App, Context, IntoElement, ParentElement, Render, SharedString, Window,
    prelude::FluentBuilder,
};
use kernel::settings::Settings;
use kit::basis::small;
use kit::controls::{button, segmented, tag};
use kit::patterns::{Setting, setting, settings, settings_page};

use super::{save, shows_settings};

struct Page;

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    shows_settings(Page, cx)
}

fn row(row: Row, rules: &Rules) -> Setting {
    let id = SharedString::from(format!("asks.{row:?}").to_lowercase());
    let line = setting(SharedString::from(format!("{id}.row")), row.title()).about(row.about());
    if !row.settable() {
        return line.control(tag("Always asks"));
    }
    line.control(
        segmented(id, row.title(), ["Ask", "Do it"])
            .picked(usize::from(rules.row(row) == Rule::Do))
            .on_pick(move |n, _, cx| {
                let rule = [Rule::Ask, Rule::Do][n];
                save(cx, move |core| asks::set_row(core, row, rule).map(drop));
            }),
    )
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rules = Rules::read(Settings::get(cx));
        let allowed: Vec<_> = (rules.always.iter().cloned().enumerate())
            .map(|(n, allowed)| {
                let forget = allowed.clone();
                setting(("asks.always", n), allowed.text())
                    .about(allowed.row.title())
                    .control(button("forget", "Ask again").on_click(move |_, _, cx| {
                        let forget = forget.clone();
                        save(cx, move |core| asks::disallow(core, &forget).map(drop));
                    }))
            })
            .collect();
        settings_page("settings.asks", "Asks you first", [])
            .child(
                settings()
                    .child(small("All else an agent does by itself, in every way of working").dim())
                    .children(Row::ALL.map(|r| row(r, &rules))),
            )
            .when(!allowed.is_empty(), |page| {
                page.child(
                    settings()
                        .title("Always allowed")
                        .about("What you answered with Always")
                        .children(allowed),
                )
            })
    }
}
