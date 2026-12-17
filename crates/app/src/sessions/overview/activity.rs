use std::collections::{HashMap, HashSet};

use detached_core::api::SessionBase;
use detached_core::council::record::{Of, Subject};
use detached_core::council::track::Fate;
use detached_core::sessions::{ComparisonBase, MAIN};
use detached_core::types::{
    CommitSummary, MergeRequest, MrState, Pipeline, PipelineStatus, Project, Provider, RepoInfo,
};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, Entity, EntityId, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div,
};
use kernel::calls::ScopeId;
use kernel::council::{self, fixes, live};
use kernel::inbox::Messages;
use kernel::repo::Repo;
use kernel::resource::{Interest, Resource};
use kernel::session::Session;
use kernel::session::resources::{Resources, Usage};
use kernel::waiting::{Kind, Waiting};
use kernel::workspace::Workspace;
use kernel::{forge, proc, workset};

use super::Overview;
use super::board::{
    self, AgentTooltip, format_elapsed, format_started_at, format_tokens_cost,
    session_provider_model,
};
use crate::{chat, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size};
use ui::{self, Icon, Signal, radius, space, text, theme};

pub(super) struct OverviewActivity {
    repos: HashMap<String, MonitoredRepo>,
    observed: HashMap<EntityId, Subscription>,
    _registries: [Subscription; 6],
}

#[derive(Default)]
pub(super) struct MonitoredRepo {
    rounds: Option<Interest<council::Rounds>>,
    base: Option<Base>,
    commits: Option<(String, Interest<Vec<CommitSummary>>)>,
    branch: Option<TrackedBranch>,
    pipelines: Option<MrPipelines>,
}

struct Base {
    repo: String,
    selection: ComparisonBase,
    comparison: Interest<SessionBase>,
}

struct TrackedBranch {
    scope: ScopeId,
    key: (String, Option<String>),
    mr: Interest<Option<MergeRequest>>,
    latest: Interest<Vec<Pipeline>>,
}

struct MrPipelines {
    project: Project,
    number: u64,
    head: String,
    list: Interest<Vec<Pipeline>>,
}

impl OverviewActivity {
    pub(super) fn new(cx: &mut Context<Overview>) -> Self {
        Self {
            repos: HashMap::new(),
            observed: HashMap::new(),
            _registries: [
                chat::observe_open(cx),
                proc::observe_runs(cx),
                live::observe_runs(cx),
                fixes::observe_runs(cx),
                cx.observe(&Messages::global(cx), |_, _, cx| cx.notify()),
                cx.observe(&Resources::global(cx), |_, _, cx| cx.notify()),
            ],
        }
    }

    pub(super) fn monitors(&self) -> &HashMap<String, MonitoredRepo> {
        &self.repos
    }

    pub(super) fn rows(
        &mut self,
        conductors: &HashSet<EntityId>,
        cx: &mut Context<Overview>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let workspace = Workspace::get(cx);
        let session = workspace.session_id();
        let Some(workspace) = workspace.id().filter(|_| session != MAIN) else {
            self.repos.clear();
            self.observed.clear();
            return (vec![], vec![]);
        };
        let repos = Workspace::get(cx).session_repos().to_vec();
        let in_session = |repo: &str| repos.iter().find(|r| r.path == repo);
        let chats = chat::open(cx)
            .into_iter()
            .filter(|(.., chat)| chat.read(cx).owned_by(workspace, session))
            .collect::<Vec<_>>();
        let chat_sessions: HashSet<_> = chats
            .iter()
            .filter_map(|(.., chat)| Some(chat.read(cx).current()?.read(cx).entry_id().to_owned()))
            .collect();
        let workers: Vec<_> = kernel::inbox::workers(Workspace::get(cx).scope().id(), cx)
            .filter(|s| {
                let run = s.read(cx);
                !chat_sessions.contains(run.entry_id())
                    && run
                        .who
                        .workset
                        .as_ref()
                        .is_some_and(|(ws, id)| ws == workspace && id == session)
            })
            .collect();
        let councils = live::all(cx);
        let fixes = fixes::all(cx).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        let mut needs = waiting_rows(false, cx);
        let mut running = vec![];
        let now = util::now();
        for (repo, n, entity) in chats {
            self.watch(&entity, &mut seen, cx);
            let chat = entity.read(cx);
            if chat.state(cx) == chat::State::Failed {
                needs.push(super::super::attention::failed_row(&entity, cx));
            }
            if conductors.contains(&entity.entity_id()) {
                continue;
            }
            let Some(s) = chat.current() else {
                continue;
            };
            if s.read(cx).is_worker() || !running_turn(s, cx) {
                continue;
            }
            let run = s.read(cx);
            let title = chat
                .topic(cx)
                .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
                .map_or_else(|| chat::label(&repo, cx), str::to_owned);
            let trailing = run
                .turn_began_ms()
                .map(|ms| format_elapsed(now, ms))
                .unwrap_or_else(|| "working".into());
            let tip = AgentTooltip {
                title: title.clone(),
                provider_model: Some(session_provider_model(run)),
                repo_branch: Some(chat::label(&repo, cx)),
                resources: run.resources(cx).map(|u| ui::format_usage(&u)),
                tokens_cost: format_tokens_cost(run.tokens, run.cost),
                started_at: run.turn_began_ms().map(format_started_at),
                detail: None,
            };
            running.push(compact_row(
                format!("overview.chat.{repo}.{n}"),
                title,
                trailing,
                Signal::Pulse,
                Some(tip),
                move |_, cx| chat::show_chat(&entity, cx),
                cx,
            ));
        }
        for s in workers {
            self.watch(&s, &mut seen, cx);
        }
        for council in councils {
            let c = council.read(cx);
            if in_session(&c.repo).is_none()
                || !matches!(c.phase, live::Phase::Preparing | live::Phase::Running)
            {
                continue;
            }
            self.watch(&council, &mut seen, cx);
            let sessions: Vec<_> = council
                .read(cx)
                .live
                .iter()
                .filter_map(|m| m.session.clone())
                .collect();
            for s in sessions {
                self.watch(&s, &mut seen, cx);
            }
        }
        for fix in fixes {
            let f = fix.read(cx);
            if in_session(&f.repo).is_none()
                || !matches!(f.phase, fixes::Phase::Making | fixes::Phase::Working)
            {
                continue;
            }
            self.watch(&fix, &mut seen, cx);
            let Some(s) = fix.read(cx).session.clone() else {
                continue;
            };
            self.watch(&s, &mut seen, cx);
            let f = fix.read(cx);
            if running_turn(&s, cx) {
                let run = s.read(cx);
                let title = f.task.clone();
                let trailing = run
                    .turn_began_ms()
                    .map(|ms| format_elapsed(now, ms))
                    .unwrap_or_else(|| "working".into());
                let tip = AgentTooltip {
                    title: title.clone(),
                    provider_model: Some(session_provider_model(run)),
                    repo_branch: Some(chat::label(&f.repo, cx)),
                    resources: run.resources(cx).map(|u| ui::format_usage(&u)),
                    tokens_cost: format_tokens_cost(run.tokens, run.cost),
                    started_at: run.turn_began_ms().map(format_started_at),
                    detail: Some("Fix agent".into()),
                };
                let (repo, task, round, id) = (
                    f.repo.clone(),
                    f.task.clone(),
                    f.run.clone(),
                    f.finding.clone(),
                );
                running.push(compact_row(
                    format!("overview.councilFinding.{repo}.{task}.{round}.{id}"),
                    title,
                    trailing,
                    Signal::Pulse,
                    Some(tip),
                    move |_, cx| crate::council::show_finding(&repo, &task, &round, Some(&id), cx),
                    cx,
                ));
            }
        }
        self.repos.retain(|r, _| in_session(r).is_some());
        for repo in &repos {
            let scope = Workspace::get(cx).scope().id();
            let processes = proc::runs_in(cx, scope, &repo.path).collect::<Vec<_>>();
            for p in processes {
                self.watch(&p, &mut seen, cx);
                let p = p.read(cx);
                if p.state == proc::State::Running {
                    let (path, name) = (p.repo.clone(), p.name.clone());
                    running.push(compact_row(
                        format!("overview.process.{}.{}", p.repo, p.name),
                        p.name.clone(),
                        repo.name.clone(),
                        Signal::Ready,
                        None,
                        move |w, cx| crate::processes::show_run(path.clone(), name.clone(), w, cx),
                        cx,
                    ));
                }
            }
            let monitor = self.repos.entry(repo.path.clone()).or_default();
            monitor.follow(repo, cx);
            monitor.findings(repo, &mut needs, Signal::Wait, cx);
            for (mr, p) in monitor.failed(cx) {
                let Ok(url) = url::Url::parse(&p.web_url) else {
                    continue;
                };
                if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
                    continue;
                }
                let repo = repo.path.clone();
                let (number, pipeline) = (mr.number, p.id);
                let sign = if matches!(mr.provider, Provider::Gitlab | Provider::GitlabSelfHosted) {
                    '!'
                } else {
                    '#'
                };
                needs.push(row(
                    format!("overview.pipeline.{repo}.{number}.{pipeline}"),
                    format!("Pipeline #{pipeline} failed"),
                    format!(
                        "{} · {sign}{number} {}",
                        chat::label(&repo, cx),
                        util::first_line(&mr.title)
                    ),
                    Signal::Fail,
                    None,
                    move |_, cx| cx.open_url(url.as_str()),
                    cx,
                ));
            }
        }
        self.observed.retain(|id, _| seen.contains(id));
        (needs, running)
    }

    fn watch<T: 'static>(
        &mut self,
        entity: &Entity<T>,
        seen: &mut HashSet<EntityId>,
        cx: &mut Context<Overview>,
    ) {
        let id = entity.entity_id();
        seen.insert(id);
        self.observed
            .entry(id)
            .or_insert_with(|| cx.observe(entity, |_, _, cx| cx.notify()));
    }
}

impl MonitoredRepo {
    fn follow(&mut self, repo: &RepoInfo, cx: &mut Context<Overview>) {
        if self.rounds.is_none() {
            self.rounds = Some(Interest::shared_view(council::rounds(cx, &repo.path), cx));
        }
        let workspace = Workspace::get(cx);
        let member = workspace
            .sessions()
            .iter()
            .find(|set| set.id == workspace.session_id())
            .and_then(|set| set.members.iter().find(|m| m.path == repo.path))
            .map(|m| (m, m.base_ref()));
        match member {
            Some((m, selection))
                if self
                    .base
                    .as_ref()
                    .is_none_or(|b| b.repo != m.repo || b.selection != selection) =>
            {
                let m = m.clone();
                self.base = Some(Base {
                    comparison: Interest::view(workset::compare_base(cx, &m), cx),
                    repo: m.repo,
                    selection,
                });
            }
            Some(_) => {}
            None => self.base = None,
        }
        let merge_base = self
            .base(cx)
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref()?.comparison.as_ref().ok())
            .map(|c| c.merge_base.clone());
        if self.commits.as_ref().map(|(mb, _)| mb) != merge_base.as_ref() {
            self.commits = merge_base.map(|mb| {
                let r = workset::commits_ahead(cx, &repo.path, &mb);
                (mb, Interest::view(r, cx))
            });
        }
        let key = (|| {
            let status = Repo::get(cx, &repo.path)?.status()?;
            let (branch, upstream) = (status.branch.as_ref()?, status.upstream.as_ref()?);
            Some((format!("{branch}\0{upstream}"), status.head.clone()))
        })();
        let scope = Workspace::get(cx).scope().clone();
        if self.branch.as_ref().map(|b| (&b.scope, &b.key))
            != key.as_ref().map(|key| (scope.id(), key))
        {
            self.branch = key.map(|key| {
                let mr = forge::current_mr(cx, scope.clone(), &repo.path, &key.0);
                let latest = forge::pipelines(cx, scope.clone(), &repo.path, None, false);
                TrackedBranch {
                    scope: scope.id().clone(),
                    key,
                    mr: Interest::view(mr, cx),
                    latest: Interest::shared_view(latest, cx),
                }
            });
            self.pipelines = None;
        }
        self.pipelines = match self.mr(cx).flatten() {
            Some(mr)
                if self.pipelines.as_ref().is_none_or(|p| {
                    p.number != mr.number || p.project != mr.target_project || p.head != mr.head_sha
                }) =>
            {
                let (number, project, head) =
                    (mr.number, mr.target_project.clone(), mr.head_sha.clone());
                let resource = forge::pipelines(cx, scope, &repo.path, Some(number), false);
                let list = if self.pipelines.as_ref().is_some_and(|p| p.number == number) {
                    Interest::view(resource, cx)
                } else {
                    Interest::shared_view(resource, cx)
                };
                Some(MrPipelines {
                    project,
                    number,
                    head,
                    list,
                })
            }
            Some(_) => self.pipelines.take(),
            None => None,
        };
    }

    pub(super) fn base<'a>(&self, cx: &'a App) -> Option<&'a Resource<SessionBase>> {
        self.base.as_ref()?.comparison.loaded(cx)
    }

    pub(super) fn commits<'a>(&self, cx: &'a App) -> Option<&'a [CommitSummary]> {
        let r = self.commits.as_ref()?.1.loaded(cx)?;
        r.value.as_deref().filter(|_| r.error.is_none())
    }

    pub(super) fn rounds<'a>(&self, cx: &'a App) -> Option<&'a council::Rounds> {
        let r = self.rounds.as_ref()?.loaded(cx)?;
        r.value.as_ref().filter(|_| r.error.is_none())
    }

    pub(super) fn mr_lookup<'a>(&self, cx: &'a App) -> Option<&'a Resource<Option<MergeRequest>>> {
        self.branch.as_ref()?.mr.loaded(cx)
    }

    pub(super) fn mr<'a>(&self, cx: &'a App) -> Option<Option<&'a MergeRequest>> {
        let r = self.mr_lookup(cx)?;
        let value = r.value.as_ref().filter(|_| r.error.is_none())?;
        Some(value.as_ref().filter(|m| m.state == MrState::Open))
    }

    pub(super) fn latest<'a>(&self, cx: &'a App) -> Option<&'a Resource<Vec<Pipeline>>> {
        Some(self.branch.as_ref()?.latest.read(cx))
    }

    fn failed<'a>(&self, cx: &'a App) -> Vec<(&'a MergeRequest, &'a Pipeline)> {
        let Some(mr) = self.mr(cx).flatten() else {
            return Vec::new();
        };
        let Some(runs) = self
            .pipelines
            .as_ref()
            .and_then(|p| p.list.loaded(cx))
            .filter(|r| r.error.is_none())
            .and_then(|r| r.value.as_ref())
        else {
            return Vec::new();
        };
        failed_pipelines(&mr.head_sha, &mr.source_project, &mr.target_project, runs)
            .into_iter()
            .map(|p| (mr, p))
            .collect()
    }

    fn findings(&self, repo: &RepoInfo, needs: &mut Vec<AnyElement>, signal: Signal, cx: &App) {
        let Some(r) = self.rounds.as_ref().and_then(|rounds| rounds.loaded(cx)) else {
            return;
        };
        let Some(rounds) = r.value.as_ref().filter(|_| r.error.is_none()) else {
            return;
        };
        let session = Workspace::get(cx).session_id();
        let branch = Repo::get(cx, &repo.path)
            .and_then(Repo::status)
            .and_then(|s| s.branch.as_deref());
        let mr = self.mr(cx).flatten();
        for (task, entry) in &rounds.tasks {
            let Some(track) = entry.track.as_ref().filter(|t| !t.running) else {
                continue;
            };
            let Some(round) = track.rounds.last() else {
                continue;
            };
            let relevant = |round: &String| {
                rounds.belongs_to(task, round, &repo.path, Some(session), cx)
                    && rounds
                        .records
                        .get(&(task.clone(), round.clone()))
                        .and_then(|r| r.started.as_ref())
                        .is_some_and(|s| on_subject(&s.subject, branch, mr))
            };
            if !relevant(round) {
                continue;
            }
            for thread in track
                .gating()
                .filter(|t| t.fate == Fate::Open && track.complete)
            {
                let point =
                    track
                        .rounds
                        .iter()
                        .zip(&thread.marks)
                        .rev()
                        .find_map(|(round, mark)| {
                            let id = mark.as_ref()?.finding()?;
                            relevant(round).then_some((round, id))
                        });
                let Some((round, id)) = point else { continue };
                if fixes::find(cx, [&repo.path, task, round, id])
                    .is_some_and(|f| f.read(cx).phase.active())
                {
                    continue;
                }
                needs.push(finding_row(
                    [&repo.path, task, round, id],
                    "Council review blocked",
                    thread.title.clone(),
                    signal,
                    cx,
                ));
            }
        }
    }
}

pub(super) fn waiting_rows(global: bool, cx: &App) -> Vec<AnyElement> {
    Waiting::get(cx)
        .entries()
        .filter(|e| global || crate::waiting::here(e, cx))
        .map(|e| {
            let (label, detail, signal) = crate::waiting::label(e, cx);
            let resources = match &e.kind {
                Kind::Ask { session, .. } if !global => {
                    session.upgrade().and_then(|s| s.read(cx).resources(cx))
                }
                _ => None,
            };
            let entry = e.clone();
            row(
                crate::waiting::key(e),
                label.into(),
                detail,
                signal,
                resources,
                move |_, cx| crate::waiting::open(&entry, cx),
                cx,
            )
        })
        .collect()
}

fn running_turn(session: &Entity<Session>, cx: &App) -> bool {
    session.read(cx).is_working() && !Waiting::get(cx).has_ask(session.entity_id())
}

fn on_subject(s: &Subject, branch: Option<&str>, mr: Option<&MergeRequest>) -> bool {
    match &s.of {
        Of::Branch => !s.remote && branch == Some(&s.branch),
        Of::Mr { number, url, .. } => mr.is_some_and(|m| m.number == *number && m.web_url == *url),
        _ => false,
    }
}

fn failed_pipelines<'a>(
    head: &str,
    source: &Project,
    target: &Project,
    pipelines: &'a [Pipeline],
) -> Vec<&'a Pipeline> {
    let mut newest = HashMap::new();
    for p in pipelines.iter().filter(|p| {
        !head.is_empty() && p.sha == head && (&p.project == target || &p.project == source)
    }) {
        // GitHub runs each workflow independently. GitLab returns whole MR pipelines.
        let workflow = p.workflow_id.map(|id| (&p.project.path, id));
        let run = newest.entry(workflow).or_insert(p);
        if (p.created, p.id) > (run.created, run.id) {
            *run = p;
        }
    }
    let mut failed = newest
        .into_values()
        .filter(|p| p.status == PipelineStatus::Failed)
        .collect::<Vec<_>>();
    failed.sort_by_key(|p| std::cmp::Reverse((p.created, p.id)));
    failed
}

fn finding_row(
    [repo, task, round, id]: [&str; 4],
    label: &str,
    title: String,
    signal: Signal,
    cx: &App,
) -> AnyElement {
    let detail = format!("{} · {title}", chat::label(repo, cx));
    let key = format!("overview.councilFinding.{repo}.{task}.{round}.{id}");
    let [repo, task, round, id] = [repo, task, round, id].map(str::to_owned);
    row(
        key,
        label.into(),
        detail,
        signal,
        None,
        move |_, cx| crate::council::show_finding(&repo, &task, &round, Some(&id), cx),
        cx,
    )
}

fn compact_row(
    id: String,
    label: String,
    trailing: String,
    signal: Signal,
    tooltip: Option<AgentTooltip>,
    open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let mut el = ui::pressable(SharedString::from(id))
        .test_support()
        .role(Role::Button)
        .tab_index(0)
        .aria_label(format!("{label} · {trailing}"))
        .w_full()
        .min_w_0()
        .h(room_size::row())
        .gap(space::SM)
        .px(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .on_hint_click(move |_, w, cx| open(w, cx))
        .child(div().flex_none().child(ui::signal_dot(signal, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::small())
                .text_color(t.fg)
                .child(label),
        )
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(trailing),
        );
    if let Some(tip) = tooltip {
        el = el.tooltip(move |w, cx| board::render_agent_tooltip(&tip, w, cx));
    }
    el.into_any_element()
}

fn row(
    id: String,
    label: String,
    detail: String,
    signal: Signal,
    resources: Option<Usage>,
    open: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let tip = resources.map(|u| AgentTooltip {
        title: label.clone(),
        provider_model: None,
        repo_branch: None,
        resources: Some(ui::format_usage(&u)),
        tokens_cost: None,
        started_at: None,
        detail: Some(detail.clone()),
    });
    let mut el = ui::card_button(SharedString::from(id), cx)
        .test_support()
        .role(Role::Button)
        .aria_label(format!("{label} · {detail}"))
        .cursor_pointer()
        .w_full()
        .min_w_0()
        .gap(space::SM)
        .px(space::SM)
        .py(space::XS)
        .child(ui::signal_dot(signal, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(label),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(detail),
                ),
        )
        .child(
            div()
                .flex_none()
                .text_color(t.muted)
                .child(Icon::Chevron.size(theme::control::SMALL_ICON)),
        )
        .on_hint_click(move |_, w, cx| open(w, cx));
    if let Some(tip) = tip {
        el = el.tooltip(move |w, cx| board::render_agent_tooltip(&tip, w, cx));
    }
    el.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_ci_requires_the_mr_head_and_project_and_clears_after_a_newer_run() {
        let project = |path: &str| Project {
            host: "forge.example".into(),
            path: path.into(),
        };
        let (source, target, unrelated) = (
            project("fork/app"),
            project("org/app"),
            project("other/app"),
        );
        let pipeline = |id, project: &Project, sha: &str, status| Pipeline {
            id,
            workflow_id: None,
            project: project.clone(),
            status,
            ref_: "topic".into(),
            sha: sha.into(),
            source: "push".into(),
            created: 0,
            started: None,
            finished: None,
            web_url: format!("https://forge.example/pipelines/{id}"),
            cancellable: false,
            retryable: true,
        };
        let mut pipelines = vec![
            pipeline(1, &target, "before", PipelineStatus::Failed),
            pipeline(2, &unrelated, "head", PipelineStatus::Failed),
        ];
        let failed = |pipelines: &[Pipeline]| {
            failed_pipelines("head", &source, &target, pipelines)
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert!(failed(&pipelines).is_empty());
        pipelines.push(pipeline(3, &source, "head", PipelineStatus::Failed));
        assert_eq!(failed(&pipelines), [3]);
        pipelines.push(pipeline(4, &target, "head", PipelineStatus::Success));
        assert!(failed(&pipelines).is_empty());
        pipelines[2].workflow_id = Some(21);
        pipelines[3].workflow_id = Some(57);
        assert_eq!(failed(&pipelines), [3]);
        pipelines.push(Pipeline {
            workflow_id: Some(21),
            ..pipeline(5, &source, "head", PipelineStatus::Success)
        });
        assert!(failed(&pipelines).is_empty());
    }

    #[test]
    fn council_subject_must_match_branch_and_not_be_remote() {
        let mut s = Subject {
            repo: "/worktrees/topic".into(),
            branch: "topic".into(),
            remote: false,
            base: "main".into(),
            base_sha: "base".into(),
            head_sha: "head".into(),
            of: Of::Branch,
        };
        assert!(on_subject(&s, Some("topic"), None));
        assert!(!on_subject(&s, Some("elsewhere"), None));
        s.remote = true;
        assert!(!on_subject(&s, Some("topic"), None));
    }
}
