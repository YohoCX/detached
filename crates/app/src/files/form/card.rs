//! One card of a form: what it is, what it sends, its button and what it gave last.

use std::time::Instant;

use detached_core::plugins::files::{Card, Code, Piece, ReadResult};
use gpui_kit::{
    AnyElement, App, Context, ElementId, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, relative,
};
use kit::Tone;
use kit::basis::{Icon, code, column, divider, heading, raised, ring_inside, row, small};
use kit::code::{card as code_card, lines};
use kit::controls::{button, chip, dot, icon_button, tip};
use kit::fmt::{count, took};
use kit::highlight::Language;
use kit::patterns::{banner, list_row};
use kit::tokens::{height, space, width};
use kit::{ElementExt, TestSupportExt};

use super::variables::{card_at, find, holds, tip as variable_tip};
use super::{Form, FormEvent, Last, Running};
use crate::files::result::{WAITING, waiting_words};

/// Longer code is folded to as many lines.
const SHORT: usize = 8;

impl Form {
    pub(super) fn card(
        &self,
        ix: usize,
        lit: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let card = &self.read.cards[ix];
        let line = card.line;
        let ringed =
            self.at == ix && self.focus.is_focused(window) && window.last_input_was_keyboard();
        let words = column()
            .flex_1()
            .gap_0()
            .child(
                div()
                    .id("title")
                    .min_w_0()
                    .tooltip(tip(card.title.clone()))
                    .child(heading(card.title.clone())),
            )
            .children((!card.about.is_empty()).then(|| small(card.about.clone()).dim().wraps()));
        let top = row()
            .items_start()
            .gap(space::MD)
            .when(self.at == ix, |top| {
                let spot = self.spot.clone();
                top.on_prepaint(move |bounds, _, _| spot.set(bounds))
            })
            .child(words)
            .child(self.send(card, lit, cx));
        let mut chips = 0;
        let has_head = !card.kind.is_empty() || !card.head.is_empty();
        let head = has_head.then(|| {
            let kind = (!card.kind.is_empty()).then(|| {
                let word = code(card.kind.clone()).strong();
                (div().flex_none().mr(space::SM))
                    .text_color(kit::colors(cx).kw)
                    .child(word)
                    .into_any_element()
            });
            self.pieces(line, kind, &card.head, &mut chips, cx)
        });
        let rows = card.rows.iter().map(|r| {
            let value = self.pieces(line, None, &r.value, &mut chips, cx);
            field_line(r.name.clone().into(), value)
        });
        let rows: Vec<_> = rows.collect();
        let codes = card.code.iter().enumerate();
        let codes: Vec<_> = codes.map(|(n, code)| self.code(ix, n, code, cx)).collect();
        let steps = steps(&self.read, card);
        let last = self.last.get(&line).map(|last| result(line, last, cx));
        let waiting = self
            .running
            .as_ref()
            .filter(|r| r.line == line)
            .and(self.waiting.as_deref())
            .map(|question| {
                banner(
                    SharedString::from(format!("plugin.form.waiting.{line}")),
                    waiting_words(question),
                )
                .tone(Tone::Waits)
            });
        raised(cx)
            .id(SharedString::from(format!("plugin.form.{line}")))
            .test_support()
            .aria_label(card.title.clone())
            .w_full()
            .gap(space::MD)
            .when(ringed, |d| ring_inside(d, kit::colors(cx)))
            .on_hover(cx.listener(move |form, over: &bool, _, cx| {
                form.point(over.then_some(ix), cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |form, _, _, cx| {
                    form.at = ix;
                    cx.notify();
                }),
            )
            .child(top)
            .children(waiting)
            .children(head)
            .children(part(rows, cx))
            .children(codes)
            .children(part(steps, cx))
            .children(last)
            .into_any_element()
    }

    fn send(&self, card: &Card, lit: bool, cx: &mut Context<Self>) -> AnyElement {
        let line = card.line;
        let id = SharedString::from(format!("plugin.send.{line}"));
        let running = self.running.as_ref().filter(|r| r.line == line);
        let Some(running) = running else {
            let send = button(id, "Send").icon(Icon::Play);
            let send = if lit { send.main() } else { send.quiet() };
            let send = send.on_click(cx.listener(
                move |form, e: &gpui_kit::ClickEvent, window, cx| {
                    // The button is another one while it is busy and would lose the keyboard.
                    form.focus.focus(window, cx);
                    cx.emit(FormEvent::Send(line, e.position()));
                },
            ));
            return send.into_any_element();
        };
        let stop = icon_button("plugin.stop", Icon::Stop, "Cancel").on_click(cx.listener(
            |form, _, window, cx| {
                form.focus.focus(window, cx);
                cx.emit(FormEvent::Stop);
            },
        ));
        row()
            .flex_none()
            .gap(space::XS)
            .child(
                // Its words change and the seconds go on in one place.
                row().min_w(width::letters(14)).justify_end().child(
                    button(id, running.words(self.waiting.is_some()))
                        .busy(true)
                        .shrinks(width::tag())
                        .aside(running.seconds(cx)),
                ),
            )
            .child(stop)
            .into_any_element()
    }

    /// Text and chips one after another, as many lines as it takes.
    fn pieces(
        &self,
        line: u32,
        lead: Option<AnyElement>,
        pieces: &[Piece],
        chips: &mut usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut out = Vec::new();
        for piece in pieces {
            match piece {
                Piece::Text(text) => {
                    out.extend(broken(text).map(|part| {
                        let part = code(part.to_owned()).wraps();
                        div().min_w_0().max_w_full().child(part).into_any_element()
                    }));
                }
                Piece::Variable(name) => {
                    let id = SharedString::from(format!("plugin.chip.{line}.{chips}"));
                    *chips += 1;
                    out.push(self.chip(id, name, cx));
                }
            }
        }
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .min_h(height::row())
            .gap_y(space::XS / 2.)
            .children(lead)
            .children(out)
            .into_any_element()
    }

    fn chip(&self, id: SharedString, name: &str, cx: &mut Context<Self>) -> AnyElement {
        let of = find(&self.read, name);
        let word = of.and_then(|v| v.text.clone().filter(|_| v.state == super::Value));
        let state = of.map_or(super::Missing, |v| v.state);
        let tip = variable_tip(&self.read, name, self.environment.as_deref());
        let form = cx.weak_entity();
        let name = name.to_owned();
        chip(id, word.unwrap_or_else(|| name.clone()), holds(state))
            .tip(tip)
            .on_press(move |by, _, cx| {
                let ask = FormEvent::Ask(name.clone(), by);
                form.update(cx, |_, cx| cx.emit(ask)).ok();
            })
            .into_any_element()
    }

    fn code(&self, card: usize, n: usize, code: &Code, cx: &mut Context<Self>) -> AnyElement {
        let id = ElementId::from(SharedString::from(format!("code.{n}")));
        let all = code.text.trim_end();
        let long = all.lines().count();
        let open = self.unfolded.contains(&(card, n));
        let cut = long > SHORT && !open;
        let shown = match cut {
            true => all.lines().take(SHORT).collect::<Vec<_>>().join("\n"),
            false => all.to_owned(),
        };
        let language = Language::of_tag(&code.language).unwrap_or_else(Language::plain);
        let title = match code.title.as_str() {
            "" => language.name.to_owned(),
            title => title.to_owned(),
        };
        let fold = (long > SHORT).then(|| {
            let words = match cut {
                true => format!("Show all {}", count(long, "line", "lines")),
                false => "Show less".into(),
            };
            let fold = SharedString::from(format!("plugin.fold.{card}.{n}"));
            let fold = button(fold, words).quiet();
            row()
                .px(space::XS)
                .pb(space::XS)
                .child(fold.on_click(cx.listener(move |form, _, _, cx| form.fold(card, n, cx))))
        });
        code_card(id.clone(), title)
            .inset()
            .copy(all.to_owned())
            .child(lines((id, "lines"), language, shown))
            .children(fold)
            .into_any_element()
    }
}

/// What a line ends after, so that a long address goes on in the next one.
fn broken(text: &str) -> impl Iterator<Item = &str> {
    text.split_inclusive(['/', '?', '&', ',', ';', ' '])
}

/// A dim name and what stands at it.
fn field_line(name: SharedString, value: impl IntoElement) -> AnyElement {
    row()
        .items_start()
        .gap(space::MD)
        .child(
            div()
                .id(name.clone())
                .flex_none()
                .w(width::letters(18))
                .max_w(relative(0.35))
                .py(space::XS)
                .tooltip(tip(name.clone()))
                .child(small(name).faint()),
        )
        .child(div().flex_1().min_w_0().child(value))
        .into_any_element()
}

/// Lines under a separator.
fn part(lines: Vec<AnyElement>, cx: &App) -> Option<AnyElement> {
    (!lines.is_empty()).then(|| {
        column()
            .gap_0()
            .child(divider(cx).mb(space::SM))
            .children(lines)
            .into_any_element()
    })
}

fn steps(read: &ReadResult, card: &Card) -> Vec<AnyElement> {
    let first: Vec<_> = (card.first.iter())
        .filter_map(|line| Some(card_at(read, *line)?.title.clone()))
        .collect();
    let said = card
        .steps
        .iter()
        .map(|s| (s.when.clone(), s.text.clone(), Tone::Dim));
    let first = (!first.is_empty()).then(|| ("First".into(), first.join(", "), Tone::Runs));
    said.chain(first)
        .map(|(when, words, tone)| {
            let words = small(words).tone(tone).wraps();
            field_line(when.into(), div().py(space::XS).child(words))
        })
        .collect()
}

fn result(line: u32, last: &Last, cx: &mut Context<Form>) -> AnyElement {
    let id = SharedString::from(format!("plugin.last.{line}"));
    let row = list_row(id, last.title.clone())
        .tip(last.title.clone())
        .leading(dot(last.tone, last.word))
        .trailing(Icon::Chevron.size(kit::tokens::CHEVRON))
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(FormEvent::Show(line))));
    div().mx(-space::SM).child(row).into_any_element()
}

impl Running {
    fn words(&self, waiting: bool) -> SharedString {
        if waiting {
            return WAITING.into();
        }
        match &self.first {
            Some(title) => format!("{title}…").into(),
            None => "Sending…".into(),
        }
    }

    fn seconds(&self, cx: &App) -> SharedString {
        let now: Instant = cx.background_executor().now();
        took(Some(now.duration_since(self.since).as_secs())).into()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_address_breaks_after_its_parts() {
        let parts: Vec<_> = super::broken("/v3/runs?a=1&b=2").collect();
        assert_eq!(parts, ["/", "v3/", "runs?", "a=1&", "b=2"]);
    }
}
