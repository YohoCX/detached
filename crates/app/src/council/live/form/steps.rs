//! The parts of Council's start form.

use detached_core::council::marks::Branch;
use detached_core::council::run::Preview;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div,
};
use kit::Tone;
use kit::basis::{column, row, small, tiny};
use kit::controls::{Button, button, field, select, tip};
use kit::patterns::choice;
use kit::tokens::space;

use super::super::{current_route, start};
use super::{Form, SUBJECTS};
use crate::repos::{RepoScope, branch_button, repo_menu};
use crate::{settings, window};

pub(super) fn step(id: &'static str, name: &'static str) -> impl ParentElement + IntoElement {
    column()
        .id(id)
        .test_support()
        .min_w_0()
        .gap(space::SM)
        .child(small(name).strong())
}

impl Form {
    /// The subject, and what it is of.
    pub(super) fn subject(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let form = cx.entity();
        let repo = repo_menu(
            "council.form.repo",
            &RepoScope::Pinned(self.repo.clone()),
            false,
            move |next, _, cx| {
                if let RepoScope::Pinned(repo) = next {
                    form.update(cx, |f, cx| f.switch_repo(repo, cx));
                }
            },
            cx,
        );
        let form = cx.entity();
        let kinds = select(
            "council.form.subject",
            "What to review",
            SUBJECTS.map(|(name, _)| name),
        )
        .picked(self.kind)
        .on_pick(move |kind, _, cx| {
            form.update(cx, |f, cx| {
                f.kind = kind;
                f.preview = None;
                f.go(SUBJECTS[kind].1[0].0, cx);
            });
        });
        let pick = |id, name: &str, base, cx: &mut Context<Self>| {
            branch_button(id, name)
                .on_click(cx.listener(move |f, _, window, cx| f.choose_branch(base, window, cx)))
        };
        let branch = (self.kind != 1).then(|| pick("council.form.branch", &self.branch, false, cx));
        let base = (self.kind == 0).then(|| {
            let base = self.against(cx).unwrap_or_else(|| "The main branch".into());
            row()
                .flex_none()
                .max_w_1_2()
                .child(small("→").faint())
                .child(pick("council.form.base", &base, true, cx).tip("Compare with"))
        });
        let item = (self.kind != 0).then(|| {
            let name = match self.kind {
                1 => "MR number",
                2 => "Issue number",
                3 => "Document's path",
                _ => "Your question",
            };
            div().id("council.form.item").test_support().child(field(
                "council.form.item.text",
                &self.item,
                name,
            ))
        });
        step("council.form.step.1", "What to review")
            .child(row().min_w_0().child(kinds).children(repo))
            .child(row().min_w_0().children(branch).children(base))
            .children(item)
    }

    /// The modes of the subject, each with what it does.
    pub(super) fn modes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let all = SUBJECTS[self.kind].1.iter().enumerate();
        let all = all.map(|(i, &(mode, title, about))| {
            choice(i, title)
                .note(about)
                .picked(mode == self.mode)
                .on_click(cx.listener(move |f, _, _, cx| f.go(mode, cx)))
        });
        let all = column()
            .id("council.form.mode")
            .min_w_0()
            .gap(space::XS / 2.)
            .children(all);
        step("council.form.step.2", "How").child(all)
    }

    /// The trust of the subject, and what to do about it.
    pub(super) fn access(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let step = step("council.form.step.4", "What it may do");
        let p = match &self.preview {
            None => return step.child(small("Checking…").faint()),
            Some(Err(e)) => {
                return step.child(
                    div()
                        .id("council.form.error")
                        .test_support()
                        .aria_label(e.clone())
                        .child(small(e.clone()).tone(Tone::Bad).wraps()),
                );
            }
            Some(Ok(p)) => p,
        };
        let why = &p.trust.why;
        let (how, tone) = match p.trust.trusted {
            true => (
                format!(
                    "Agents may work here ({why}): in copies of their own, and they may run commands"
                ),
                Tone::Ink,
            ),
            false => (
                format!("Agents may not work here ({why}): they only read"),
                Tone::Waits,
            ),
        };
        let theirs: Vec<_> = p.authors.iter().filter(|a| !a.2).collect();
        let authors = (!theirs.is_empty()).then(|| {
            let commits = kit::fmt::count(p.authors.len(), "commit", "commits");
            tiny(format!(
                "{} of {commits} not by you. A name on a commit can be forged.",
                theirs.len()
            ))
        });
        let theirs = theirs.into_iter().take(5);
        step.child(
            div()
                .id("council.form.trust")
                .test_support()
                .aria_label(how.clone())
                .child(small(how).tone(tone).wraps()),
        )
        .children(authors.map(|words| words.dim().wraps()))
        .children(theirs.map(|(sha, who, _)| tiny(format!("{sha} {who}")).faint()))
        .children(self.trust_actions(p, cx))
    }

    fn trust_actions(&self, p: &Preview, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        if !p.items.is_empty() && !p.accepted {
            let asks = small("It brings agent settings you have not accepted:").tone(Tone::Waits);
            out.push(asks.into_any_element());
            let items = p.items.iter().map(|i| tiny(i.clone()).dim().wraps());
            out.extend(items.map(IntoElement::into_any_element));
        }
        let accept = (p.trust.trusted && !p.items.is_empty() && !p.accepted).then(|| {
            let shown = p.clone();
            button("council.form.accept", "Accept these settings").on_click(cx.listener(
                move |f, _, _, cx| {
                    let t = current_route(&f.scope, cx).accept_council(cx, shown.clone());
                    f.after(t, cx);
                },
            ))
        });
        let mark = (!p.trust.trusted && !p.subject.remote && !self.untrusted).then(|| {
            let mark = Branch {
                repo: p.subject.repo.clone(),
                branch: p.subject.branch.clone(),
                head: p.subject.head_sha.clone(),
                ..Default::default()
            };
            button("council.form.mark", "Let agents work on this branch").on_click(cx.listener(
                move |f, _, _, cx| {
                    let t = current_route(&f.scope, cx).mark_council_branch(cx, mark.clone());
                    f.after(t, cx);
                },
            ))
        });
        let theirs = !p.trust.trusted && p.subject.remote && !self.untrusted;
        let allow = theirs.then(|| {
            let repo = p.subject.repo.clone();
            let here = settings::let_agents_work("council.form.allow", &repo, |_| (), cx);
            here.unwrap_or_else(|| {
                button("council.form.settings", "Change in Settings").on_click(move |_, _, cx| {
                    settings::open_repositories(cx, Some(repo.clone()));
                })
            })
        });
        let only = (p.trust.trusted || self.untrusted).then(|| {
            let label = match self.untrusted {
                true => "Read-only for this run",
                false => "Run it read-only",
            };
            button("council.form.untrusted", label)
                .quiet()
                .toggles(self.untrusted)
                .on_click(cx.listener(|f, _, _, cx| {
                    f.untrusted = !f.untrusted;
                    f.check(cx);
                }))
        });
        let acts = row()
            .flex_wrap()
            .gap(space::XS)
            .children(accept)
            .children(mark)
            .children(allow)
            .children(only);
        out.push(acts.into_any_element());
        out
    }

    pub(super) fn estimated(&self, cx: &App) -> impl IntoElement + use<> {
        let words = match self.estimate(cx) {
            Some(e) => format!("About {} tokens, from earlier runs", kit::fmt::tokens(e)),
            None => "No estimate before the first run of this kind".into(),
        };
        div()
            .id("council.form.estimate")
            .test_support()
            .tooltip(tip(words.clone()))
            .flex_1()
            .min_w_0()
            .child(tiny(words).dim())
    }

    pub(super) fn starts(&self, cx: &mut Context<Self>) -> Button {
        let why = match &self.preview {
            None => Some("Checking…".into()),
            Some(Err(e)) => Some(e.clone()),
            Some(Ok(p)) if p.fault.is_some() => p.fault.clone(),
            Some(Ok(p)) if p.trust.trusted && !p.accepted && !p.items.is_empty() => {
                Some("Accept its agent settings first".into())
            }
            Some(Ok(_)) if !self.checked => Some("Checking…".into()),
            Some(Ok(_)) => self.budget_of(cx).err(),
        };
        button("council.form.start", "Start")
            .main()
            .busy(self.busy)
            .grey(why)
            .on_click(cx.listener(Self::launch))
    }

    fn launch(&mut self, _: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (mut s, None) = self.start(cx) else {
            return;
        };
        if let Some(Ok(p)) = &self.preview {
            s.head = Some(p.subject.head_sha.clone());
        }
        let started = start(&self.scope, s, cx);
        self.busy = true;
        let handle = window.window_handle();
        kernel::spawn_entity(cx, async move |this, cx| {
            let run = match started.await {
                Ok(run) => run,
                Err(e) => {
                    return crate::tell(&this, cx, e.to_string(), |f, why, cx| {
                        (f.busy, f.preview) = (false, Some(Err(why.to_owned())));
                        cx.notify();
                        window::in_sight(cx.entity_id(), cx)
                    });
                }
            };
            _ = this.update(cx, |f, cx| {
                f.busy = false;
                f.follow(run, cx);
            });
            _ = handle.update(cx, |_, window, cx| {
                window::sink_it(this.entity_id(), window, cx)
            });
        })
        .detach();
        cx.notify();
    }
}
