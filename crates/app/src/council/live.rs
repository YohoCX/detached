//! Live runs: the start form in the Council app, a run's header, participants and kept branches in
//! its tab, and a line per run in the status bar.

use std::time::Duration;

use detached_core::adapters::{CLAUDE, CODEX};
use detached_core::council::mode::Stage;
use detached_core::council::record::State;
use detached_core::council::run::{Over, Preview, Start};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{CouncilAction, CouncilRef, Scope};
use kernel::council::Rounds;
use kernel::council::live::{self, Council, Phase, Status};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use ui::key_hints::HintClick;
use ui::theme::{GAP, text};
use ui::{self, Edge, space, theme};

/// A mode: its id, its name and what it does.
type ModeRow = (&'static str, &'static str, &'static str);

/// What a run can be over, and the modes each takes, the first the default.
const SUBJECTS: [(&str, &[ModeRow]); 5] = [
    ("Branch", &[REVIEW, GATE]),
    ("MR", &[TRIAGE, REVIEW, GATE]),
    ("Issue", &[TRIAGE]),
    ("Document", &[PLAN_REVIEW]),
    ("Question", &[DIALECTIC, BRAINSTORM]),
];
const REVIEW: ModeRow = (
    "review",
    "Review",
    "Find bugs and design issues; a second pass verifies each finding",
);
const GATE: ModeRow = (
    "gate",
    "Gate",
    "Is it OK to merge: a review that blocks on critical or major findings",
);
const TRIAGE: ModeRow = (
    "triage",
    "Triage",
    "What to do with it: the facts from the code and the case for and against",
);
const PLAN_REVIEW: ModeRow = (
    "plan-review",
    "Plan review",
    "Check the plan against the code it plans for, with the edit that fixes each problem",
);
const DIALECTIC: ModeRow = (
    "dialectic",
    "Dialectic",
    "Two sides argue the question from the code and rebut each other, then a verdict",
);
const BRAINSTORM: ModeRow = (
    "brainstorm",
    "Brainstorm",
    "Several framings propose ideas for the question, clustered and ranked",
);

const DEBOUNCE: Duration = Duration::from_millis(300);

/// The start form in four steps: the subject, the mode, who works, the trust; the estimate and Start below.
pub(super) struct Form {
    repo: String,
    scope: Scope,
    /// Its index in `SUBJECTS`.
    kind: usize,
    mode: &'static str,
    branch: Entity<InputState>,
    base: Entity<InputState>,
    /// An MR's or an issue's number, a document's path or the question.
    item: Entity<InputState>,
    budget: Entity<InputState>,
    untrusted: bool,
    /// Codex verifies first.
    codex: bool,
    /// Step 3 shows the verifier and the budget.
    change: bool,
    preview: Option<Result<Preview, String>>,
    rounds: Interest<Rounds>,
    busy: bool,
    /// Bumped by each check and edit; a preview lands only if it is still the latest.
    generation: u32,
    synced_branch: Option<String>,
    typing: Option<Task<()>>,
    pub done: bool,
    _settings: Subscription,
    _inputs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Form {
    pub fn new(repo: String, branch: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |text: &str, hint: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (text, hint) = (text.to_string(), hint.to_string());
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let (branch, base) = (
            input(&branch, "Branch", window, cx),
            input("main", "Base", window, cx),
        );
        let item = input(
            "",
            "MR or issue number, the document's path, or your question",
            window,
            cx,
        );
        let budget = input("", "Budget in tokens (optional)", window, cx);
        let _inputs = [&branch, &base, &item]
            .into_iter()
            .map(|i| {
                cx.subscribe(i, |f: &mut Form, input, e: &InputEvent, cx| {
                    if matches!(e, InputEvent::Change) {
                        if input == f.branch
                            && f.synced_branch.take().as_deref()
                                == Some(input.read(cx).value().as_str())
                        {
                            return;
                        }
                        f.edited(cx)
                    }
                })
            })
            .collect();
        let mut f = Form {
            branch,
            base,
            item,
            budget,
            rounds: Interest::view(kernel::council::rounds(cx, &repo), cx),
            repo,
            scope: Workspace::get(cx).scope().clone(),
            kind: 0,
            mode: "review",
            untrusted: false,
            codex: false,
            change: false,
            preview: None,
            busy: false,
            generation: 0,
            synced_branch: None,
            typing: None,
            done: false,
            _settings: cx.observe(&Settings::global(cx), |this: &mut Form, _, cx| {
                this.check(cx)
            }),
            _inputs,
            _tasks: vec![],
        };
        f.check(cx);
        f
    }

    fn start(&self, cx: &App) -> Result<Start, String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_string();
        let (item, branch) = (text(&self.item), text(&self.branch));
        let number = || item.trim_start_matches(['!', '#']).parse::<u64>();
        let over = match self.kind {
            0 => Over::Branch,
            1 => Over::Mr(number().map_err(|_| "Enter the MR's number")?),
            2 => Over::Issue(number().map_err(|_| "Enter the issue's number")?),
            3 if item.is_empty() => return Err("Enter the document's path".into()),
            3 => Over::Document(item),
            _ if item.is_empty() => return Err("Enter your question".into()),
            _ => Over::Question(item),
        };
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        Ok(Start {
            repo: self.repo.clone(),
            base: match self.kind {
                0 => text(&self.base),
                _ => branch.clone(),
            },
            branch,
            remote: false,
            mode: self.mode.into(),
            untrusted: self.untrusted,
            budget: budget(&text(&self.budget)).ok().flatten(),
            codex: providers.shows(&CODEX)
                && (self.codex && self.verifies() || !providers.shows(&CLAUDE)),
            roles: vec![],
            over,
            head: None,
            ..Default::default()
        })
    }

    /// An input changed: the preview is stale until the typing pauses.
    fn edited(&mut self, cx: &mut Context<Self>) {
        self.preview = None;
        self.generation += 1;
        self.typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            this.update(cx, |f, cx| f.check(cx)).ok();
        }));
        cx.notify();
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.typing = None;
        self.generation += 1;
        let generation = self.generation;
        let t = match self.start(cx) {
            Ok(s) => current_route(&self.scope, cx).preview_council(cx, s),
            Err(e) => {
                self.preview = Some(Err(e));
                return cx.notify();
            }
        };
        self.preview = None;
        // A dropped preview would leave its "Check !n" operation unfinished, so a stale one runs out.
        self._tasks.push(cx.spawn(async move |this, cx| {
            let p = t.await.map_err(|e| e.to_string());
            this.update(cx, |f, cx| {
                if f.generation == generation {
                    f.preview = Some(p);
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn after(&mut self, t: Task<detached_core::error::Result<()>>, cx: &mut Context<Self>) {
        self.busy = true;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let r = t.await;
            this.update(cx, |f, cx| {
                f.busy = false;
                match r {
                    Ok(()) => f.check(cx),
                    Err(e) => f.preview = Some(Err(e.to_string())),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn budget_of(&self, cx: &App) -> Result<Option<u64>, String> {
        budget(&self.budget.read(cx).value())
    }

    /// Whether the mode has a verify stage.
    fn verifies(&self) -> bool {
        matches!(self.mode, "review" | "gate" | "plan-review")
    }

    fn estimate(&self, cx: &App) -> Option<u64> {
        self.rounds.read(cx).value.as_ref()?.estimate(self.mode)
    }

    fn switch_repo(&mut self, repo: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.repo == repo {
            return;
        }
        self.repo = repo;
        self.rounds = Interest::view(kernel::council::rounds(cx, &self.repo), cx);
        let branch = kernel::repo::Repo::get_in(cx, self.scope.id(), &self.repo)
            .and_then(|r| r.status())
            .and_then(|s| s.branch.clone())
            .unwrap_or_default();
        if self.branch.read(cx).value().as_str() != branch {
            self.synced_branch = Some(branch.clone());
            self.branch
                .update(cx, |i, cx| i.set_value(branch, window, cx));
        }
        self.check(cx);
    }

    /// Step 1: the subject, and what it is of.
    fn subject(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kinds: Vec<(usize, &str)> = SUBJECTS.iter().map(|s| s.0).enumerate().collect();
        let me = cx.entity().downgrade();
        let form = cx.entity();
        let repo_picker = ui::repo_picker(
            "council.form.repo",
            &ui::RepoScope::Pinned(self.repo.clone()),
            false,
            move |next, window, cx| {
                if let ui::RepoScope::Pinned(repo) = next {
                    form.update(cx, |f, cx| f.switch_repo(repo, window, cx));
                }
            },
            window,
            cx,
        );
        let field =
            |input: &Entity<InputState>| div().flex_1().min_w_0().child(ui::input(input, cx));
        ui::step("council.form.step.1", 1, "What to review", cx)
            .children(repo_picker)
            .child(
                ui::segmented(
                    "council.form.subject",
                    &kinds,
                    self.kind,
                    move |kind, _, cx| {
                        me.update(cx, |f, cx| {
                            (f.kind, f.mode) = (kind, SUBJECTS[kind].1[0].0);
                            f.check(cx);
                        })
                        .ok();
                    },
                    cx,
                )
                .flex_wrap(),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(GAP)
                    .when(self.kind != 1, |d| d.child(field(&self.branch)))
                    .when(self.kind == 0, |d| {
                        d.child(div().flex_none().text_color(theme(cx).muted).child("→"))
                            .child(field(&self.base))
                    })
                    .when(self.kind != 0, |d| {
                        d.child(
                            div()
                                .id("council.form.item")
                                .test_support()
                                .flex_1()
                                .min_w_0()
                                .child(ui::input(&self.item, cx)),
                        )
                    }),
            )
    }

    /// Step 2: the modes of the subject, each with what it does.
    fn modes(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = SUBJECTS[self.kind]
            .1
            .iter()
            .enumerate()
            .map(|(i, &(mode, title, about))| {
                let on = mode == self.mode;
                ui::pressable(i)
                    .aria_toggled(on.into())
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(GAP)
                    .on_hint_click(cx.listener(move |f, _, _, cx| {
                        f.mode = mode;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_none()
                            .text_color(if on { t.accent } else { t.muted })
                            .child(if on { "●" } else { "○" }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title.test_text(title)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .text_size(text::small())
                                    .text_color(t.muted)
                                    .child(about),
                            ),
                    )
            });
        ui::step("council.form.step.2", 2, "How", cx).child(
            div()
                .id("council.form.mode")
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap(GAP)
                .children(rows),
        )
    }

    /// Step 3: who finds and who verifies, and under "change" the verifier and the budget.
    fn who(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        let (claude, codex) = (providers.shows(&CLAUDE), providers.shows(&CODEX));
        let who = match (claude, codex, self.verifies()) {
            (true, true, true) if self.codex => "Claude finds, Codex verifies",
            (false, true, true) => "Codex finds and verifies",
            (_, _, true) => "Claude finds and verifies",
            (false, true, false) => "Codex takes part",
            _ => "Claude takes part",
        };
        let me = cx.entity().downgrade();
        ui::step("council.form.step.3", 3, "Who", cx)
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(GAP)
                    .child(
                        div()
                            .id("council.form.who")
                            .test_support()
                            .aria_label(who)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .tooltip(move |window, cx| Tooltip::new(who).build(window, cx))
                            .child(who),
                    )
                    .child(
                        ui::button("council.form.change", "change", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|f, _, _, cx| {
                                f.change = !f.change;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.change && claude && codex && self.verifies(), |s| {
                s.child(ui::segmented(
                    "council.form.verifier",
                    &[(false, "Claude verifies"), (true, "Codex verifies")],
                    self.codex,
                    move |codex, _, cx| {
                        me.update(cx, |f, cx| {
                            f.codex = codex;
                            cx.notify();
                        })
                        .ok();
                    },
                    cx,
                ))
            })
            .when(self.change, |s| {
                s.child(
                    div()
                        .id("council.form.budget")
                        .test_support()
                        .child(ui::input(&self.budget, cx)),
                )
                .when_some(self.budget_of(cx).err(), |s, e| {
                    s.child(
                        div()
                            .id("council.form.budget.error")
                            .test_support()
                            .aria_label(e.clone())
                            .text_color(theme(cx).error)
                            .child(e),
                    )
                })
            })
    }

    /// Step 4: the trust of the subject, and what to do about it.
    fn access(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut s = ui::step("council.form.step.4", 4, "Access", cx);
        match &self.preview {
            None => s = s.child(div().text_color(t.muted).child("Checking…")),
            Some(Err(e)) => {
                s = s.child(
                    div()
                        .id("council.form.error")
                        .test_support()
                        .aria_label(e.clone())
                        .text_color(t.error)
                        .child(e.clone()),
                )
            }
            Some(Ok(p)) => {
                let color = if p.trust.trusted {
                    t.success
                } else {
                    t.warning
                };
                let how = match p.trust.trusted {
                    true => format!(
                        "Trusted ({}): participants work unsandboxed in worktrees of their own",
                        p.trust.why
                    ),
                    false => format!("Untrusted ({}): a sandboxed, read-only review", p.trust.why),
                };
                s = s.child(
                    div()
                        .id("council.form.trust")
                        .test_support()
                        .aria_label(how.clone())
                        .text_color(color)
                        .child(how),
                );
                let theirs = p.authors.iter().filter(|a| !a.2).count();
                s = s.child(div().text_color(t.muted).child(format!(
                    "{} commits, {theirs} not by your identities. Authorship can be forged.",
                    p.authors.len()
                )));
                s = s.children(
                    p.authors
                        .iter()
                        .filter(|a| !a.2)
                        .take(5)
                        .map(|(sha, who, _)| {
                            div()
                                .min_w_0()
                                .text_size(text::small())
                                .truncate()
                                .child(format!("{sha} {who}"))
                        }),
                );
                if !p.items.is_empty() && !p.accepted {
                    s = s
                        .child(
                            div()
                                .text_color(t.warning)
                                .child("Its agent settings are not accepted:"),
                        )
                        .children(
                            p.items
                                .iter()
                                .map(|i| div().text_size(text::small()).child(i.clone())),
                        );
                    if p.trust.trusted {
                        let shown = p.clone();
                        s = s.child(
                            ui::button("council.form.accept", "Accept these settings", cx)
                                .test_support()
                                .on_hint_click(cx.listener(move |f, _, _, cx| {
                                    let t = current_route(&f.scope, cx)
                                        .accept_council(cx, shown.clone());
                                    f.after(t, cx);
                                })),
                        );
                    }
                }
                if !p.trust.trusted && !p.subject.remote && !self.untrusted {
                    let (repo, branch, head) = (
                        p.subject.repo.clone(),
                        p.subject.branch.clone(),
                        p.subject.head_sha.clone(),
                    );
                    s = s.child(
                        ui::button("council.form.mark", "Mark this branch trusted", cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |f, _, _, cx| {
                                let b = detached_core::council::marks::Branch {
                                    repo: repo.clone(),
                                    branch: branch.clone(),
                                    head: head.clone(),
                                    ..Default::default()
                                };
                                let t = current_route(&f.scope, cx).mark_council_branch(cx, b);
                                f.after(t, cx);
                            })),
                    );
                }
                if p.trust.trusted || self.untrusted {
                    let label = if self.untrusted {
                        "Read-only for this run"
                    } else {
                        "Run it read-only"
                    };
                    s = s.child(
                        ui::button("council.form.untrusted", label, cx)
                            .test_support()
                            .on_hint_click(cx.listener(|f, _, _, cx| {
                                f.untrusted = !f.untrusted;
                                f.check(cx);
                            })),
                    );
                }
            }
        }
        s
    }

    /// The estimate and Start, below the steps.
    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let estimate = self
            .estimate(cx)
            .map_or("No estimate: no earlier run of this mode".into(), |e| {
                format!("About {} tokens, from earlier runs", tokens(e))
            });
        let ready = !self.busy
            && self.budget_of(cx).is_ok()
            && matches!(&self.preview, Some(Ok(p)) if !p.trust.trusted || p.accepted || p.items.is_empty());
        let estimate_tip = SharedString::from(estimate.clone());
        div()
            .id("council.form.bar")
            .test_support()
            .flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .items_center()
            .gap(GAP)
            .pt(GAP)
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .id("council.form.estimate")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.muted)
                    .tooltip(move |window, cx| Tooltip::new(estimate_tip.clone()).build(window, cx))
                    .child(estimate),
            )
            .child(
                ui::disabled(
                    ui::primary_button("council.form.start", "Start", cx)
                        .when(!ready, |b| b.opacity(0.5))
                        .when(ready, |b| {
                            b.on_hint_click(cx.listener(|f, _, _, cx| {
                                let Ok(mut s) = f.start(cx) else { return };
                                if let Some(Ok(p)) = &f.preview {
                                    s.head = Some(p.subject.head_sha.clone());
                                }
                                let started = start(&f.scope, s, cx);
                                f.busy = true;
                                f._tasks.push(cx.spawn(async move |this, cx| {
                                    let result = started.await;
                                    this.update(cx, |f, cx| {
                                        f.busy = false;
                                        match result {
                                            Ok(()) => f.done = true,
                                            Err(e) => f.preview = Some(Err(e.to_string())),
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                }));
                                cx.notify();
                            }))
                        }),
                    !ready,
                )
                .test_support(),
            )
    }
}

pub(super) fn start(
    scope: &Scope,
    start: Start,
    cx: &App,
) -> Task<detached_core::error::Result<()>> {
    let started = current_route(scope, cx).start_council(cx, start);
    let id = scope.id().clone();
    let session = Workspace::get(cx).session_id_in(&id).to_owned();
    kernel::spawn_or(
        cx,
        || Err(kernel::app_closed()),
        async move |cx| {
            let CouncilRef { repo, task, run } = started.await?;
            cx.update(|cx| {
                Workspace::global(cx).update(cx, |w, cx| {
                    if w.scope().id() == &id && w.session_id() == session {
                        w.show(
                            Doc::Council {
                                repo,
                                task,
                                round: run,
                            },
                            cx,
                        );
                    }
                });
            });
            Ok(())
        },
    )
}

pub(super) fn current_route<'a>(scope: &'a Scope, cx: &'a App) -> &'a Scope {
    Workspace::get(cx).scope_in(scope.id()).unwrap_or(scope)
}

fn act(run: &Entity<Council>, action: CouncilAction, cx: &mut App) {
    let run = run.read(cx);
    if let Some(scope) = Workspace::get(cx).scope_in(run.scope()) {
        let t = scope.council_action(cx, run.id(), action);
        report(t, cx);
    }
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("council.form")
            .test_support()
            .flex()
            .flex_col()
            .flex_shrink_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            .gap(GAP)
            .p(GAP)
            .child(
                div()
                    .id("council.form.steps")
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .gap(GAP)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.subject(window, cx).into_any_element())
                    .child(self.modes(cx).into_any_element())
                    .child(self.who(cx).into_any_element())
                    .child(self.access(cx).into_any_element()),
            )
            .child(self.bar(cx).into_any_element())
    }
}

/// A token budget: digits, or a number with a `k` or `m` suffix; empty is no budget.
fn budget(s: &str) -> Result<Option<u64>, String> {
    let s = s.trim().to_lowercase();
    if s.is_empty() {
        return Ok(None);
    }
    let (n, unit) = [("k", 1e3), ("m", 1e6)]
        .iter()
        .find_map(|(c, u)| s.strip_suffix(c).map(|n| (n, *u)))
        .unwrap_or((&s, 1.0));
    n.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
        .map(|n| Some((n * unit) as u64))
        .ok_or("Budget: a number of tokens, like 500000, 50k or 1.5m".into())
}

pub fn tokens(n: u64) -> String {
    match n {
        1_000_000.. => format!("{:.1} M", n as f64 / 1e6),
        1000.. => format!("{:.1} K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

pub(crate) fn stage_counts(p: &Council, s: Stage) -> (usize, usize) {
    let (done, all) = p.state.reported(s);
    let queued = p.live.iter().filter(|l| l.stage == s).count();
    (done, all.max(queued))
}

fn remote_stale(p: &Council, cx: &App) -> bool {
    !p.scope().is_local()
        && kernel::remote::Remote::get(p.scope(), cx)
            .is_none_or(|r| r.read(cx).state() != &kernel::remote::LinkState::Online)
}

/// "find 2/2 · merge · verify 1/3": each stage of the mode, with who reported.
fn rail(p: &Council) -> String {
    let now = p.state.stage;
    let part = |s: Stage| {
        let name = format!("{s:?}").to_lowercase();
        let (done, all) = stage_counts(p, s);
        let mark = if Some(s) == now { "▸ " } else { "" };
        match all {
            0 => format!("{mark}{name}"),
            _ => format!("{mark}{name} {done}/{all}"),
        }
    };
    p.graph
        .iter()
        .map(|s| part(*s))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn status_summary(p: &Council, cx: &App) -> String {
    let mut stage = p.state.stage.map_or("preparing".into(), |s| {
        let name = format!("{s:?}").to_lowercase();
        let (done, total) = stage_counts(p, s);
        match total {
            0 => name,
            _ => format!("{name} {done}/{total}"),
        }
    });
    if p.offline.is_some() {
        stage.push_str(" · offline");
    } else if let Some(reason) = &p.state.paused {
        stage.push_str(&format!(" · paused: {reason}"));
    }
    if remote_stale(p, cx) {
        stage.push_str(" · stale");
    }
    let w = Workspace::get(cx);
    if w.session_repos().len() >= 2 || w.repos().len() >= 2 {
        format!("{} · {}: {stage}", w.name_of(&p.repo), p.title())
    } else {
        format!("{}: {stage}", p.title())
    }
}

/// "Review `feature/x`: verify 3/7, 2.1 M".
pub fn line(p: &Council, cx: &App) -> String {
    format!("{}, {}", status_summary(p, cx), tokens(p.tokens(cx)))
}

/// A live run's stage rail with Cancel, its limits, and Resume or how it ended.
pub(super) fn header(council: &Entity<Council>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let p = council.read(cx);
    let mut head = div()
        .id("council.live")
        .test_support()
        .flex()
        .flex_col()
        .gap(space::SM)
        .child(
            div()
                .flex()
                .gap(GAP)
                .items_center()
                .child(
                    div()
                        .id("council.rail")
                        .test_support()
                        .aria_label(rail(p))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .child(rail(p)),
                )
                .when(p.phase == Phase::Running, |d| {
                    let council = council.clone();
                    d.child(
                        ui::button("council.cancel", "Cancel", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| act(&council, CouncilAction::Stop, cx)),
                    )
                }),
        );
    if let Phase::Failed(e) = &p.phase {
        head = head.child(
            div()
                .id("council.failed")
                .test_support()
                .aria_label(e.clone())
                .text_color(t.error)
                .child(e.clone()),
        );
    }
    if let Some(reason) = &p.state.paused {
        let offline = p.offline.is_some();
        let council = council.clone();
        head = head.child(
            div()
                .id("council.paused")
                .test_support()
                .aria_label(reason.clone())
                .flex()
                .gap(GAP)
                .items_center()
                .text_color(t.warning)
                .child(div().flex_1().child(reason.clone()))
                .when(!offline, |d| {
                    d.child(
                        ui::button("council.resume", "Resume", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                act(&council, CouncilAction::Resume, cx)
                            }),
                    )
                }),
        );
    }
    if p.phase == Phase::Ended
        && let Some(end) = &p.state.ended
    {
        let text = format!("Ended: {}", live::ended(end));
        head = head.child(
            div()
                .id("council.ended")
                .test_support()
                .aria_label(text.clone())
                .child(text),
        );
    }
    head.into_any_element()
}

/// The participants of a live run, each with its state, activity, findings, tokens and attempt.
pub(super) fn participants(council: &Entity<Council>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let p = council.read(cx);
    let now = cx.background_executor().now();
    let rows = p.live.iter().enumerate().map(|(i, l)| {
        let recorded = p.state.participants.iter().find(|x| x.name == l.name);
        let quiet = now.saturating_duration_since(l.last).as_secs();
        let (state, color) = match l.status {
            Status::Queued => ("queued".to_string(), t.muted),
            Status::Running if quiet >= 60 => {
                (format!("quiet {}:{:02}", quiet / 60, quiet % 60), t.warning)
            }
            Status::Running if l.attempt > 1 => {
                (format!("attempt {}, resumed", l.attempt), t.accent)
            }
            Status::Running => ("running".into(), t.accent),
            Status::Retrying => (format!("retrying after attempt {}", l.attempt), t.warning),
            Status::Done => ("done".into(), t.success),
            Status::Degraded => (
                format!("degraded: {}", recorded.map_or("", |r| r.cause.as_str())),
                t.error,
            ),
        };
        let raised = recorded.map_or(0, |r| r.raised);
        let tokens = recorded.map_or(0, |r| r.tokens);
        let actual = recorded
            .and_then(|r| r.actual.as_deref())
            .filter(|m| *m != l.model.as_str())
            .map(|m| format!("{m} (requested {})", l.model));
        let model = actual.as_deref().unwrap_or(&l.model);
        let label = format!(
            "{} · {model} · {state} · {raised} found · {} · attempt {}",
            l.name,
            self::tokens(tokens),
            l.attempt
        );
        let activity = recorded
            .map(|r| r.activity.clone())
            .filter(|a| !a.is_empty());
        let detail = activity.clone().or_else(|| match (raised, tokens) {
            (0, 0) => None,
            (0, n) => Some(self::tokens(n)),
            (r, 0) => Some(format!("{r} found")),
            (r, n) => Some(format!("{r} found · {}", self::tokens(n))),
        });
        let tip = SharedString::from(match &activity {
            Some(a) => format!("{label}\n{a}"),
            None => label.clone(),
        });
        let (council, name) = (council.clone(), l.name.clone());
        div()
            .id(("council.participant.live", i))
            .test_support()
            .aria_label(label)
            .aria_description(tip.clone())
            .flex()
            .flex_none()
            .h(theme::room::row())
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .items_center()
            .gap(space::SM)
            .px(space::MD)
            .bg(t.header_bg)
            .rounded(theme::radius::ITEM)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .child(ui::dot(color))
            .child(
                div()
                    .max_w(theme::control::repo_chip_max())
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(l.name.clone().test_text(l.name.clone())),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(color)
                    .child(state.clone().test_text(state)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .children(detail.map(|d| d.clone().test_text(d))),
            )
            .when(l.status == Status::Degraded, |d| {
                d.child(
                    ui::button(("council.retry", i), "Retry", cx)
                        .test_support()
                        .flex_none()
                        .h(theme::council::participant_line())
                        .px(space::SM)
                        .on_hint_click(move |_, _, cx| {
                            act(&council, CouncilAction::Retry(name.clone()), cx)
                        }),
                )
            })
    });
    let list = div()
        .id("council.participants")
        .test_support()
        .size_full()
        .flex()
        .flex_col()
        .gap(space::XS)
        .overflow_y_scroll()
        .when(p.offline.is_some(), |d| {
            d.child(
                div()
                    .text_color(t.warning)
                    .child(p.state.paused.clone().unwrap_or_default()),
            )
        })
        .children(rows);
    ui::pane("council.participants", Edge::Right, 260., 180., 440.)
        .named("Participants divider")
        .child(list)
        .into_any_element()
}

/// Kept finder branches with Merge and Discard, and Close for a run its app left mid-way.
pub(super) fn record_actions<V: 'static>(
    [repo, task, round]: [&str; 3],
    state: &State,
    live: bool,
    confirm: Option<&str>,
    edit: Option<(&Scope, WeakEntity<V>)>,
    set_confirm: fn(&mut V, Option<String>),
    cx: &App,
) -> Option<AnyElement> {
    let interrupted = edit.is_some() && state.ended.is_none() && !live && state.started.is_some();
    if state.kept.is_empty() && !interrupted {
        return None;
    }
    let t = theme(cx);
    let mut out = div().flex().flex_col().gap(space::SM);
    let subject = state.started.as_ref().map(|s| s.subject.clone());
    for (i, (who, branch, dirty)) in state.kept.iter().enumerate() {
        let label = format!(
            "{who} kept {branch}{}",
            if *dirty { " · uncommitted edits" } else { "" }
        );
        let mut line = div()
            .id(("council.kept", i))
            .test_support()
            .aria_label(label.clone())
            .flex()
            .gap(GAP)
            .items_center()
            .child(div().flex_1().min_w_0().truncate().child(label));
        let Some((_, view)) = edit.as_ref().filter(|(s, _)| s.id().is_local()) else {
            out = out.child(line);
            continue;
        };
        let ids = (
            repo.to_string(),
            task.to_string(),
            round.to_string(),
            branch.clone(),
        );
        match subject.as_ref().filter(|s| !s.remote) {
            Some(s) => {
                let (ids, into) = (ids.clone(), s.branch.clone());
                line = line.child(
                    ui::button(("council.merge", i), "Merge", cx)
                        .test_support()
                        .on_hint_click(move |_, _, cx| {
                            let (r, t, n, b) = ids.clone();
                            report(live::merge(&r, &t, &n, &into, &b, cx), cx);
                        }),
                );
            }
            None => line = line.child(div().text_color(t.muted).child("Kept for you to push")),
        }
        let view = view.clone();
        let set = move |c: Option<String>| {
            let view = view.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                view.update(cx, |v, cx| {
                    set_confirm(v, c.clone());
                    cx.notify();
                })
                .ok();
            }
        };
        line = match confirm == Some(branch.as_str()) {
            true => line.child(super::confirm(
                ("council.discard", i),
                "Discard",
                set(None),
                move |e, w, cx| {
                    let (r, t, n, b) = ids.clone();
                    report(live::discard(&r, &t, &n, &b, cx), cx);
                    set(None)(e, w, cx);
                },
                cx,
            )),
            false => line.child(
                ui::button(("council.discard", i), "Discard", cx)
                    .test_support()
                    .on_hint_click(set(Some(branch.clone()))),
            ),
        };
        out = out.child(line);
    }
    if let Some((scope, _)) = edit
        && state.ended.is_none()
        && !live
        && state.started.is_some()
    {
        let scope = scope.clone();
        let id = CouncilRef {
            repo: repo.into(),
            task: task.into(),
            run: round.into(),
        };
        out = out.child(
            div()
                .flex()
                .gap(GAP)
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .text_color(t.warning)
                        .child("Interrupted: its app went away mid-run"),
                )
                .child(
                    ui::button("council.close", "Close", cx)
                        .test_support()
                        .on_hint_click(move |_, _, cx| {
                            let done = current_route(&scope, cx).council_action(
                                cx,
                                id.clone(),
                                CouncilAction::CloseInterrupted,
                            );
                            report(done, cx);
                        }),
                ),
        );
    }
    Some(out.into_any_element())
}

/// One line per live run in the status bar, with Cancel; a click opens the run.
pub fn status(cx: &App) -> Vec<AnyElement> {
    let t = theme(cx);
    let runs = live::all(cx)
        .into_iter()
        .filter(|p| matches!(p.read(cx).phase, Phase::Preparing | Phase::Running));
    runs.enumerate()
        .map(|(i, council)| {
            let p = council.read(cx);
            let doc = Doc::Council {
                repo: p.repo.clone(),
                task: p.task.clone(),
                round: p.run.clone(),
            };
            let summary = status_summary(p, cx);
            let warn = p.offline.is_some() || p.state.paused.is_some() || remote_stale(p, cx);
            let count = tokens(p.tokens(cx));
            let label = SharedString::from(format!("{summary}, {count}"));
            let tip = label.clone();
            let cancel = council.clone();
            div()
                .id(("status.council", i))
                .test_support()
                .aria_label(label)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .flex()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(space::XS)
                .max_w(theme::council::status_max())
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(if warn { t.warning } else { t.fg })
                        .child(summary),
                )
                .child(
                    ui::metric(count, theme::council::tokens_min(), cx)
                        .id(("status.council.tokens", i))
                        .test_support()
                        .text_right()
                        .text_color(t.muted),
                )
                .child(
                    ui::titled(
                        ui::icon_button(
                            ("status.council.cancel", i),
                            ui::Icon::Close.size(theme::control::SMALL_ICON),
                            cx,
                        )
                        .h(theme::council::status_button())
                        .min_w(theme::council::status_button()),
                        "Cancel run",
                    )
                    .test_support()
                    .on_hint_click(move |_, _, cx| act(&cancel, CouncilAction::Stop, cx)),
                )
                .on_hint_click(move |_, _, cx| {
                    Workspace::global(cx).update(cx, |w, cx| w.show(doc.clone(), cx))
                })
                .into_any_element()
        })
        .collect()
}

fn has_active(cx: &App) -> bool {
    live::all(cx)
        .iter()
        .any(|p| matches!(p.read(cx).phase, Phase::Preparing | Phase::Running))
}

/// Keeps a view drawn while runs are active, notifying once more when the last one ends.
pub fn ticking<V: 'static>(cx: &mut Context<V>) -> Task<()> {
    kernel::spawn_entity(cx, async move |this, cx| {
        let mut had = cx.update(|cx| has_active(cx));
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let live = cx.update(|cx| has_active(cx));
            let notify = live || had;
            had = live;
            if this
                .update(cx, |_, cx| {
                    if notify {
                        cx.notify()
                    }
                })
                .is_err()
            {
                return;
            }
        }
    })
}

/// Runs `t` and shows its error in the status message.
pub(super) fn report(t: Task<detached_core::error::Result<()>>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = t.await {
            cx.update(|cx| {
                let a = kernel::activity::Activity::global(cx);
                a.update(cx, |a, cx| a.say(e.to_string(), true, cx));
            });
        }
    })
    .detach();
}
