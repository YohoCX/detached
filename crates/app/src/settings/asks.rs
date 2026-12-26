//! Asks you first: the short list of acts an agent never does without a yes, and what is allowed
//! already.

use detached_core::asks::{Row, Rule, Rules};
use gpui_kit::{
    AnyView, App, Context, IntoElement, ParentElement, Render, SharedString, Window,
    prelude::FluentBuilder,
};
use kernel::calls::{Scope, SettingsEdit};
use kernel::settings::Settings;
use kit::basis::small;
use kit::controls::{button, segmented, tag};
use kit::patterns::{Setting, setting, settings, settings_page};

use super::{locked, save, shows_settings, whose};

struct Page(Scope);

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    shows_settings(Page, cx)
}

fn row(row: Row, rules: &Rules, scope: &Scope) -> Setting {
    let id = SharedString::from(format!("asks.{row:?}").to_lowercase());
    let line = setting(SharedString::from(format!("{id}.row")), row.title()).about(row.about());
    if !row.settable() {
        return line.control(tag("Always asks"));
    }
    let locked = locked(scope).is_some();
    let scope = scope.clone();
    line.control(
        segmented(id, row.title(), ["Ask", "Do it"])
            .picked(usize::from(rules.row(row) == Rule::Do))
            .disabled(locked)
            .on_pick(move |n, _, cx| {
                let rule = [Rule::Ask, Rule::Do][n];
                save(&scope, SettingsEdit::Asks(row, rule), cx);
            }),
    )
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scope = &self.0;
        let rules = Settings::in_scope(cx, scope.id()).map_or_else(Rules::default, Rules::read);
        let locked = locked(scope).is_some();
        let allowed: Vec<_> = (rules.always.iter().cloned().enumerate())
            .map(|(n, allowed)| {
                let (forget, scope) = (allowed.clone(), scope.clone());
                setting(("asks.always", n), allowed.text())
                    .about(allowed.row.title())
                    .control(button("forget", "Ask again").disabled(locked).on_click(
                        move |_, _, cx| {
                            save(&scope, SettingsEdit::AskAgain(forget.clone()), cx);
                        },
                    ))
            })
            .collect();
        settings_page("settings.asks", "Asks you first", [])
            .children(whose("settings.asks.host", scope, cx))
            .child(
                settings()
                    .child(small("All else an agent does by itself, unless its mission works step by step").dim())
                    .children(Row::ALL.map(|r| row(r, &rules, scope))),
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
