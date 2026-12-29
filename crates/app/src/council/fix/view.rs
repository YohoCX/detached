//! The card as it is drawn.

use detached_core::council::record::Fixing;
use gpui_kit::{AnyElement, KeyDownEvent};
use kernel::council::FixState;
use kernel::doc::Location;
use kit::basis::{small, tiny};
use kit::controls::{dot, field};
use kit::fmt::count;
use kit::highlight::Language;
use kit::input::Escape;
use kit::patterns::list_row;

use super::*;
use crate::settings;

/// How a Fix that was made stands.
struct Stands {
    words: String,
    tone: Tone,
    /// Its re-check goes on.
    checking: bool,
    passed: bool,
}

/// A line of buttons, on more lines where there is no room.
fn acts() -> gpui_kit::Div {
    row().flex_wrap().gap(space::XS)
}

fn note(id: &'static str, words: impl Into<SharedString>, tone: Tone) -> AnyElement {
    let words = words.into();
    div()
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .child(small(words).tone(tone).wraps())
        .into_any_element()
}

impl FixCard {
    /// What can be done where no Fix may run.
    fn untrusted(&self, cx: &Context<Self>) -> Vec<Button> {
        let rounds = self.rounds.read(cx).value.as_ref();
        let task = rounds.and_then(|r| r.tasks.get(&self.task));
        let Some(f) = (self.record(cx)).and_then(|s| s.found(&self.finding).cloned()) else {
            return Vec::new();
        };
        let at = Location {
            repo: self.repo.clone(),
            rev: None,
            path: f.finding.file.clone(),
            line: Some(f.finding.line),
            doc: None,
        };
        let mark = (!task.is_some_and(|t| t.marked)).then(|| {
            button("council.fix.mark", "Let agents work here")
                .tip(settings::AGENTS_WORK)
                .on_click(cx.listener(|v, _, _, cx| v.act(FixAction::Trust, cx)))
        });
        let scope = self.scope.id().clone();
        let yourself = button("council.fix.yourself", "Fix it yourself")
            .quiet()
            .on_click(move |_, _, cx| {
                if Workspace::get(cx).scope().id() == &scope {
                    let doc = Doc::File(at.clone());
                    Workspace::global(cx).update(cx, |w, cx| w.show(doc, cx));
                }
            });
        mark.into_iter().chain([yourself]).collect()
    }

    fn offers(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let offers = self.untrusted(cx);
        (!offers.is_empty()).then(|| {
            column()
                .gap(space::SM)
                .child(untrusted_note())
                .child(acts().children(offers))
                .into_any_element()
        })
    }

    /// The brief to edit, the trust at the head, and Start once its settings are accepted.
    fn form(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.idle() {
            return None;
        }
        let brief = self.text.as_ref().filter(|_| self.edits).map(|text| {
            div()
                .id("council.fix.brief")
                .test_support()
                .aria_label(text.read(cx).value())
                .child(
                    field("council.fix.text", text, "What the Fix is to do")
                        .disabled(self.pending.is_some()),
                )
        });
        let form = column()
            .id("council.fix.form")
            .test_support()
            .track_focus(&self.focus)
            .capture_action(cx.listener(|v, _: &Escape, window, cx| v.leave(window, cx)))
            .on_key_down(cx.listener(|v, key: &KeyDownEvent, window, cx| {
                if key.keystroke.key == "escape" {
                    v.leave(window, cx);
                }
            }))
            .gap(space::SM)
            .children(brief);
        if let Some(step) = self.pending {
            let busy = match step {
                Step::Preview => "Reading what it needs",
                Step::Accept => "Accepting the settings",
                Step::Start => "Making its worktree",
            };
            let form = form.child(dot(Tone::Runs, busy).worded());
            return Some(form.into_any_element());
        }
        let close = |words: &'static str| {
            button("council.fix.cancel", words)
                .quiet()
                .on_click(cx.listener(|v, _, window, cx| v.close(window, cx)))
        };
        let go = |id: &'static str, words: &'static str, step: Step| {
            button(id, words)
                .main()
                .on_click(cx.listener(move |v, _, window, cx| v.request(step, true, window, cx)))
        };
        if let Some((step, error)) = &self.error {
            // The branch may have moved since it was looked at.
            let step = match step {
                Step::Accept => Step::Accept,
                Step::Preview | Step::Start => Step::Preview,
            };
            let buttons = acts()
                .child(go("council.fix.retry", "Retry", step))
                .child(close("Close"));
            let why = note("council.fix.error", error.clone(), Tone::Bad);
            return Some(form.child(why).child(buttons).into_any_element());
        }
        let pv = self.preview.as_ref()?;
        if !pv.trust.trusted {
            let buttons = acts().children(self.untrusted(cx)).child(close("Cancel"));
            return Some(
                form.child(untrusted_note())
                    .child(buttons)
                    .into_any_element(),
            );
        }
        let branch = &pv.subject.branch;
        let lands = match pv.subject.remote {
            true => format!("It works on a branch of its own, kept for you to push to {branch}."),
            false => {
                format!("It works on a branch of its own and reaches {branch} once you take it.")
            }
        };
        let form = form.child(tiny(lands).dim().wraps());
        let form = match pv.accepted {
            true => form.child(
                acts()
                    .child(go("council.fix.start", "Start", Step::Start))
                    .children((!self.edits).then(|| {
                        button("council.fix.edit", "Change what it is told")
                            .on_click(cx.listener(|v, _, window, cx| v.edit(window, cx)))
                    }))
                    .child(close("Cancel")),
            ),
            false => form
                .child(small("It brings agent settings you have not accepted:").tone(Tone::Waits))
                .children(pv.items.iter().map(|i| tiny(i.clone()).dim().wraps()))
                .child(
                    acts()
                        .child(go(
                            "council.fix.accept",
                            "Accept these settings",
                            Step::Accept,
                        ))
                        .child(close("Cancel")),
                ),
        };
        Some(form.into_any_element())
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pending.is_none() {
            self.close(window, cx);
            cx.stop_propagation();
        }
    }

    /// No Fix is kept: the form, how the last one failed, or why none can run.
    fn unmade(
        &self,
        s: &State,
        task: Option<&kernel::council::Task>,
        phase: Option<&Phase>,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let failed = match phase {
            Some(Phase::Failed(e)) if self.idle() => Some(note(
                "council.fix.state",
                format!("The Fix failed: {e}"),
                Tone::Bad,
            )),
            _ => None,
        };
        let next = match phase {
            _ if !self.idle() => self.form(cx),
            Some(Phase::Making | Phase::Working) => Some(
                dot(Tone::Runs, "Making its worktree")
                    .worded()
                    .into_any_element(),
            ),
            _ if !s.found(&self.finding).is_some_and(record::verified) => None,
            _ => match task.and_then(|k| k.unread.clone()) {
                Some(why) => Some(note("council.fix.unread", why, Tone::Waits)),
                None if task.is_some_and(|k| k.trusted) => None,
                None => self.offers(cx),
            },
        };
        failed.into_iter().chain(next).collect()
    }

    fn stands(
        &self,
        phase: Option<&Phase>,
        state: Option<&FixState>,
        council: Option<&Entity<live::Council>>,
        cx: &App,
    ) -> Stands {
        let check = state.and_then(|s| s.check.as_ref());
        let failed = council.and_then(|p| match &p.read(cx).phase {
            live::Phase::Failed(e) => Some(e.clone()),
            _ => None,
        });
        let paused = council.is_some_and(|p| super::super::finding::paused(p.read(cx)));
        let going =
            check.is_some_and(|c| c.passed.is_none() && failed.is_none() && council.is_some());
        let checking = going || matches!(phase, Some(Phase::Checking));
        let passed = check.is_some_and(|c| c.passed == Some(true));
        let found = || {
            let runs = &self.rounds.read(cx).value.as_ref()?.runs;
            let run = runs
                .iter()
                .find(|r| Some((&r.task, &r.round)) == check.map(|c| (&c.task, &c.run)))?;
            Some(run.findings.len())
        };
        let (words, tone) = match (phase, check) {
            (Some(Phase::Working), _) => ("working".to_string(), Tone::Runs),
            (Some(Phase::Making), _) => ("making its worktree".into(), Tone::Runs),
            (Some(Phase::Failed(e)), _) => (e.clone(), Tone::Bad),
            _ if checking && paused => ("re-check paused".into(), Tone::Waits),
            _ if checking => ("re-check running…".into(), Tone::Runs),
            _ if let Some(e) = &failed => (format!("the re-check could not start: {e}"), Tone::Bad),
            _ if passed => ("re-check passed: fix ready".into(), Tone::Good),
            (_, Some(c)) if c.passed == Some(false) => match found().unwrap_or(0) {
                0 => ("the re-check did not pass".into(), Tone::Bad),
                n => {
                    let found = count(n, "finding", "findings");
                    (format!("re-check failed: {found}"), Tone::Bad)
                }
            },
            (_, Some(c)) if c.recorded => ("the re-check was interrupted".into(), Tone::Waits),
            (_, Some(_)) => ("the re-check did not start".into(), Tone::Waits),
            (Some(Phase::Ended(why)), None) => (why.clone(), Tone::Dim),
            _ if state.is_none_or(|s| s.commits.is_empty()) => ("no commits".into(), Tone::Dim),
            _ => ("not re-checked".into(), Tone::Dim),
        };
        Stands {
            words,
            tone,
            checking,
            passed,
        }
    }

    /// The branch, how it stands, its commits, uncommitted work and the hooks it changed.
    fn made(
        &self,
        fix: &Fixing,
        stands: &Stands,
        phase: Option<&Phase>,
        state: Option<&FixState>,
    ) -> Vec<AnyElement> {
        let merged = if fix.merged { " · merged" } else { "" };
        let label = format!("Fix on {}: {}{merged}", fix.branch, stands.words);
        let words = format!("Fix: {}{merged}", stands.words);
        let head = column()
            .id("council.fix.state")
            .test_support()
            .aria_label(label)
            .gap_0()
            .child(dot(stands.tone, words).worded())
            .child(
                div()
                    .pl(space::LG + space::XS)
                    .min_w_0()
                    .child(tiny(fix.branch.clone()).faint()),
            );
        let busy = matches!(phase, Some(Phase::Making | Phase::Working));
        let dirty = state.filter(|s| !busy && s.dirty > 0).map(|s| {
            let files = count(s.dirty, "file not committed", "files not committed");
            note(
                "council.fix.dirty",
                format!("{files} in the Fix worktree — Throw away deletes them."),
                Tone::Waits,
            )
        });
        let commits = state.map_or(&[][..], |s| &s.commits[..]);
        let commits = commits.iter().enumerate().map(|(i, [sha, _, subject])| {
            let short = kit::fmt::short_sha(sha, 8).to_owned();
            let (repo, sha) = (self.repo.clone(), sha.clone());
            list_row(("council.fix.commit", i), subject.clone())
                .says(format!("{short} {subject}"))
                .leading(Icon::Changes.size(kit::tokens::ICON_SMALL))
                .aside(short)
                .on_click(move |_, window, cx| {
                    crate::history::open_commit(&repo, &sha, window, cx);
                })
        });
        let hooks = state.map(|s| &s.hooks).filter(|h| !h.is_empty());
        let hooks = hooks.map(|hooks| {
            column()
                .gap(space::XS)
                .child(note(
                    "council.fix.hooks",
                    "It changes hook files, which taking it does not run:",
                    Tone::Waits,
                ))
                .child(kit::code::lines(
                    "council.fix.hooks.diff",
                    Language::of_path("hooks.diff"),
                    hooks.clone(),
                ))
        });
        let commits = column().gap_0().children(commits);
        let parts = [head.into_any_element(), commits.into_any_element()];
        parts
            .into_iter()
            .chain(dirty)
            .chain(hooks.map(IntoElement::into_any_element))
            .collect()
    }

    /// Take it, open or run the re-check, and Throw away.
    fn choices(
        &self,
        fix: &Fixing,
        s: &State,
        phase: Option<&Phase>,
        state: Option<&FixState>,
        stands: &Stands,
        cx: &Context<Self>,
    ) -> AnyElement {
        let check = state.and_then(|s| s.check.as_ref());
        let head = state.and_then(|s| s.commits.first()).map(|c| c[0].clone());
        let busy = matches!(phase, Some(Phase::Making | Phase::Working));
        let subject = s.started.as_ref().map(|s| &s.subject);
        let subject = subject.filter(|_| !busy && !stands.checking && head.is_some());
        let branch = &fix.branch;
        let merge = |force: bool| FixAction::Merge {
            branch: branch.clone(),
            head: head.clone().unwrap_or_default(),
            force,
        };
        let does = |b: Button, act: FixAction| {
            b.on_click(cx.listener(move |v, _, _, cx| v.act(act.clone(), cx)))
        };
        let local = subject.is_some_and(|s| !s.remote) && !fix.merged;
        let settled = !stands.checking && !stands.passed && !fix.merged;
        let take =
            (local && stands.passed).then(|| does(take_it("council.fix.merge"), merge(false)));
        let open = check.map(|c| Doc::Council {
            repo: self.repo.clone(),
            task: c.task.clone(),
            round: c.run.clone(),
        });
        let live =
            check.and_then(|c| live::find_in(self.scope.id(), cx, &self.repo, &c.task, &c.run));
        let go = live.as_ref().and_then(|p| {
            let c = p.read(cx);
            (super::super::finding::paused(c) && c.offline.is_none())
                .then(|| super::super::live::go_on("council.fix.resume", p, cx).main())
        });
        let open = open.filter(|_| check.is_some_and(|c| c.recorded) || live.is_some());
        let scope = self.scope.id().clone();
        let open = open.map(|doc| {
            button("council.fix.open", "See the re-check")
                .quiet()
                .on_click(move |_, _, cx| {
                    if Workspace::get(cx).scope().id() == &scope {
                        Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx));
                    }
                })
        });
        let again = (subject.is_some() && settled).then(|| {
            let words = if check.is_some() {
                "Re-check again"
            } else {
                "Re-check"
            };
            let act = FixAction::Recheck {
                branch: branch.clone(),
            };
            does(button("council.fix.recheck", words), act)
        });
        let sure = |act: FixAction| {
            let this = cx.weak_entity();
            move |_: &mut Window, cx: &mut App| {
                _ = this.update(cx, |v, cx| v.act(act.clone(), cx));
            }
        };
        let force = (local && settled && check.is_some()).then(|| {
            let says = "Its re-check did not pass.".into();
            asks_first(
                "council.fix.force",
                "Take it anyway",
                ["Take this fix anyway?".into(), says],
                sure(merge(true)),
            )
        });
        let away = (!stands.checking).then(|| {
            let discard = FixAction::Discard {
                branch: branch.clone(),
            };
            throw_away("council.fix.discard", branch, sure(discard))
        });
        let kept = subject.filter(|s| s.remote).map(|_| {
            div()
                .id("council.fix.kept")
                .test_support()
                .child(tiny(KEPT).dim().wraps())
        });
        column()
            .gap(space::SM)
            .children(kept)
            .child(
                acts()
                    .children(go)
                    .children(take)
                    .children(again)
                    .children(open)
                    .children(force)
                    .children(away),
            )
            .into_any_element()
    }
}

fn untrusted_note() -> AnyElement {
    note(
        "council.fix.untrusted",
        "Agents may not work on its branch, so none may fix it.",
        Tone::Waits,
    )
}

impl Render for FixCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let live_fix = fixes::find_in(self.scope.id(), &self.ids().into(), cx);
        if let Some(f) = &live_fix
            && self.watched.as_ref().is_none_or(|w| w.0 != *f)
        {
            self.watched = Some((f.clone(), cx.observe(f, |_, _, cx| cx.notify())));
        }
        let card = column()
            .id("council.fix.card")
            .test_support()
            .min_w_0()
            .gap(space::SM);
        let Some(s) = self.record(cx) else {
            return card;
        };
        let phase = live_fix.as_ref().map(|f| f.read(cx).phase.clone());
        let rounds = self.rounds.read(cx).value.as_ref();
        let task = rounds.and_then(|r| r.tasks.get(&self.task));
        let Some(fix) = s.fixes.get(&self.finding).filter(|f| !f.discarded) else {
            return card.children(self.unmade(&s, task, phase.as_ref(), cx));
        };
        let state = task.and_then(|k| k.fixing.get(&(self.round.clone(), self.finding.clone())));
        let check = state.and_then(|s| s.check.as_ref());
        let council =
            check.and_then(|c| live::find_in(self.scope.id(), cx, &self.repo, &c.task, &c.run));
        let stands = self.stands(phase.as_ref(), state, council.as_ref(), cx);
        card.children(self.made(fix, &stands, phase.as_ref(), state))
            .child(self.choices(fix, &s, phase.as_ref(), state, &stands, cx))
    }
}
