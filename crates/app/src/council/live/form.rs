//! The sheet that starts a live Council run.

mod modes;
mod steps;
mod who;

use std::collections::HashMap;
use std::time::Duration;

use detached_core::council::mode::{self, Seat};
use detached_core::council::run::{Over, Preview, Start};
use detached_core::council::seats::Choice;
use detached_core::limits::Snapshot;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, Global, InteractiveElement, IntoElement, ParentElement,
    Render, Styled, Subscription, Task, Window, WindowId,
};
use kernel::calls::{CouncilRef, Scope, ScopeId};
use kernel::council::Rounds;
use kernel::council::live::{self, Council, Phase};
use kernel::repo::Repo;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::basis::column;
use kit::controls::{FieldEvent, FieldState, button};
use kit::patterns::sheet;
use kit::tokens::space;

use super::current_route;
use crate::repos::{Chosen, all_names, branch_pick};
use crate::window;

use modes::SUBJECTS;

const SHEET: &str = "council.form.sheet";
const DEBOUNCE: Duration = Duration::from_millis(300);

/// Subject prefilled when opening Council's start form from another view.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Prefill {
    /// The branch checked out in the repository, against this base.
    Branch(String),
    Mr(u64),
    Document(String),
}

/// The forms of each window as they were closed, kept for the words typed into them.
#[derive(Default)]
struct Left(HashMap<(WindowId, ScopeId, String, Option<Prefill>), Entity<Form>>);

impl Global for Left {}

/// Opens Council's start form with `scope`, `repo` and `prefill` selected.
pub fn open_form(
    scope: Scope,
    repo: String,
    prefill: Option<Prefill>,
    window: &mut Window,
    cx: &mut App,
) {
    let of = window.window_handle().window_id();
    // The base may be read only after the form was first opened.
    let item = prefill.clone().filter(|p| !matches!(p, Prefill::Branch(_)));
    let key = (of, scope.id().clone(), repo.clone(), item);
    let mut left = std::mem::take(&mut cx.default_global::<Left>().0);
    left.retain(|_, form| form.read(cx).typed);
    if let Some(form) = left.get(&key).filter(|form| !form.read(cx).busy) {
        form.update(cx, |form, cx| form.check(cx));
    }
    let form = left
        .entry(key)
        .or_insert_with(|| cx.new(|cx| Form::new(scope, repo, prefill, window, cx)));
    window::float(SHEET, form.clone(), window, cx);
    cx.set_global(Left(left));
}

fn repo_branch(cx: &App, scope: &ScopeId, repo: &str) -> String {
    Repo::get_in(cx, scope, repo)
        .and_then(Repo::branch)
        .unwrap_or_default()
}

/// The start form: the subject, the mode, who works, the trust; the estimate and Start below.
struct Form {
    repo: String,
    scope: Scope,
    /// Its index in `SUBJECTS`.
    kind: usize,
    mode: &'static str,
    branch: String,
    /// Empty until one is chosen; the default branch then.
    base: String,
    main: Interest<Option<String>>,
    /// An MR's or an issue's number, a document's path or the question.
    item: Entity<FieldState>,
    budget: Entity<FieldState>,
    untrusted: bool,
    who: Choice,
    /// Who a mode seats, as last heard; empty from a machine that lets nobody choose.
    seats: Option<(&'static str, Vec<Seat>)>,
    quota: Interest<Snapshot>,
    preview: Option<Result<Preview, String>>,
    /// The machine has answered for what the form says now.
    checked: bool,
    rounds: Interest<Rounds>,
    busy: bool,
    /// Bumped by each check and edit; a preview lands only if it is still the latest.
    generation: u32,
    typing: Option<Task<()>>,
    /// Holds words of the owner that no run has taken yet.
    typed: bool,
    /// Watches the run that was started with them until it works.
    started: Option<Subscription>,
    _repo: Option<Subscription>,
    _settings: Subscription,
    _typed: [Subscription; 2],
    _tasks: Vec<Task<()>>,
}

impl Form {
    fn new(
        scope: Scope,
        repo: String,
        prefill: Option<Prefill>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let branch = repo_branch(cx, scope.id(), &repo);
        let base = match &prefill {
            Some(Prefill::Branch(base)) => base.clone(),
            _ => String::new(),
        };
        let (kind, item_val) = match prefill {
            None | Some(Prefill::Branch(_)) => (0, String::new()),
            Some(Prefill::Mr(number)) => (1, number.to_string()),
            Some(Prefill::Document(path)) => (3, path),
        };
        let input = |text: &str, hint: &str, window: &mut Window, cx: &mut Context<Self>| {
            let (text, hint) = (text.to_string(), hint.to_string());
            cx.new(|cx| {
                FieldState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let item = input(
            &item_val,
            "MR or issue number, the document's path, or your question",
            window,
            cx,
        );
        let budget = input("", "Budget in tokens (optional)", window, cx);
        let _item = cx.subscribe(&item, |f: &mut Form, _, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
                f.touched();
                f.edited(cx)
            }
        });
        let _budget = cx.subscribe(&budget, |f: &mut Form, _, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
                f.touched();
                cx.notify();
            }
        });
        let _repo = Self::branch_comes(&scope, &repo, cx);
        let quota = kernel::session::limits::get(cx, scope.clone());
        let settings = Settings::entity_in(cx, scope.id()).unwrap_or(Settings::global(cx));
        let mut f = Form {
            branch,
            base,
            item,
            budget,
            rounds: Self::rounds_of(&scope, &repo, cx),
            main: Self::main_of(&scope, &repo, cx),
            repo,
            scope,
            kind,
            mode: SUBJECTS[kind].1[0].0,
            untrusted: false,
            who: Choice::default(),
            seats: None,
            quota: Interest::shared_view(quota, cx),
            preview: None,
            checked: false,
            busy: false,
            generation: 0,
            typing: None,
            typed: false,
            started: None,
            _repo,
            _settings: cx.observe(&settings, |this: &mut Form, _, cx| this.check(cx)),
            _typed: [_item, _budget],
            _tasks: vec![],
        };
        f.recall(cx);
        f.check(cx);
        f
    }

    fn main_of(scope: &Scope, repo: &str, cx: &mut Context<Self>) -> Interest<Option<String>> {
        let main = kernel::forge::default_branch(cx, scope.clone(), repo);
        let landed = |f: &mut Self, cx: &mut Context<Self>| {
            if !f.checked && f.against(cx).is_some() {
                f.check(cx);
            }
        };
        Interest::observe_view(main, false, landed, cx)
    }

    /// What the branch is compared with; none until the default one is known.
    pub(super) fn against(&self, cx: &App) -> Option<String> {
        if !self.base.is_empty() {
            return Some(self.base.clone());
        }
        let main = self.main.read(cx);
        let known = main.value.is_some() || main.error.is_some();
        known.then(|| {
            main.value
                .clone()
                .flatten()
                .unwrap_or_else(|| "main".into())
        })
    }

    /// Another way for the same subject, with who was chosen for it the last time.
    fn go(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        self.mode = mode;
        self.recall(cx);
        self.look(cx);
    }

    /// What it would start, over the branch while `item` is missing, and what is missing.
    fn start(&self, cx: &App) -> (Start, Option<String>) {
        let text = |i: &Entity<FieldState>| i.read(cx).value().trim().to_string();
        let (item, branch) = (text(&self.item), self.branch.clone());
        let number = || item.trim_start_matches(['!', '#']).parse::<u64>();
        let over = match self.kind {
            0 => Ok(Over::Branch),
            1 => number().map(Over::Mr).map_err(|_| "Enter the MR's number"),
            2 => (number().map(Over::Issue)).map_err(|_| "Enter the issue's number"),
            3 if item.is_empty() => Err("Enter the document's path"),
            3 => Ok(Over::Document(item)),
            _ if item.is_empty() => Err("Enter your question"),
            _ => Ok(Over::Question(item)),
        };
        let missing = over.as_ref().err().map(|e| e.to_string());
        let providers = kernel::chat::provider_config_in(self.scope.id(), cx);
        let start = Start {
            repo: self.repo.clone(),
            base: match self.kind {
                0 => self.against(cx).unwrap_or_default(),
                _ => branch.clone(),
            },
            branch,
            remote: false,
            mode: self.mode.into(),
            untrusted: self.untrusted,
            budget: budget(&text(&self.budget)).ok().flatten(),
            codex: mode::default_secondary(&providers),
            over: over.unwrap_or_default(),
            who: self.chosen(cx),
            ..Default::default()
        };
        (start, missing)
    }

    fn touched(&mut self) {
        (self.typed, self.started) = (true, None);
    }

    /// Lets the words go once `run` works with them; one that cannot start leaves them here.
    fn follow(&mut self, run: CouncilRef, cx: &mut Context<Self>) {
        let CouncilRef {
            repo,
            task,
            run: id,
        } = &run;
        let Some(council) = live::find_in(self.scope.id(), cx, repo, task, id) else {
            self.started = Some(live::observe_all(cx, move |f: &mut Self, cx| {
                let CouncilRef {
                    repo,
                    task,
                    run: id,
                } = &run;
                if live::find_in(f.scope.id(), cx, repo, task, id).is_some() {
                    f.follow(run.clone(), cx);
                }
            }));
            return;
        };
        self.started = Some(cx.observe(&council, Self::settle));
        self.settle(council, cx);
    }

    fn settle(&mut self, run: Entity<Council>, cx: &mut Context<Self>) {
        match run.read(cx).phase {
            Phase::Preparing => return,
            Phase::Failed(_) => {}
            _ => self.typed = false,
        }
        self.started = None;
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
        self.preview = None;
        self.look(cx);
    }

    /// Asks again what would start; the last answer stays to see until the next one.
    fn look(&mut self, cx: &mut Context<Self>) {
        (self.typing, self.checked) = (None, false);
        self.generation += 1;
        let generation = self.generation;
        let unknown = self.kind == 0 && self.against(cx).is_none();
        if unknown || self.kind != 1 && self.branch.is_empty() && self._repo.is_some() {
            self.preview = None;
            return cx.notify();
        }
        let (start, missing) = self.start(cx);
        let t = current_route(&self.scope, cx).preview_council(cx, start);
        if let Some(missing) = &missing {
            self.preview = Some(Err(missing.clone()));
        }
        // A dropped preview would leave its "Check !n" operation unfinished, so a stale one runs out.
        self._tasks.retain(|t| !t.is_ready());
        self._tasks.push(cx.spawn(async move |this, cx| {
            let p = t.await.map_err(|e| e.to_string());
            this.update(cx, |f, cx| {
                if f.generation != generation {
                    return;
                }
                f.checked = true;
                if let Ok(p) = &p {
                    f.seats = Some((f.mode, p.seats.clone()));
                }
                if missing.is_none() {
                    f.preview = Some(p);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn after(&mut self, t: Task<detached_core::error::Result<()>>, cx: &mut Context<Self>) {
        self.busy = true;
        self._tasks.retain(|t| !t.is_ready());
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

    fn estimate(&self, cx: &App) -> Option<u64> {
        self.rounds.read(cx).value.as_ref()?.estimate(self.mode)
    }

    fn rounds_of(scope: &Scope, repo: &str, cx: &mut Context<Self>) -> Interest<Rounds> {
        let rounds = kernel::council::rounds_in(cx, scope.clone(), repo, false);
        Interest::view(rounds, cx)
    }

    /// Takes the branch of `repo` once its status is read, when it is not yet.
    fn branch_comes(scope: &Scope, repo: &str, cx: &mut Context<Self>) -> Option<Subscription> {
        let entity = Workspace::get(cx).repo_in(scope.id(), repo)?.clone();
        if entity.read(cx).status().is_some() {
            return None;
        }
        Some(cx.observe(&entity, |f: &mut Form, repo, cx| {
            let Some(current) = repo.read(cx).status().map(|s| s.branch.clone()) else {
                return;
            };
            f._repo = None;
            if !f.branch.is_empty() {
                return;
            }
            f.branch = current.unwrap_or_default();
            if f.kind != 1 && f.typing.is_none() {
                f.check(cx);
            }
        }))
    }

    fn switch_repo(&mut self, repo: String, cx: &mut Context<Self>) {
        if self.busy || self.repo == repo {
            return;
        }
        self._repo = Self::branch_comes(&self.scope, &repo, cx);
        self.repo = repo;
        self.base.clear();
        self.rounds = Self::rounds_of(&self.scope, &self.repo, cx);
        self.main = Self::main_of(&self.scope, &self.repo, cx);
        self.branch = repo_branch(cx, self.scope.id(), &self.repo);
        self.check(cx);
    }

    /// Asks for the branch the run is over, or for the one it is compared with.
    fn choose_branch(&self, base: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (title, now) = match base {
            true => ("Compare with", self.against(cx).unwrap_or_default()),
            false => ("Branch", self.branch.clone()),
        };
        let form = cx.entity();
        let on_pick = move |to: Chosen, _: &mut Window, cx: &mut App| {
            form.update(cx, |f, cx| {
                let name = if base { &mut f.base } else { &mut f.branch };
                *name = to.name();
                f.touched();
                f.check(cx);
            });
        };
        let pick =
            branch_pick(title, &self.scope, Some(&self.repo), all_names).here(Chosen::Branch(now));
        let pick = match base {
            true => pick.other("Find a branch, or write a tag or a commit"),
            false => pick,
        };
        pick.open(on_pick, window, cx);
    }
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let steps = column()
            .id("council.form.steps")
            .min_w_0()
            .gap(space::LG)
            .child(self.subject(cx))
            .child(self.modes(cx))
            .child(self.people(cx))
            .child(self.access(cx));
        let cancel = button("council.form.cancel", "Cancel").quiet();
        let face = sheet(SHEET, "Start a Council", |w, cx| window::sink(w, cx))
            .child(steps)
            .child(self.estimated(cx))
            .act(cancel.on_click(cx.listener(|f, _, window, cx| {
                // The question stays for the next opening, a number is quick to write again.
                f.budget.update(cx, |b, cx| b.set_value("", window, cx));
                window::sink(window, cx);
            })))
            .act(self.starts(cx));
        column()
            .id("council.form")
            .test_support()
            .min_w_0()
            .min_h_0()
            .child(face)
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
        .map(|n| n * unit)
        .filter(|n| n.is_finite() && *n >= 1.0)
        .map(|n| Some(n as u64))
        .ok_or("Budget: a number of tokens, like 500000, 50k or 1.5m".into())
}
