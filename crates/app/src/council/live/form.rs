//! Start form for a live Council run, shown inline in Council or in a sheet from an MR or plan.

mod steps;

use std::time::Duration;

use detached_core::council::mode;
use detached_core::council::run::{Over, Preview, Start};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use kernel::calls::{Scope, ScopeId};
use kernel::council::Rounds;
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::overlay::{Kind, Layer, size};
use ui::theme::GAP;

use super::current_route;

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

/// Subject prefilled when opening Council's start form from another view.
#[derive(Clone, Debug)]
pub enum Prefill {
    Mr(u64),
    Document(String),
}

enum Initial {
    Branch(String),
    Prefill(Prefill),
}

/// Opens Council's start form in a sheet with `scope`, `repo` and `prefill` selected.
pub fn open_form(scope: Scope, repo: String, prefill: Prefill, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| Form::prefilled(scope, repo, prefill, window, cx));
    let shown = form.clone();
    let layer = Layer::new(
        "council.form.sheet",
        "Start Council",
        Kind::sheet(size::SHEET),
        move |_, _| shown.clone().into_any_element(),
    )
    .fixed()
    .watch(&form);
    crate::window::show_overlay(layer, window, cx);
}

fn repo_branch(cx: &App, scope: &ScopeId, repo: &str) -> String {
    Repo::get_in(cx, scope, repo)
        .and_then(|r| r.status())
        .and_then(|s| s.branch.clone())
        .unwrap_or_default()
}

/// The start form in four steps: the subject, the mode, who works, the trust; the estimate and Start below.
pub(in crate::council) struct Form {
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
    pub(in crate::council) done: bool,
    on_done: Option<fn(&mut Window, &mut App)>,
    _repo: Option<Subscription>,
    _settings: Subscription,
    _inputs: Vec<Subscription>,
    _tasks: Vec<Task<()>>,
}

impl Form {
    pub(in crate::council) fn new(
        repo: String,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        Self::init(scope, repo, Initial::Branch(branch), None, window, cx)
    }

    fn prefilled(
        scope: Scope,
        repo: String,
        prefill: Prefill,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::init(
            scope,
            repo,
            Initial::Prefill(prefill),
            Some(ui::overlay::close),
            window,
            cx,
        )
    }

    fn init(
        scope: Scope,
        repo: String,
        initial: Initial,
        on_done: Option<fn(&mut Window, &mut App)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (kind, branch_val, item_val) = match initial {
            Initial::Branch(branch) => (0, branch, String::new()),
            Initial::Prefill(Prefill::Mr(number)) => {
                (1, repo_branch(cx, scope.id(), &repo), number.to_string())
            }
            Initial::Prefill(Prefill::Document(path)) => {
                (3, repo_branch(cx, scope.id(), &repo), path)
            }
        };
        let input = |text: &str, hint: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (text, hint) = (text.to_string(), hint.to_string());
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let (branch, base) = (
            input(&branch_val, "Branch", window, cx),
            input("main", "Base", window, cx),
        );
        let item = input(
            &item_val,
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
        let waiting_status = branch_val.is_empty()
            && Repo::get_in(cx, scope.id(), &repo).is_some_and(|r| r.status().is_none());
        let _repo = waiting_status
            .then(|| Workspace::get(cx).repo_in(scope.id(), &repo).cloned())
            .flatten()
            .map(|entity| {
                cx.observe_in(&entity, window, |f: &mut Form, repo, window, cx| {
                    let Some(current) = repo.read(cx).status().map(|s| s.branch.clone()) else {
                        return;
                    };
                    f._repo = None;
                    let (empty, waiting) = {
                        let branch = f.branch.read(cx).value();
                        (branch.is_empty(), branch.trim().is_empty())
                    };
                    if empty && let Some(current) = current {
                        f.synced_branch = Some(current.clone());
                        f.branch
                            .update(cx, |i, cx| i.set_value(current, window, cx));
                    }
                    if f.kind != 1 && f.typing.is_none() && waiting {
                        f.check(cx);
                    }
                })
            });
        let mut f = Form {
            branch,
            base,
            item,
            budget,
            rounds: Interest::view(kernel::council::rounds(cx, &repo), cx),
            repo,
            scope,
            kind,
            mode: SUBJECTS[kind].1[0].0,
            untrusted: false,
            codex: false,
            change: false,
            preview: None,
            busy: false,
            generation: 0,
            synced_branch: None,
            typing: None,
            done: false,
            on_done,
            _repo,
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
            codex: mode::use_secondary(&providers, self.codex, self.verifies()),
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
        if self.kind != 1 && self.branch.read(cx).value().trim().is_empty() && self._repo.is_some()
        {
            self.preview = None;
            return cx.notify();
        }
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
        self._repo = None;
        self.repo = repo;
        self.rounds = Interest::view(kernel::council::rounds(cx, &self.repo), cx);
        let branch = repo_branch(cx, self.scope.id(), &self.repo);
        if self.branch.read(cx).value().as_str() != branch {
            self.synced_branch = Some(branch.clone());
            self.branch
                .update(cx, |i, cx| i.set_value(branch, window, cx));
        }
        self.check(cx);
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
