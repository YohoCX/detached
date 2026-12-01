use detached_core::processes::gate::Status;
use detached_core::sessions::ComparisonBase;
use detached_core::sessions::acceptance::{Action, Merge, Outcome, Row, Selection};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, ClipboardItem, Context, Div, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use kernel::workset::acceptance::{self, Draft, Run};
use kernel::workspace::Workspace;

use crate::ui::key_hints::HintClick;
use crate::ui::{self, Signal, space, text, theme};
use crate::{keymap, sessions};

pub(super) struct Review {
    selected: Option<String>,
    current: Option<Current>,
    confirm: Option<(Action, Vec<Selection>)>,
    _workspace: Subscription,
}

struct Current {
    scope: Scope,
    id: String,
    rows: Interest<Vec<Row>>,
    run: Entity<Run>,
    _run: Subscription,
}

impl Review {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            selected: None,
            current: None,
            confirm: None,
            _workspace: cx.observe(&Workspace::global(cx), |_, _, cx| cx.notify()),
        }
    }

    pub fn select(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        self.selected = id;
        self.current = None;
        self.confirm = None;
        cx.notify();
    }

    pub fn active(&self) -> bool {
        self.current.is_some()
    }

    pub fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        let sets: Vec<_> = Workspace::get(cx)
            .sessions()
            .iter()
            .filter(|s| s.listed() && !s.members.is_empty())
            .collect();
        if let Some(i) = sets
            .iter()
            .position(|s| Some(&s.id) == self.selected.as_ref())
        {
            let next = (i as isize + delta).rem_euclid(sets.len() as isize) as usize;
            self.select(Some(sets[next].id.clone()), cx);
        }
    }

    pub fn merge(&mut self, cx: &mut Context<Self>) {
        self.request(Action::Merge, cx);
    }

    fn request(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(current) = &self.current else { return };
        if self.confirm.is_some() || current.run.read(cx).running {
            return;
        }
        let Some(rows) = current.rows.loaded(cx).and_then(|r| r.value.as_deref()) else {
            return;
        };
        let rows: Vec<_> = rows
            .iter()
            .filter(|r| match action {
                Action::Merge => r.can_merge(),
                Action::Publish { .. } => r.can_publish(),
                Action::Check => false,
            })
            .filter_map(Row::selection)
            .collect();
        if rows.is_empty() {
            return;
        }
        if rows.len() == 1 && action == Action::Merge {
            Self::start(current, rows, action, cx);
        } else {
            self.confirm = Some((action, rows));
            cx.notify();
        }
    }

    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if let (Some(current), Some((action, rows))) = (&self.current, self.confirm.take()) {
            Self::start(current, rows, action, cx);
        }
        cx.notify();
    }

    fn start(current: &Current, rows: Vec<Selection>, action: Action, cx: &mut App) {
        let scope = Workspace::get(cx).scope();
        if scope.id() != current.scope.id() || !scope.is_connected() {
            return;
        }
        let done = scope.accept_session(cx, current.id.clone(), rows, action);
        cx.spawn(async move |cx| {
            if let Err(error) = done.await {
                cx.update(|cx| {
                    kernel::activity::Activity::global(cx)
                        .update(cx, |a, cx| a.say(error.to_string(), true, cx));
                });
            }
        })
        .detach();
    }

    fn details(&self, name: &str, cx: &mut Context<Self>) -> Div {
        let Some(current) = &self.current else {
            return div().child("No sessions to review.");
        };
        let run = current.run.read(cx);
        let running = run.running;
        let online = Workspace::get(cx).scope().is_connected();
        let loaded = current.rows.loaded(cx);
        let Some(rows) = loaded.and_then(|r| r.value.as_deref()) else {
            let message = loaded.and_then(|r| r.error.as_ref()).map_or_else(
                || "Loading repository acceptance…".to_owned(),
                ToString::to_string,
            );
            return div().child(message);
        };
        let t = theme(cx);
        let merge = rows.iter().filter(|r| r.can_merge()).count();
        let publish = rows.iter().filter(|r| r.can_publish()).count();
        let sid = current.id.clone();
        let actions = if let Some((action, rows)) = &self.confirm {
            let verb = if *action == Action::Merge {
                "Merge"
            } else {
                "Push and open MRs for"
            };
            let names = rows
                .iter()
                .map(|r| {
                    let name = Workspace::get(cx).name_of(&r.repo);
                    let target = r.target.as_deref().unwrap_or_default();
                    format!("{name} ({} → {target})", r.commit.branch)
                })
                .collect::<Vec<_>>()
                .join(", ");
            let chord = keymap::chord_for("review.confirm", cx);
            div()
                .id("review.confirmation")
                .test_support()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(space::SM)
                .child(format!("{verb} {names}?"))
                .child(
                    ui::primary_button("review.confirm", "Confirm", cx)
                        .test_support()
                        .when(!chord.is_empty(), |b| b.child(ui::kbd(chord, cx)))
                        .when(online, |b| {
                            b.on_hint_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                        }),
                )
                .child(
                    ui::quiet_button("review.cancel", "Cancel", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            this.confirm = None;
                            cx.notify();
                        })),
                )
                .into_any_element()
        } else {
            let chord = keymap::chord_for("review.merge", cx);
            let title = name.to_string();
            div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap(space::SM)
                .child(
                    ui::quiet_button("review.open", "Open Changes", cx)
                        .test_support()
                        .on_hint_click(move |_, w, cx| sessions::open_review(&sid, w, cx)),
                )
                .child(
                    ui::quiet_button("review.refresh", "Refresh", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            if let Some(current) = &this.current {
                                current.rows.refresh(cx);
                            }
                        })),
                )
                .when(online && !running && publish > 0, |d| {
                    d.child(
                        ui::button("review.publish", format!("Push & MR set ({publish})…"), cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |this, _, _, cx| {
                                this.request(
                                    Action::Publish {
                                        title: title.clone(),
                                    },
                                    cx,
                                );
                            })),
                    )
                })
                .when(online && !running && merge > 0, |d| {
                    d.child(
                        ui::primary_button("review.merge", format!("Accept & merge ({merge})"), cx)
                            .test_support()
                            .when(!chord.is_empty(), |b| b.child(ui::kbd(chord, cx)))
                            .on_hint_click(cx.listener(|this, _, _, cx| this.merge(cx))),
                    )
                })
                .when(running, |d| d.child("Working…"))
                .into_any_element()
        };

        let rows = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let base = match &row.base {
                    ComparisonBase::Selected {
                        reference,
                        sha: Ok(sha),
                    } => format!("{reference} @ {}", short(sha)),
                    ComparisonBase::Selected { sha: Err(e), .. }
                    | ComparisonBase::Unavailable(e) => e.clone(),
                };
                let commit = match &row.commit {
                    Ok(c) => {
                        let mut label = format!("{} @ {}", c.branch, short(&c.sha));
                        if let Ok(ahead) = c.ahead {
                            label.push_str(&format!(" · ↑{ahead}"));
                        }
                        label
                    }
                    Err(e) => e.clone(),
                };
                let (gate, signal) = match &row.gate {
                    Ok(Status::Unconfigured) => ("No check configured", Signal::Neutral),
                    Ok(Status::Needed) => ("Check required", Signal::Wait),
                    Ok(Status::Passed) => ("Passed", Signal::Ready),
                    Ok(Status::Failed(_)) => ("Failed", Signal::Fail),
                    Err(e) if row.commit.is_ok() => (e.as_str(), Signal::Fail),
                    Err(_) => ("Unavailable", Signal::Neutral),
                };
                let result = match &row.merge {
                    Ok(Merge::NoCommits) => "No commits ahead".into(),
                    Ok(Merge::AlreadyMerged) => "Already merged".into(),
                    Ok(Merge::FastForward { .. }) => format!(
                        "Fast-forward to {}",
                        row.target.as_deref().unwrap_or_default()
                    ),
                    Err(e) if row.commit.is_ok() => e.clone(),
                    Err(_) => "Unavailable".into(),
                };
                let note = match &row.gate {
                    Ok(Status::Failed(e)) => Some(e.as_str()),
                    _ => None,
                };
                let results = run.results.iter().filter(|(saved, _, outcome)| {
                    saved.checkout == row.checkout
                        && (matches!(outcome, Outcome::Failed(_))
                            || row.commit.as_ref().is_ok_and(|c| c.sha == saved.commit.sha))
                });
                div()
                    .id(("review.repo", i))
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .p(space::MD)
                    .rounded(ui::radius::ITEM)
                    .bg(t.input)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Workspace::get(cx).name_of(&row.repo).to_owned()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(space::XL)
                            .child(field("Base", ("review.base", i), base, None, cx))
                            .child(field("Commit", ("review.commit", i), commit, None, cx))
                            .child(field(
                                "Gate",
                                ("review.gate", i),
                                gate.to_owned(),
                                Some(signal),
                                cx,
                            ))
                            .child(field("Merge", ("review.result", i), result, None, cx)),
                    )
                    .when_some(note.filter(|s| !s.is_empty()), |d, note| {
                        d.child(div().text_size(text::small()).child(note.to_owned()))
                    })
                    .children(draft_controls(current, row, i, cx))
                    .when_some(
                        (online && !running && self.confirm.is_none() && row.can_check())
                            .then(|| row.selection())
                            .flatten(),
                        |d, selection| {
                            d.child(
                                div().child(
                                    ui::quiet_button(("review.check", i), "Run check", cx)
                                        .test_support()
                                        .on_hint_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(current) = &this.current {
                                                Self::start(
                                                    current,
                                                    vec![selection.clone()],
                                                    Action::Check,
                                                    cx,
                                                );
                                            }
                                        })),
                                ),
                            )
                        },
                    )
                    .children(results.filter_map(|(_, _, outcome)| {
                        let (message, signal) = match outcome {
                            Outcome::Merged => return None,
                            Outcome::Checked { passed, summary } => {
                                if !matches!(row.gate, Ok(Status::Needed)) {
                                    return None;
                                }
                                if *passed {
                                    (
                                        "Check passed, but the checkout or definition changed."
                                            .into(),
                                        Signal::Wait,
                                    )
                                } else {
                                    (format!("Check failed · {summary}"), Signal::Fail)
                                }
                            }
                            Outcome::Published(Ok(mr)) => {
                                let url = mr.web_url.clone();
                                let symbol = match mr.provider {
                                    detached_core::types::Provider::Github
                                    | detached_core::types::Provider::GithubEnterprise => "#",
                                    _ => "!",
                                };
                                return Some(
                                    div().child(
                                        ui::quiet_button(
                                            ("review.mr", i),
                                            format!("Open {symbol}{}", mr.number),
                                            cx,
                                        )
                                        .test_support()
                                        .on_hint_click(move |_, _, cx| cx.open_url(&url)),
                                    ),
                                );
                            }
                            Outcome::Published(Err(e)) => {
                                (format!("Pushed · MR failed · {e}"), Signal::Fail)
                            }
                            Outcome::Failed(e) => (e.clone(), Signal::Fail),
                        };
                        Some(
                            div()
                                .flex()
                                .items_center()
                                .gap(space::SM)
                                .text_size(text::small())
                                .child(ui::signal_dot(signal, cx))
                                .child(message),
                        )
                    }))
            })
            .collect::<Vec<_>>();

        div()
            .flex()
            .flex_col()
            .gap(space::LG)
            .min_w_0()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name.to_owned()),
            )
            .child(actions)
            .children(rows)
    }
}

fn draft_controls(current: &Current, row: &Row, i: usize, cx: &App) -> Option<Div> {
    let run = current.run.read(cx);
    let scope = Workspace::get(cx).scope();
    let online = scope.id() == current.scope.id() && scope.is_connected();
    let mut controls = div().flex().flex_col().gap(space::SM);
    let mut actions = div().flex().gap(space::SM);
    let staged = row.staged.as_ref().ok().and_then(Option::as_ref);
    if let Some(draft) = run.drafts.get(&row.checkout) {
        match draft {
            Draft::Running(op) => {
                let (id, checkout, op) = (current.id.clone(), row.checkout.clone(), *op);
                let scope = scope.clone();
                return Some(
                    controls.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .child("Drafting commit message…")
                            .when(online, |row| {
                                row.child(
                                    ui::quiet_button(
                                        ("review.draft.cancel", i),
                                        "Cancel draft",
                                        cx,
                                    )
                                    .test_support()
                                    .on_hint_click(
                                        move |_, _, cx| {
                                            let done = scope.cancel_commit_draft(
                                                cx,
                                                id.clone(),
                                                checkout.clone(),
                                                op,
                                            );
                                            report_draft(done, cx);
                                        },
                                    ),
                                )
                            }),
                    ),
                );
            }
            Draft::Ready(message) => {
                let stale = message.stale || staged != Some(&message.staged);
                controls = controls.child(field(
                    "Commit message draft",
                    ("review.draft.text", i),
                    message.text.clone(),
                    None,
                    cx,
                ));
                if stale {
                    let label = "Stale · HEAD or staged changes moved";
                    controls = controls.child(
                        div()
                            .id(("review.draft.stale", i))
                            .test_support()
                            .aria_label(label)
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .child(ui::signal_dot(Signal::Wait, cx))
                            .child(label),
                    );
                } else if online {
                    let text = message.text.clone();
                    actions = actions.child(
                        ui::quiet_button(("review.draft.copy", i), "Copy message", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                            }),
                    );
                }
            }
        }
    } else if staged.is_none() {
        return row.staged.as_ref().err().map(|error| {
            field(
                "Commit message draft",
                ("review.draft.error", i),
                error.clone(),
                Some(Signal::Fail),
                cx,
            )
        });
    }
    if online && let (Some(staged), Some(selection)) = (staged.cloned(), row.selection()) {
        let id = current.id.clone();
        let scope = scope.clone();
        actions = actions.child(
            ui::quiet_button(("review.draft", i), "Draft commit message with AI", cx)
                .test_support()
                .on_hint_click(move |_, _, cx| {
                    let done = scope.draft_commit_message(
                        cx,
                        id.clone(),
                        selection.clone(),
                        staged.clone(),
                    );
                    report_draft(done, cx);
                }),
        );
    }
    Some(controls.child(actions))
}

fn report_draft(done: gpui_kit::Task<detached_core::error::Result<()>>, cx: &App) {
    cx.spawn(async move |cx| {
        if let Err(error) = done.await {
            cx.update(|cx| crate::chat::say(format!("Draft commit message: {error}"), cx));
        }
    })
    .detach();
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn field(
    label: &'static str,
    id: (&'static str, usize),
    value: String,
    signal: Option<Signal>,
    cx: &App,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(space::XXS)
        .child(
            div()
                .text_size(text::label())
                .text_color(theme(cx).muted)
                .child(label),
        )
        .child(
            div()
                .id(id)
                .test_support()
                .aria_label(value.clone())
                .flex()
                .items_center()
                .gap(space::SM)
                .when_some(signal, |d, signal| d.child(ui::signal_dot(signal, cx)))
                .child(value),
        )
}

impl Render for Review {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let sets: Vec<_> = w
            .sessions()
            .iter()
            .filter(|s| s.listed() && !s.members.is_empty())
            .collect();
        let selected = sets
            .iter()
            .find(|s| Some(&s.id) == self.selected.as_ref())
            .or_else(|| sets.first())
            .map(|s| (**s).clone());
        let queue: Vec<_> = sets
            .into_iter()
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect();
        if let Some(set) = &selected {
            let resource = acceptance::preview(cx, scope.clone(), set);
            if self
                .current
                .as_ref()
                .is_none_or(|c| c.rows.resource() != &resource)
            {
                self.confirm = None;
                let run = acceptance::run(cx, scope.id(), &set.id);
                self.current = Some(Current {
                    scope,
                    id: set.id.clone(),
                    rows: Interest::view(resource, cx),
                    _run: cx.observe(&run, |_, _, cx| cx.notify()),
                    run,
                });
            }
            self.selected = Some(set.id.clone());
        } else {
            self.current = None;
            self.confirm = None;
        }
        let name = selected.as_ref().map_or("", |s| s.name.as_str());
        let t = theme(cx);
        let queue = queue
            .into_iter()
            .enumerate()
            .map(|(i, (id, name))| {
                let selected = self.selected.as_ref() == Some(&id);
                let name = SharedString::from(name);
                ui::quiet_button(("review.session", i), name.clone(), cx)
                    .test_support()
                    .aria_label(name)
                    .aria_selected(selected)
                    .when(selected, |b| b.bg(t.selected).text_color(t.fg))
                    .on_hint_click(
                        cx.listener(move |this, _, _, cx| this.select(Some(id.clone()), cx)),
                    )
            })
            .collect::<Vec<_>>();
        div()
            .id("review.page")
            .test_support()
            .aria_label("Review")
            .size_full()
            .overflow_y_scroll()
            .p(space::XL)
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(text::body())
                    .child("Review"),
            )
            .child(div().flex().flex_wrap().gap(space::SM).children(queue))
            .child(self.details(name, cx))
    }
}
