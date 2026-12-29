//! The findings of a round: a row each, and the picked one beside them or open under its row.

use std::path::Path;

use gpui_kit::KeyDownEvent;
use kit::basis::{heading, scroll, tiny};
use kit::controls::{button, icon_button};
use kit::diff::diff;
use kit::patterns::{ListRow, empty};
use kit::tokens::{CHEVRON, height, radius, width};

use super::*;
use crate::files::Shown;

/// The lines of code in sight under a finding.
const LINES: f32 = 13.;

fn at(f: &Finding, file: &str) -> String {
    match f.line {
        0 => file.into(),
        line => format!("{file}:{line}"),
    }
}

/// "watch.rs:228".
fn short_place(f: &Finding) -> String {
    let name = Path::new(&f.file).file_name().and_then(|s| s.to_str());
    at(f, name.unwrap_or(&f.file))
}

fn id(what: &str, f: &Finding) -> SharedString {
    format!("council.{what}.{}", f.id).into()
}

impl RunView {
    fn finding_row(&self, f: &Finding, cx: &Context<Self>) -> ListRow {
        let picked = self.selected.as_ref() == Some(&f.id);
        let fate = self.mark(&f.id, cx).map(|(_, fate)| fate);
        let verdict = f.verdict.as_deref().unwrap_or("unverified");
        let said = match &fate {
            Some(fate) => format!("{verdict} · {}", fate.text()),
            None => verdict.to_string(),
        };
        let word = match &fate {
            Some(Fate::Fixed) => "fixed",
            Some(Fate::FixReady) => "fix ready",
            Some(Fate::Dismissed(_)) => "dismissed",
            Some(Fate::Deferred) => "deferred",
            None | Some(Fate::Open) if verdict == "unverified" => "",
            None | Some(Fate::Open) => verdict,
        };
        let place = at(f, &f.file);
        let sort = format!("{} · {said}", f.severity);
        let tip = match f.file.is_empty() {
            true => format!("{}\n{sort}", f.title),
            false => format!("{}\n{place} · {sort}", f.title),
        };
        let ids = [&*self.repo, &self.task, &self.round, &f.id];
        let fix = kernel::council::fixes::find_in(self.scope.id(), &ids.into(), cx);
        let works = fix.is_some_and(|fix| {
            use kernel::council::fixes::Phase;
            let phase = &fix.read(cx).phase;
            matches!(phase, Phase::Making | Phase::Working | Phase::Checking)
        });
        let settled = matches!(
            fate,
            Some(Fate::Fixed | Fate::Dismissed(_) | Fate::Deferred)
        );
        let beside = self.beside(cx).is_some();
        let shows_place = !f.file.is_empty() && !picked && !self.narrow() && !beside;
        let facts = row()
            .children(works.then(|| kit::basis::spinner(Tone::Runs.color(cx))))
            .children(shows_place.then(|| {
                div()
                    .id(id("location", f))
                    .test_support()
                    .aria_label(place)
                    .min_w_0()
                    .child(tiny(short_place(f)).faint())
            }))
            .children((!word.is_empty()).then(|| {
                div()
                    .id(id("mark", f))
                    .test_support()
                    .aria_label(said)
                    .child(tiny(word.to_owned()).dim())
            }));
        let fold = if picked { Icon::Down } else { Icon::Chevron };
        let finding = f.clone();
        let mut line = super::super::finding::row(id("finding", f), f.title.clone(), &f.severity)
            .says(format!("{} · {verdict} · {}", f.severity, f.title))
            .tip(tip)
            .tone(if settled { Tone::Dim } else { Tone::Ink })
            .facts(facts)
            .picked(picked)
            .on_click(cx.listener(move |v, _, window, cx| {
                window.focus(&v.focus, cx);
                if picked && !beside {
                    v.folded = true;
                    v.clear_selection(cx);
                    return cx.notify();
                }
                v.select(&finding, cx);
            }));
        if !beside {
            line = line.leading(fold.size(CHEVRON));
        }
        for act in self.row_actions(f, fate.as_ref(), cx) {
            line = line.action(act);
        }
        line
    }

    fn row_actions(
        &self,
        f: &Finding,
        fate: Option<&Fate>,
        cx: &Context<Self>,
    ) -> Vec<kit::controls::Button> {
        type Act = fn(&mut RunView, &Finding, &mut Window, &mut Context<RunView>);
        let act = |what: &str, icon: Icon, name: &'static str, run: Act| {
            let finding = f.clone();
            icon_button(id(what, f), icon, name).on_click(cx.listener(move |v, _, window, cx| {
                cx.stop_propagation();
                v.select(&finding, cx);
                run(v, &finding, window, cx);
            }))
        };
        let open = (!f.file.is_empty()).then(|| {
            act("row.open", Icon::File, "Open the file", |v, f, w, cx| {
                v.open_finding_file(f, w, cx)
            })
        });
        let fix = self.can_fix(&f.id, cx).then(|| {
            act("row.fix", Icon::Edit, "Fix it", |v, _, w, cx| {
                v.open_fix(w, cx)
            })
        });
        let undecided = matches!(fate, Some(Fate::Open | Fate::FixReady));
        let dismiss = (undecided && !self.read_only).then(|| {
            act("row.dismiss", Icon::Close, "Dismiss", |v, f, w, cx| {
                v.ask_reason(f.id.clone(), w, cx)
            })
        });
        open.into_iter().chain(fix).chain(dismiss).collect()
    }

    /// Where it is, how it stands and who found it.
    fn meta(&self, f: &Finding, cx: &Context<Self>) -> AnyElement {
        let place = at(f, &f.file);
        let open = (!f.file.is_empty()).then(|| {
            let finding = f.clone();
            button("council.detail.location", short_place(f))
                .quiet()
                .icon(Icon::File)
                .shrinks(kit::tokens::width::tag())
                .tip(format!("Open {place}"))
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.open_finding_file(&finding, window, cx);
                }))
        });
        let stands = self.mark(&f.id, cx).map(|(text, _)| {
            div()
                .id("council.disposition")
                .test_support()
                .aria_label(text.clone())
                .min_w_0()
                .child(tiny(text).dim())
        });
        let from = (!f.sources.is_empty()).then(|| {
            let from = f.sources.join(", ");
            div()
                .id("council.detail.sources")
                .test_support()
                .min_w_0()
                .tooltip(kit::controls::tip(from.clone()))
                .child(tiny(format!("by {from}")).faint())
        });
        row()
            .id("council.detail.meta")
            .test_support()
            .min_w_0()
            .overflow_hidden()
            .children(open)
            .children(stands)
            .children(from)
            .into_any_element()
    }

    /// The code the finding is about, at its line.
    fn code(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let patch = self.patch.read(cx);
        let doc = patch.doc.as_ref()?;
        let words = |words: SharedString| {
            let doc = doc.clone();
            let open = button("council.diff.open", "Open it").on_click(
                cx.listener(move |v, _, window, cx| v.show(Doc::Diff(doc.clone()), window, cx)),
            );
            empty(words).button(open).into_any_element()
        };
        let body = match &patch.shown {
            Shown::Reading => empty("Reading the file…").into_any_element(),
            Shown::Words(why) => words(why.clone()),
            Shown::Diff => div()
                .h(height::line() * LINES)
                .child(diff(doc.path.clone(), &patch.state))
                .into_any_element(),
        };
        let range = match &self.range {
            Some((a, b)) => format!("Reviewed range: {a}..{b}"),
            None => "Archive has no pinned revisions. Diff: HEAD → working tree.".into(),
        };
        let short = |sha: &str| kit::fmt::short_sha(sha, 8).to_owned();
        let of = match &self.range {
            Some((a, b)) => format!("{} → {}", short(a), short(b)),
            None => "HEAD → working tree".into(),
        };
        let code = column()
            .id("council.diff")
            .test_support()
            .w_full()
            .gap_0()
            .overflow_hidden()
            .rounded(radius::CARD)
            .bg(kit::theme::colors(cx).code)
            .child(body);
        Some(
            column()
                .gap(space::XS)
                .child(code)
                .child(
                    div()
                        .id("council.diff.range")
                        .test_support()
                        .aria_label(range.clone())
                        .tooltip(kit::controls::tip(range))
                        .px(space::SM)
                        .child(tiny(of).faint()),
                )
                .into_any_element(),
        )
    }

    fn detail(&self, f: &Finding, cx: &Context<Self>) -> AnyElement {
        column()
            .id("council.findings.detail")
            .test_support()
            .min_w_0()
            .gap(space::MD)
            .pt(space::XS)
            .pb(space::LG)
            .px(space::SM)
            .child(self.meta(f, cx))
            .child(
                column()
                    .w_full()
                    .min_w_0()
                    .max_w(width::page())
                    .gap(space::MD)
                    .children(self.markdown.clone())
                    .children(self.fixes.get(&f.id).map(|(card, _)| card.clone()))
                    .children(self.actions(f, cx)),
            )
            .children(self.code(cx))
            .into_any_element()
    }

    fn line(&self, f: &Finding, cx: &Context<Self>) -> AnyElement {
        let picked = self.selected.as_ref() == Some(&f.id) && self.beside(cx).is_none();
        column()
            .gap_0()
            .child(self.finding_row(f, cx))
            .children(picked.then(|| self.detail(f, cx)))
            .into_any_element()
    }

    fn picked_beside(&self, shown: &[Finding], cx: &Context<Self>) -> impl IntoElement + use<> {
        let picked = shown
            .iter()
            .find(|f| self.selected.as_ref() == Some(&f.id))
            .map(|f| {
                column()
                    .gap_0()
                    .child(
                        div()
                            .px(space::SM)
                            .max_w(width::page())
                            .child(heading(f.title.clone()).wraps()),
                    )
                    .child(self.detail(f, cx))
            });
        column()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .child(scroll("council.finding.beside", column().children(picked)).track(&self.beside))
    }

    /// `about` and the findings in one scroll, with the keys that walk them.
    pub(super) fn findings(
        &mut self,
        run: &Run,
        about: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let shown = self.visible_findings(run, cx);
        let beside = self.beside(cx).filter(|_| !shown.is_empty());
        let own = shown.len()
            - if self.show_aside {
                run.set_aside.len()
            } else {
                0
            };
        let has_none = own == 0 && !run.findings.is_empty();
        if std::mem::take(&mut self.bring)
            && let Some(at) = shown
                .iter()
                .position(|f| self.selected.as_ref() == Some(&f.id))
        {
            let aside = at >= own;
            // `about`, an optional empty notice, and the aside header precede set-aside rows.
            let at = at + 1 + usize::from(aside) + usize::from(aside && has_none);
            match beside {
                Some(_) => self.scroll.scroll_to_item(at),
                None => self.scroll.scroll_to_top_of_item(at),
            }
        }
        let none = has_none.then(|| {
            div()
                .id("council.findings.empty")
                .test_support()
                .child(empty("No matching findings"))
        });
        let clean =
            (run.findings.is_empty() && run.set_aside.is_empty()).then(|| empty(self.nothing(cx)));
        let aside = (!run.set_aside.is_empty()).then(|| {
            let fold = if self.show_aside {
                Icon::Down
            } else {
                Icon::Chevron
            };
            let title = format!("Set aside ({})", run.set_aside.len());
            kit::patterns::list_row("council.setAside", title)
                .tone(Tone::Dim)
                .leading(fold.size(CHEVRON))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.show_aside = !v.show_aside;
                    cx.notify();
                }))
        });
        let list = scroll("council.findings.list", about)
            .track(&self.scroll)
            .children(shown[..own].iter().map(|f| self.line(f, cx)))
            .children(none)
            .children(clean)
            .children(aside)
            .children(shown[own..].iter().map(|f| self.line(f, cx)));
        let list = match beside {
            Some(wide) => row()
                .size_full()
                .min_h_0()
                .items_start()
                .gap(space::MD)
                .child(column().flex_none().w(wide).h_full().min_h_0().child(list))
                .child(self.picked_beside(&shown, cx))
                .into_any_element(),
            None => list.into_any_element(),
        };
        column()
            .id("council.findings")
            .test_support()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .size_full()
            .min_h_0()
            .gap_0()
            .child(list)
            .into_any_element()
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = &e.keystroke.modifiers;
        if m.control || m.alt || m.platform || !crate::keymap::navigating(window) {
            return;
        }
        match e.keystroke.key.as_str() {
            "j" | "down" => self.step_finding(1, cx),
            "k" | "up" => self.step_finding(-1, cx),
            "enter" if self.focus.is_focused(window) => match self.selected_data.clone() {
                Some(f) => self.open_finding_file(&f, window, cx),
                None => return,
            },
            _ => return,
        }
        cx.stop_propagation();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::git::testutil::Sandbox;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, WindowOptions, px};

    use super::*;

    struct Host {
        view: Entity<RunView>,
        run: Run,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let about = div().h(height::row()).into_any_element();
            let body = self
                .view
                .update(cx, |v, cx| v.findings(&self.run, about, cx));
            div()
                .flex()
                .flex_col()
                .w(width::letters(50))
                .h(height::row() * 6.)
                .child(body)
        }
    }

    fn sample(id: &str, verdict: Option<&str>) -> Finding {
        Finding {
            id: id.into(),
            severity: "minor".into(),
            title: format!("Finding {id}"),
            verdict: verdict.map(String::from),
            ..Finding::default()
        }
    }

    #[gpui_kit::test]
    fn scroll_to_set_aside_finding_accounts_for_empty_primary_notice(cx: &mut TestAppContext) {
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| {
            gpui_kit::init(cx);
            kit::init(cx);
            kernel::init(Arc::new(state), cx);
        });
        let run = Run {
            findings: vec![sample("p0", None)],
            set_aside: (0..16).map(|i| sample(&format!("a{i}"), None)).collect(),
            ..Run::default()
        };
        let target = run.set_aside[5].clone();
        let mut view = None;
        let window = cx.update(|cx| {
            cx.open_window(WindowOptions::default(), |_, cx| {
                let run_view =
                    cx.new(|cx| RunView::new("repo".into(), "t".into(), "r".into(), true, cx));
                view = Some(run_view.clone());
                cx.new(|_| Host {
                    view: run_view,
                    run,
                })
            })
            .unwrap()
        });
        let view = view.unwrap();
        let mut vcx = VisualTestContext::from_window(window.into(), cx);
        for filter in [Filter::All, Filter::Verified] {
            view.update(&mut vcx, |v, cx| {
                v.filter = filter;
                v.show_aside = true;
                v.width = width::letters(50);
                v.selected = Some(target.id.clone());
                v.bring = true;
                cx.notify();
            });
            vcx.update(|w, cx| {
                w.render_frame(cx);
                w.render_frame(cx);
                let list_top = w.find("council.findings.list").bounds().top();
                let item_top = w.find(id("finding", &target)).bounds().top();
                assert!(
                    (item_top - list_top).abs() <= px(1.),
                    "target landed at {item_top:?}, list starts at {list_top:?}"
                );
            });
        }
        vcx.update(|_, cx| kernel::end(cx));
        vcx.run_until_parked();
    }
}
