//! Start Council overlay sheet opened from an MR page or a markdown plan file.

use detached_core::council::marks::Branch;
use detached_core::council::mode;
use detached_core::council::run::{Over, Preview, Start};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, prelude::FluentBuilder,
};
use kernel::calls::{CouncilRef, Scope};
use kernel::council::Rounds;
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer, size};
use ui::theme::{GAP, mono, text};
use ui::{self, space, theme};

type ModeOption = (&'static str, &'static str, &'static str);

const MR_MODES: [ModeOption; 3] = [
    (
        "triage",
        "Triage",
        "What to do with it: the facts from the code and the case for and against",
    ),
    (
        "review",
        "Review",
        "Find bugs and design issues; a second pass verifies each finding",
    ),
    (
        "gate",
        "Gate",
        "Is it OK to merge: a review that blocks on critical or major findings",
    ),
];

const PLAN_MODES: [ModeOption; 1] = [(
    "plan-review",
    "Plan review",
    "Check the plan against the code it plans for, with the edit that fixes each problem",
)];

#[derive(Clone, Debug)]
pub enum CouncilSubject {
    Mr {
        number: u64,
        title: String,
        gitlab: bool,
    },
    Plan {
        path: String,
        branch: String,
    },
}

pub(super) fn plan_button(scope: &Scope, repo: &str, path: &str, cx: &App) -> AnyElement {
    let (scope, repo, path) = (scope.clone(), repo.to_owned(), path.to_owned());
    ui::titled(
        ui::button("viewer.council", "Council", cx),
        "Start Council on this plan",
    )
    .test_support()
    .on_hint_click(move |_, window, cx| {
        let branch = Repo::get_in(cx, scope.id(), &repo)
            .and_then(|r| r.status())
            .and_then(|s| s.branch.clone())
            .unwrap_or_default();
        open_council_sheet(
            scope.clone(),
            repo.clone(),
            CouncilSubject::Plan {
                path: path.clone(),
                branch,
            },
            window,
            cx,
        );
    })
    .into_any_element()
}

pub fn open_council_sheet(
    scope: Scope,
    repo: String,
    subject: CouncilSubject,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match &subject {
        CouncilSubject::Mr { number, gitlab, .. } => {
            let sign = if *gitlab { '!' } else { '#' };
            format!("Start Council · {sign}{number}")
        }
        CouncilSubject::Plan { path, .. } => {
            format!("Start Council · {}", crate::util::base_name(path))
        }
    };
    let view = cx.new(|cx| CouncilSheet::new(scope, repo, subject, cx));
    let shown = view.clone();
    let layer = Layer::new(
        "council.entry",
        title,
        Kind::sheet(size::SHEET),
        move |_, _| shown.clone().into_any_element(),
    )
    .watch(&view);
    crate::window::show_overlay(layer, window, cx);
}

struct CouncilSheet {
    scope: Scope,
    repo: String,
    subject: CouncilSubject,
    mode: &'static str,
    untrusted: bool,
    secondary_verifier: bool,
    preview: Option<Result<Preview, String>>,
    rounds: Interest<Rounds>,
    busy: bool,
    generation: u32,
    _subs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl CouncilSheet {
    fn new(
        scope: Scope,
        repo: String,
        mut subject: CouncilSubject,
        cx: &mut Context<Self>,
    ) -> Self {
        if let CouncilSubject::Plan { branch, .. } = &mut subject
            && branch.is_empty()
            && let Some(current) = Repo::get_in(cx, scope.id(), &repo)
                .and_then(|r| r.status())
                .and_then(|s| s.branch.clone())
        {
            *branch = current;
        }
        let mode = match &subject {
            CouncilSubject::Mr { .. } => MR_MODES[0].0,
            CouncilSubject::Plan { .. } => PLAN_MODES[0].0,
        };
        let mut subs = vec![cx.observe(&Settings::global(cx), |this: &mut Self, _, cx| {
            this.check(cx);
        })];
        if matches!(subject, CouncilSubject::Plan { .. })
            && let Some(repo_entity) = Workspace::get(cx).repo_in(scope.id(), &repo).cloned()
        {
            subs.push(cx.observe(&repo_entity, |this: &mut Self, repo, cx| {
                if let CouncilSubject::Plan { branch, .. } = &mut this.subject
                    && branch.is_empty()
                {
                    let Some(loaded) = repo.read(cx).status().map(|s| s.branch.clone()) else {
                        return;
                    };
                    if let Some(current) = loaded {
                        *branch = current;
                        this.check(cx);
                    } else if this.preview.is_none() {
                        this.check(cx);
                    }
                }
            }));
        }
        let mut sheet = Self {
            rounds: Interest::view(kernel::council::rounds(cx, &repo), cx),
            scope,
            repo,
            subject,
            mode,
            untrusted: false,
            secondary_verifier: false,
            preview: None,
            busy: false,
            generation: 0,
            _subs: subs,
            _tasks: vec![],
        };
        sheet.check(cx);
        sheet
    }

    fn route<'a>(&'a self, cx: &'a App) -> &'a Scope {
        Workspace::get(cx)
            .scope_in(self.scope.id())
            .unwrap_or(&self.scope)
    }

    fn verifies(&self) -> bool {
        matches!(self.mode, "review" | "gate" | "plan-review")
    }

    fn modes(&self) -> &'static [ModeOption] {
        match &self.subject {
            CouncilSubject::Mr { .. } => &MR_MODES,
            CouncilSubject::Plan { .. } => &PLAN_MODES,
        }
    }

    fn build_start(&self, cx: &App) -> Start {
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        let (branch, over) = match &self.subject {
            CouncilSubject::Mr { number, .. } => (String::new(), Over::Mr(*number)),
            CouncilSubject::Plan { path, branch } => (branch.clone(), Over::Document(path.clone())),
        };
        Start {
            repo: self.repo.clone(),
            base: branch.clone(),
            branch,
            remote: false,
            mode: self.mode.into(),
            untrusted: self.untrusted,
            budget: None,
            codex: mode::use_secondary(&providers, self.secondary_verifier, self.verifies()),
            roles: vec![],
            over,
            head: None,
            ..Default::default()
        }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        if let CouncilSubject::Plan { branch, .. } = &self.subject
            && branch.is_empty()
        {
            let loading =
                Repo::get_in(cx, self.scope.id(), &self.repo).is_some_and(|r| r.status().is_none());
            self.preview =
                (!loading).then(|| Err("No checked-out branch for this repository".into()));
            return cx.notify();
        }
        let start = self.build_start(cx);
        let task = self.route(cx).preview_council(cx, start);
        self.preview = None;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = task.await.map_err(|e| e.to_string());
            this.update(cx, |sheet, cx| {
                if sheet.generation == generation {
                    sheet.preview = Some(result);
                    cx.notify();
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn run_edit(&mut self, task: Task<detached_core::error::Result<()>>, cx: &mut Context<Self>) {
        self.busy = true;
        self._tasks.push(cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |sheet, cx| {
                sheet.busy = false;
                match result {
                    Ok(()) => sheet.check(cx),
                    Err(e) => sheet.preview = Some(Err(e.to_string())),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(Ok(preview)) = &self.preview else {
            return;
        };
        if preview.trust.trusted && !preview.accepted && !preview.items.is_empty() {
            return;
        }
        let mut start = self.build_start(cx);
        start.head = Some(preview.subject.head_sha.clone());
        let started = self.route(cx).start_council(cx, start);
        let scope_id = self.scope.id().clone();
        let session = Workspace::get(cx).session_id_in(&scope_id).to_owned();
        self.busy = true;
        self._tasks.push(cx.spawn_in(window, async move |this, cx| {
            let result = started.await;
            this.update_in(cx, |sheet, window, cx| {
                sheet.busy = false;
                match result {
                    Ok(CouncilRef { repo, task, run }) => {
                        ui::overlay::close(window, cx);
                        Workspace::global(cx).update(cx, |w, cx| {
                            if w.scope().id() == &scope_id && w.session_id() == session {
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
                    }
                    Err(e) => {
                        sheet.preview = Some(Err(e.to_string()));
                        cx.notify();
                    }
                }
            })
            .ok();
        }));
        cx.notify();
    }

    fn subject_section(&self, cx: &App) -> impl IntoElement {
        let t = theme(cx);
        let repo_name = Workspace::get(cx)
            .name_of_in(self.scope.id(), &self.repo)
            .to_owned();
        let (summary, detail) = match &self.subject {
            CouncilSubject::Mr {
                number,
                title,
                gitlab,
            } => {
                let sign = if *gitlab { '!' } else { '#' };
                (format!("MR {sign}{number} · {title}"), repo_name)
            }
            CouncilSubject::Plan { path, branch } => (
                path.clone(),
                if branch.is_empty() {
                    repo_name
                } else {
                    format!("{repo_name} · {branch}")
                },
            ),
        };
        div()
            .id("council.entry.subject")
            .test_support()
            .aria_label(summary.clone())
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .min_w_0()
                    .truncate()
                    .child(summary),
            )
            .child(
                div()
                    .font_family(mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .min_w_0()
                    .truncate()
                    .child(detail),
            )
    }

    fn mode_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let rows = self
            .modes()
            .iter()
            .enumerate()
            .map(|(i, &(id, title, about))| {
                let on = id == self.mode;
                ui::pressable(("council.entry.mode", i))
                    .aria_label(title)
                    .aria_toggled(on.into())
                    .test_support()
                    .w_full()
                    .min_w_0()
                    .items_start()
                    .gap(GAP)
                    .on_hint_click(cx.listener(move |sheet, _, _, cx| {
                        sheet.mode = id;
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
        ui::step("council.entry.step.mode", 1, "How", cx).child(
            div()
                .id("council.entry.modes")
                .flex()
                .flex_col()
                .w_full()
                .min_w_0()
                .gap(GAP)
                .children(rows),
        )
    }

    fn who_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        let summary = mode::who_summary(&providers, self.secondary_verifier, self.verifies());
        let me = cx.entity().downgrade();
        ui::step("council.entry.step.who", 2, "Who", cx)
            .child(
                div()
                    .id("council.entry.who")
                    .test_support()
                    .aria_label(summary)
                    .min_w_0()
                    .truncate()
                    .tooltip(ui::tooltip::for_text(summary))
                    .child(summary),
            )
            .when(
                mode::can_switch_verifier(&providers) && self.verifies(),
                |s| {
                    s.child(ui::segmented(
                        "council.entry.verifier",
                        &mode::VERIFIER_OPTIONS,
                        self.secondary_verifier,
                        move |secondary, _, cx| {
                            me.update(cx, |sheet, cx| {
                                sheet.secondary_verifier = secondary;
                                cx.notify();
                            })
                            .ok();
                        },
                        cx,
                    ))
                },
            )
    }

    fn access_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut step = ui::step("council.entry.step.access", 3, "Access", cx);
        match &self.preview {
            None => step = step.child(div().text_color(t.muted).child("Checking…")),
            Some(Err(err)) => {
                step = step.child(
                    div()
                        .id("council.entry.error")
                        .test_support()
                        .aria_label(err.clone())
                        .text_color(t.error)
                        .child(err.clone()),
                );
            }
            Some(Ok(p)) => {
                let color = if p.trust.trusted {
                    t.success
                } else {
                    t.warning
                };
                let how = if p.trust.trusted {
                    format!(
                        "Trusted ({}): participants work unsandboxed in worktrees of their own",
                        p.trust.why
                    )
                } else {
                    format!("Untrusted ({}): a sandboxed, read-only review", p.trust.why)
                };
                let theirs = p.authors.iter().filter(|a| !a.2).count();
                step = step
                    .child(
                        div()
                            .id("council.entry.trust")
                            .test_support()
                            .aria_label(how.clone())
                            .text_color(color)
                            .child(how),
                    )
                    .child(div().text_color(t.muted).child(format!(
                        "{} commits, {theirs} not by your identities. Authorship can be forged.",
                        p.authors.len()
                    )));
                if !p.items.is_empty() && !p.accepted {
                    step = step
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
                        step = step.child(
                            ui::button("council.entry.accept", "Accept these settings", cx)
                                .test_support()
                                .on_hint_click(cx.listener(move |sheet, _, _, cx| {
                                    let task = sheet.route(cx).accept_council(cx, shown.clone());
                                    sheet.run_edit(task, cx);
                                })),
                        );
                    }
                }
                if !p.trust.trusted && !p.subject.remote && !self.untrusted {
                    let branch = Branch {
                        repo: p.subject.repo.clone(),
                        branch: p.subject.branch.clone(),
                        head: p.subject.head_sha.clone(),
                        ..Default::default()
                    };
                    step = step.child(
                        ui::button("council.entry.mark", "Mark this branch trusted", cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |sheet, _, _, cx| {
                                let task = sheet.route(cx).mark_council_branch(cx, branch.clone());
                                sheet.run_edit(task, cx);
                            })),
                    );
                }
                if p.trust.trusted || self.untrusted {
                    let label = if self.untrusted {
                        "Read-only for this run"
                    } else {
                        "Run it read-only"
                    };
                    step = step.child(
                        ui::button("council.entry.untrusted", label, cx)
                            .test_support()
                            .on_hint_click(cx.listener(|sheet, _, _, cx| {
                                sheet.untrusted = !sheet.untrusted;
                                sheet.check(cx);
                            })),
                    );
                }
            }
        }
        step
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let estimate = self
            .rounds
            .read(cx)
            .value
            .as_ref()
            .and_then(|r| r.estimate(self.mode))
            .map_or_else(
                || "No estimate: no earlier run of this mode".into(),
                |e| format!("About {} tokens, from earlier runs", ui::fmt::tokens(e)),
            );
        let ready = !self.busy
            && matches!(&self.preview, Some(Ok(p)) if !p.trust.trusted || p.accepted || p.items.is_empty());
        let tip: SharedString = estimate.clone().into();
        div()
            .id("council.entry.footer")
            .test_support()
            .flex()
            .flex_none()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(GAP)
            .pt(space::MD)
            .border_t_1()
            .border_color(t.line)
            .child(
                div()
                    .id("council.entry.estimate")
                    .test_support()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .tooltip(ui::tooltip::for_text(tip))
                    .child(estimate),
            )
            .child(
                ui::button("council.entry.cancel", "Cancel", cx)
                    .test_support()
                    .on_hint_click(|_, window, cx| ui::overlay::close(window, cx)),
            )
            .child(
                ui::disabled(
                    ui::primary_button("council.entry.start", "Start", cx)
                        .when(!ready, |b| b.opacity(0.5))
                        .when(ready, |b| {
                            b.on_hint_click(cx.listener(|sheet, _, window, cx| {
                                sheet.launch(window, cx);
                            }))
                        }),
                    !ready,
                )
                .test_support(),
            )
    }
}

impl Render for CouncilSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("council.entry.form")
            .test_support()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .p(space::LG)
            .gap(space::LG)
            .child(self.subject_section(cx))
            .child(self.mode_section(cx))
            .child(self.who_section(cx))
            .child(self.access_section(cx))
            .child(self.footer(cx))
    }
}
