use std::collections::{BTreeMap, BTreeSet, HashMap};

use detached_core::adapters::{PROVIDERS, Provider};
use detached_core::backend::{Kind, Past, Spec, Update};
use detached_core::git::worktree::Cleanup;
use detached_core::sessions::{MAIN, MemberState, Plan, Stage, Tree, Workset, older_than};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, prelude::FluentBuilder,
};

use crate::dock::{self, DocKind};
use kernel::activity::Activity;
use kernel::calls::{ArchiveHistory, EditSession, InspectWorktrees, RunWorkset, Scope};
use kernel::doc::Doc;
use kernel::resource::Interest;
use kernel::session::Item;
use kernel::settings::Settings;
use kernel::workset::Change;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::screen::{self, Row, Screen};
use ui::{self, GAP, segmented, space, text, theme};

pub const SCREEN_ID: &str = "archive.screen";

pub(super) struct ArchiveDocs;

impl DocKind for ArchiveDocs {
    fn view(&self, doc: &mut Doc, _: bool, window: &mut Window, cx: &mut App) -> AnyView {
        if let Doc::PastChat {
            repo,
            provider,
            id,
            title,
        } = doc
        {
            let (repo, id, title) = (repo.clone(), id.clone(), title.clone());
            let provider = crate::chat::provider(provider);
            cx.new(|cx| Transcript::new(repo, provider, id, title, cx))
                .into()
        } else {
            cx.new(|cx| Archive::new(window, cx)).into()
        }
    }

    fn id(&self, doc: &Doc) -> SharedString {
        match doc {
            Doc::PastChat { id, .. } => format!("archive.chat.{id}").into(),
            _ => "archive.tab".into(),
        }
    }

    fn category(&self, doc: &Doc) -> &'static str {
        match doc {
            Doc::PastChat { .. } => "chats",
            _ => "code",
        }
    }

    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        match doc {
            Doc::PastChat { title, .. } => title.clone().into(),
            _ => "Archive".into(),
        }
    }
}

pub(super) fn open_session(id: &str, window: &mut Window, cx: &mut App) {
    if let Some(view) = dock::open_doc_view(Doc::SessionArchive, window, cx)
        && let Ok(view) = view.downcast::<Archive>()
    {
        view.update(cx, |archive, cx| {
            if !archive.filter.read(cx).value().is_empty() {
                archive
                    .filter
                    .update(cx, |input, cx| input.set_value("", window, cx));
                archive.expanded.clear();
            }
            archive.confirm_clear = false;
            archive.expanded.insert(id.to_owned());
            cx.notify();
        });
    }
}

struct Archive {
    scope: Scope,
    folders: Vec<String>,
    past: Vec<(&'static str, Interest<ArchiveHistory>)>,
    archived: Vec<Workset>,
    expanded: BTreeSet<String>,
    filter: Entity<InputState>,
    _filter: Subscription,
    summaries: HashMap<String, (String, usize)>,
    _inspect: Option<gpui_kit::Task<()>>,
    category: Option<&'static str>,
    confirm_clear: bool,
    clearing: bool,
    days: Entity<InputState>,
    _days: Subscription,
    sheet: Option<BulkSheet>,
    _workspace: Subscription,
    _settings: Subscription,
}

struct BulkSheet {
    kind: BulkKind,
    _task: gpui_kit::Task<()>,
}

enum BulkKind {
    Delete(Option<Vec<Plan>>),
    RemoveWorktrees(Option<Vec<WorktreePlan>>),
}

struct WorktreePlan {
    id: String,
    name: String,
    rows: InspectWorktrees,
}

impl BulkKind {
    fn overlay_id(&self) -> &'static str {
        match self {
            Self::Delete(_) => "archive.delete",
            Self::RemoveWorktrees(_) => "archive.removeWorktrees",
        }
    }
}

impl Archive {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let days = cx.new(|cx| InputState::new(window, cx).placeholder("days"));
        days.update(cx, |input, cx| input.set_value("30", window, cx));
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Filter archive")
                .clean_on_escape()
        });
        let mut view = Self {
            scope: Workspace::get(cx).scope().clone(),
            folders: vec![],
            past: vec![],
            archived: vec![],
            expanded: BTreeSet::new(),
            _filter: cx.subscribe(&filter, |s, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    s.confirm_clear = false;
                    s.expanded.clear();
                    cx.notify();
                }
            }),
            filter,
            summaries: HashMap::new(),
            _inspect: None,
            category: None,
            confirm_clear: false,
            clearing: false,
            _days: cx.subscribe(&days, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
            days,
            sheet: None,
            _workspace: Workspace::observe(cx, Self::sync),
            _settings: cx.observe(&Settings::global(cx), |view, _, cx| view.sync(cx)),
        };
        view.sync(cx);
        view
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        if self.scope.id() != w.scope().id() {
            return;
        }
        let mut archived: Vec<_> = w
            .sessions()
            .iter()
            .filter(|s| s.archived.is_some())
            .cloned()
            .collect();
        archived.sort_by_key(|s| (std::cmp::Reverse(s.archived), s.name.clone()));
        let changed = self.archived != archived;
        if changed {
            self.archived.clone_from(&archived);
            self.expanded
                .retain(|id| archived.iter().any(|s| &s.id == id));
            self.summaries
                .retain(|id, _| archived.iter().any(|s| &s.id == id));
            let scope = self.scope.clone();
            self._inspect = Some(cx.spawn(async move |this, cx| {
                for set in archived {
                    let task = cx.update(|cx| scope.inspect_worktrees(cx, set.id.clone()));
                    let description = match task.await {
                        Ok(rows) => summary(&set, &rows),
                        Err(e) => (format!("Could not check worktrees: {e}"), 0),
                    };
                    _ = this.update(cx, |view, cx| {
                        view.summaries.insert(set.id, description);
                        cx.notify();
                    });
                }
            }));
        }
        if !self.scope.id().workspace.is_empty() {
            let folders = Settings::in_scope(cx, self.scope.id())
                .into_iter()
                .flat_map(|s| &s.workspaces)
                .find(|ws| ws.id == self.scope.id().workspace)
                .into_iter()
                .flat_map(|ws| ws.folders.iter());
            let places: BTreeSet<_> = w
                .repos()
                .iter()
                .map(|r| &r.path)
                .chain(folders)
                .chain(
                    w.sessions()
                        .iter()
                        .flat_map(|s| s.members.iter().map(|m| &m.path)),
                )
                .cloned()
                .collect();
            let folders: Vec<_> = places.into_iter().collect();
            if changed || self.folders != folders || self.past.is_empty() {
                let archived: BTreeMap<_, Vec<_>> = self
                    .archived
                    .iter()
                    .map(|s| {
                        (
                            s.id.clone(),
                            s.members.iter().map(|m| m.path.clone()).collect(),
                        )
                    })
                    .collect();
                self.past = PROVIDERS
                    .iter()
                    .map(|provider| {
                        let folders = folders.clone();
                        let archived = archived.clone();
                        let past = kernel::resource::named_for_view(
                            cx,
                            self.scope.clone(),
                            format!("chat.archive:{}:{folders:?}:{archived:?}", provider.id),
                            kernel::session::history_policy(),
                            vec![kernel::resource::On::ChatHistory],
                            move |scope, cx| {
                                scope.chat_archive(
                                    cx,
                                    provider.id.into(),
                                    folders.clone(),
                                    archived.clone(),
                                )
                            },
                        );
                        (provider.id, Interest::view(past, cx))
                    })
                    .collect();
                self.folders = folders;
            }
        }
        cx.notify();
    }

    fn open_sheet(
        &mut self,
        id: &'static str,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let archive = cx.entity();
        let body_archive = archive.clone();
        let footer_archive = archive.clone();
        let primary_archive = archive.clone();
        let close_archive = archive.clone();
        let layer = ui::Layer::new(
            id,
            title,
            ui::overlay::Kind::sheet(ui::overlay::size::SHEET),
            move |_, cx| body_archive.read(cx).render_sheet_body(cx),
        )
        .watch(&archive)
        .footer(move |_, cx| footer_archive.update(cx, |this, cx| this.render_sheet_footer(cx)))
        .primary(move |w, cx| primary_archive.update(cx, |this, cx| this.confirm_sheet(w, cx)))
        .on_close(move |_, cx| {
            close_archive.update(cx, |this, cx| {
                this.sheet = None;
                cx.notify();
            })
        });
        if crate::shell::overlay_active(window, cx).as_deref() == Some(id) {
            crate::shell::replace_overlay(layer, window, cx);
        } else {
            crate::shell::open_overlay(layer, window, cx);
        }
        cx.notify();
    }

    fn fail_sheet(&mut self, id: &str, error: String, window: &mut Window, cx: &mut Context<Self>) {
        self.sheet = None;
        if crate::shell::overlay_active(window, cx).as_deref() == Some(id) {
            crate::shell::close_overlay(window, cx);
        }
        Activity::global(cx).update(cx, |a, cx| a.say(error, true, cx));
    }

    fn preview_delete(
        &mut self,
        title: String,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.scope.is_connected() {
            return;
        }
        let task = self.scope.preview_delete(cx, ids);
        let _task = cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            _ = this.update_in(cx, |s, window, cx| {
                match (result, s.sheet.as_mut().map(|b| &mut b.kind)) {
                    (Ok(plans), Some(BulkKind::Delete(slot))) => *slot = Some(plans),
                    (Err(e), _) => s.fail_sheet("archive.delete", e.to_string(), window, cx),
                    _ => {}
                }
                cx.notify();
            });
        });
        self.sheet = Some(BulkSheet {
            kind: BulkKind::Delete(None),
            _task,
        });
        self.open_sheet("archive.delete", title, window, cx);
    }

    fn preview_remove_worktrees(
        &mut self,
        title: String,
        sets: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.scope.is_connected() {
            return;
        }
        let scope = self.scope.clone();
        let _task = cx.spawn_in(window, async move |this, cx| {
            let mut plans = Vec::new();
            let mut error = None;
            for (id, name) in sets {
                let Ok(task) = cx.update(|_, cx| scope.inspect_worktrees(cx, id.clone())) else {
                    return;
                };
                match task.await {
                    Ok(rows) if !rows.is_empty() => plans.push(WorktreePlan { id, name, rows }),
                    Ok(_) => {}
                    Err(e) => {
                        error = Some(e);
                        break;
                    }
                }
            }
            _ = this.update_in(cx, |s, window, cx| {
                match (error, s.sheet.as_mut().map(|b| &mut b.kind)) {
                    (None, Some(BulkKind::RemoveWorktrees(slot))) => *slot = Some(plans),
                    (Some(e), _) => {
                        s.fail_sheet("archive.removeWorktrees", e.to_string(), window, cx)
                    }
                    _ => {}
                }
                cx.notify();
            });
        });
        self.sheet = Some(BulkSheet {
            kind: BulkKind::RemoveWorktrees(None),
            _task,
        });
        self.open_sheet("archive.removeWorktrees", title, window, cx);
    }

    fn render_sheet_body(&self, cx: &App) -> gpui_kit::AnyElement {
        let t = theme(cx);
        let Some(sheet) = &self.sheet else {
            return div().into_any_element();
        };
        let mut panel = div()
            .id(sheet.kind.overlay_id())
            .test_support()
            .flex()
            .flex_col()
            .gap(GAP)
            .p(ui::space::XL);
        let mut line_index = 0usize;
        let mut make_line = |text: String| {
            let id = ("archive.sheet.line", line_index);
            line_index += 1;
            div()
                .id(id)
                .test_support()
                .aria_label(text.clone())
                .text_color(t.muted)
                .text_size(text::small())
                .child(text)
        };
        let mut group = |name: &str, lines: Vec<String>| {
            let rows: Vec<_> = lines.into_iter().map(&mut make_line).collect();
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.to_owned()),
                )
                .children(rows)
        };
        panel = match &sheet.kind {
            BulkKind::Delete(None) | BulkKind::RemoveWorktrees(None) => {
                panel.child(div().text_color(t.muted).child("Checking worktrees…"))
            }
            BulkKind::Delete(Some(plans)) if plans.is_empty() => {
                panel.child(div().text_color(t.muted).child("Nothing to delete."))
            }
            BulkKind::Delete(Some(plans)) => {
                let groups: Vec<_> = plans
                    .iter()
                    .map(|p| group(&p.name, plan_lines(p)))
                    .collect();
                panel.children(groups)
            }
            BulkKind::RemoveWorktrees(Some(plans)) if plans.is_empty() => {
                panel.child(div().text_color(t.muted).child("No worktrees to remove."))
            }
            BulkKind::RemoveWorktrees(Some(plans)) => {
                let note = if clean_worktree_count(plans) > 0 {
                    "Sessions, chats and branches stay."
                } else {
                    "No clean worktrees to remove."
                };
                let groups: Vec<_> = plans
                    .iter()
                    .map(|p| group(&p.name, worktree_lines(&p.rows)))
                    .collect();
                panel.children(groups).child(make_line(note.into()))
            }
        };
        panel.into_any_element()
    }

    fn render_sheet_footer(&self, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        let Some(sheet) = &self.sheet else {
            return div().into_any_element();
        };
        let (cancel_id, confirm) = match &sheet.kind {
            BulkKind::Delete(plans) => (
                "sessions.archive.delete.cancel",
                plans
                    .as_ref()
                    .is_some_and(|p| !p.is_empty())
                    .then(|| ("sessions.archive.delete.confirm", "Delete".to_owned())),
            ),
            BulkKind::RemoveWorktrees(plans) => {
                let count = plans.as_deref().map_or(0, clean_worktree_count);
                let label = if count == 1 {
                    "Remove 1 worktree".into()
                } else {
                    format!("Remove {count} worktrees")
                };
                (
                    "sessions.archive.removeAll.cancel",
                    (count > 0).then_some(("sessions.archive.removeAll.confirm", label)),
                )
            }
        };
        div()
            .px(ui::space::XL)
            .py(ui::space::LG)
            .flex()
            .flex_wrap()
            .justify_end()
            .gap(GAP)
            .child(
                ui::quiet_button(cancel_id, "Cancel", cx)
                    .test_support()
                    .on_hint_click(cx.listener(|s, _, window, cx| {
                        s.sheet = None;
                        crate::shell::close_overlay(window, cx);
                        cx.notify();
                    })),
            )
            .when_some(confirm, |row, (confirm_id, label)| {
                row.child(
                    ui::danger_button(confirm_id, label, cx)
                        .test_support()
                        .on_hint_click(cx.listener(|s, _, window, cx| s.confirm_sheet(window, cx))),
                )
            })
            .into_any_element()
    }

    fn older_than(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(n) = self.days.read(cx).value().trim().parse::<i64>() else {
            return;
        };
        let ids = older_than(&self.archived, n, detached_core::os::now());
        self.preview_delete(
            format!("Delete archived sessions older than {n} days?"),
            ids,
            window,
            cx,
        );
    }

    fn confirm_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = match self.sheet.as_ref().map(|b| &b.kind) {
            Some(BulkKind::Delete(Some(plans))) => !plans.is_empty(),
            Some(BulkKind::RemoveWorktrees(Some(plans))) => clean_worktree_count(plans) > 0,
            _ => false,
        };
        if !ready {
            return;
        }
        let Some(sheet) = self.sheet.take() else {
            return;
        };
        if crate::shell::overlay_active(window, cx).as_deref() == Some(sheet.kind.overlay_id()) {
            crate::shell::close_overlay(window, cx);
        }
        match sheet.kind {
            BulkKind::Delete(Some(plans)) => {
                let task = self.scope.edit_session(
                    cx,
                    EditSession::Delete(plans.into_iter().map(|p| p.id).collect()),
                );
                kernel::spawn(cx, async move |cx| {
                    if let Err(e) = task.await {
                        cx.update(|cx| {
                            Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx))
                        });
                    }
                })
                .detach();
            }
            BulkKind::RemoveWorktrees(Some(plans)) => {
                let scope = self.scope.clone();
                kernel::spawn(cx, async move |cx| {
                    for WorktreePlan { id, rows, .. } in plans {
                        let expected: Vec<_> = rows
                            .into_iter()
                            .filter_map(|(m, r)| r.as_ref().is_ok_and(Cleanup::clean).then_some(m))
                            .collect();
                        if expected.is_empty() {
                            continue;
                        }
                        let repos: Vec<_> = expected.iter().map(|m| m.repo.clone()).collect();
                        let tag = detached_core::backend::random();
                        let task = cx.update(|cx| {
                            scope.run_workset(
                                cx,
                                tag,
                                RunWorkset::Change {
                                    id,
                                    repos: repos.clone(),
                                    action: Change::Remove {
                                        force: false,
                                        drop_member: false,
                                        expected,
                                    },
                                },
                            )
                        });
                        let errors: Vec<_> = match task.await {
                            Ok(outcome) => outcome
                                .error
                                .into_iter()
                                .chain(outcome.set.members.into_iter().filter_map(|m| {
                                    repos.contains(&m.repo).then_some(m.error).flatten()
                                }))
                                .collect(),
                            Err(e) => vec![e.to_string()],
                        };
                        if !errors.is_empty() {
                            cx.update(|cx| {
                                Activity::global(cx).update(cx, |a, cx| {
                                    for e in errors {
                                        a.say(e, true, cx);
                                    }
                                })
                            });
                        }
                    }
                })
                .detach();
            }
            _ => {}
        }
        cx.notify();
    }

    fn clear(
        &mut self,
        chats: Vec<(&'static Provider, String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.scope.is_connected() || self.clearing || chats.is_empty() {
            return;
        }
        self.clearing = true;
        self.confirm_clear = false;
        let scope = self.scope.clone();
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            for (provider, repo, id) in chats {
                let task = this.update(cx, |_, cx| {
                    if scope.id().is_local() {
                        kernel::session::delete(
                            Spec::new(provider, &repo, Kind::Chat),
                            id.clone(),
                            cx,
                        )
                    } else {
                        scope.edit_chat_history(
                            cx,
                            kernel::calls::HistoryEdit {
                                provider: provider.id.into(),
                                repo: repo.clone(),
                                id: id.clone(),
                                archived: None,
                            },
                        )
                    }
                });
                let Ok(task) = task else { break };
                let result = task.await;
                _ = this.update_in(cx, |_, window, cx| match result {
                    Ok(())
                        if scope.id().is_local()
                            && Workspace::get(cx).scope().id() == scope.id() =>
                    {
                        crate::chat::forget(&id, cx);
                        dock::close_docs(
                            |doc| {
                                matches!(doc, Doc::PastChat { provider: p, id: i, .. }
                            if p == provider.id && i == &id)
                            },
                            window,
                            cx,
                        );
                    }
                    Ok(()) => {}
                    Err(e) => {
                        Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx))
                    }
                });
            }
            _ = this.update(cx, |s, cx| {
                s.clearing = false;
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn summary(set: &Workset, rows: &InspectWorktrees) -> (String, usize) {
    let kept: Vec<_> = rows.iter().filter_map(|(_, p)| p.as_ref().ok()).collect();
    if rows.iter().any(|(member, status)| {
        status.is_err()
            && set
                .members
                .iter()
                .any(|m| m.repo == member.repo && m.state != MemberState::Missing)
    }) {
        return (
            format!("Could not inspect every worktree · {} found", kept.len()),
            kept.len(),
        );
    }
    let label = match kept.as_slice() {
        [] => "No worktrees · chats and branches kept".into(),
        [one] => format!("1 worktree kept · {}", super::provision::cleanup_text(one)),
        many if many.iter().all(|p| p.clean()) => {
            let ignored: usize = many.iter().map(|p| p.ignored.len()).sum();
            if ignored > 0 {
                format!(
                    "{} worktrees kept · clean · {}",
                    many.len(),
                    ignored_label(ignored)
                )
            } else {
                format!("{} worktrees kept · clean", many.len())
            }
        }
        many => {
            let changed = many.iter().map(|p| p.changes + p.untracked).sum::<usize>();
            let ignored = many.iter().map(|p| p.ignored.len()).sum::<usize>();
            format!(
                "{} worktrees kept · {changed} changed files · {}",
                many.len(),
                ignored_label(ignored)
            )
        }
    };
    (label, kept.len())
}

fn ignored_label(n: usize) -> String {
    format!("{n} ignored {}", if n == 1 { "path" } else { "paths" })
}

fn clean_worktree_count(plans: &[WorktreePlan]) -> usize {
    plans
        .iter()
        .flat_map(|p| p.rows.iter())
        .filter(|(_, r)| r.as_ref().is_ok_and(Cleanup::clean))
        .count()
}

fn worktree_lines(rows: &InspectWorktrees) -> Vec<String> {
    rows.iter()
        .map(|(m, result)| {
            let repo = crate::util::folder_name(&m.repo);
            let status = match result {
                Ok(c) if c.clean() => {
                    if c.ignored.is_empty() {
                        "worktree removed".into()
                    } else {
                        format!("worktree removed ({})", ignored_label(c.ignored.len()))
                    }
                }
                Ok(c) => format!("worktree kept ({})", super::provision::cleanup_text(c)),
                Err(e) => format!("worktree kept ({e})"),
            };
            format!("{repo}: {status}")
        })
        .collect()
}

fn plan_lines(plan: &Plan) -> Vec<String> {
    let mut lines: Vec<_> = plan
        .rows
        .iter()
        .map(|r| {
            let repo = crate::util::folder_name(&r.repo);
            let tree = match &r.tree {
                Tree::Gone => "no worktree".into(),
                Tree::Clean if r.ignored > 0 => {
                    format!("worktree removed ({})", ignored_label(r.ignored))
                }
                Tree::Clean => "worktree removed".into(),
                Tree::Kept(why) => format!("worktree kept ({why})"),
            };
            let branch = match &r.branch {
                Some(b) if r.merged && !matches!(r.tree, Tree::Kept(_)) => {
                    format!(" · branch {b} deleted")
                }
                Some(b) if r.merged => format!(" · branch {b} kept (worktree stays)"),
                Some(b) => format!(" · branch {b} kept (not merged)"),
                None => String::new(),
            };
            format!("{repo}: {tree}{branch}")
        })
        .collect();
    lines.push(if plan.keeps_record() {
        "Chats and record kept: a worktree stays".into()
    } else {
        "Chats and record deleted".into()
    });
    lines
}

fn chat_rows(chats: &[&Past], index: &mut usize, cx: &App) -> impl IntoElement {
    let mut rows = div().flex().flex_col();
    for past in chats {
        let Some(repo) = &past.cwd else { continue };
        let provider = crate::chat::provider(&past.provider);
        let doc = Doc::PastChat {
            repo: repo.clone(),
            provider: past.provider.clone(),
            id: past.id.clone(),
            title: past.title.clone(),
        };
        let meta = format!("{} · {}", crate::chat::label(repo, cx), provider.name);
        let meta_tip = meta.clone();
        rows = rows.child(
            ui::row(("archive.pastChat", *index), false, cx)
                .test_support()
                .role(gpui_kit::Role::Button)
                .tab_index(0)
                .aria_label(past.title.clone())
                .gap(GAP)
                .p(GAP)
                .when(past.owned, |row| {
                    let edit = kernel::calls::HistoryEdit {
                        provider: past.provider.clone(),
                        repo: repo.clone(),
                        id: past.id.clone(),
                        archived: Some(!past.archived()),
                    };
                    row.on_context_menu(move |cx| {
                        crate::chat::history_menu(edit.clone(), None, true, cx)
                    })
                })
                .on_hint_click(move |_, window, cx| dock::show(doc.clone(), window, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(past.title.clone()),
                )
                .child(
                    div()
                        .id(("archive.pastChat.meta", *index))
                        .test_support()
                        .flex_initial()
                        .min_w_0()
                        .max_w(ui::theme::control::workspace_max())
                        .truncate()
                        .text_size(text::small())
                        .text_color(theme(cx).muted)
                        .tooltip(move |w, cx| Tooltip::new(meta_tip.clone()).build(w, cx))
                        .child(meta),
                ),
        );
        *index += 1;
    }
    rows
}

impl Render for Archive {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let query = self.filter.read(cx).value().trim().to_lowercase();
        let matches = |s: &str| s.to_lowercase().contains(&query);
        let sets = Workspace::get(cx).sessions_in(self.scope.id());
        let members: HashMap<_, _> = sets
            .iter()
            .flat_map(|s| s.members.iter().map(|m| (m.path.as_str(), s.id.as_str())))
            .collect();
        let matching_sets: BTreeSet<_> = sets
            .iter()
            .filter(|s| matches(&s.name))
            .map(|s| s.id.as_str())
            .chain(matches("Main checkouts").then_some(MAIN))
            .collect();
        let mut errors = BTreeSet::new();
        let mut groups: BTreeMap<Option<&str>, Vec<&Past>> = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for (provider, history) in &self.past {
            let history = history.read(cx);
            let name = crate::chat::provider(provider).name;
            for error in history.error.iter().map(String::as_str).chain(
                history
                    .value
                    .iter()
                    .flat_map(|h| h.history.errors.iter().map(String::as_str)),
            ) {
                errors.insert(format!("{name}: {error}"));
            }
            let Some(result) = &history.value else {
                continue;
            };
            for p in &result.history.chats {
                let Some(repo) = p.cwd.as_deref() else {
                    continue;
                };
                let owner = result
                    .homes
                    .get(&p.id)
                    .or_else(|| result.scratch.get(repo))
                    .map(String::as_str)
                    .or_else(|| members.get(repo).copied());
                if owner.is_none() && !self.folders.iter().any(|f| f == repo) {
                    continue;
                }
                if (query.is_empty()
                    || owner.is_some_and(|id| matching_sets.contains(id))
                    || matches(&p.title)
                    || matches(name)
                    || matches(repo))
                    && seen.insert((*provider, &p.id))
                {
                    groups.entry(owner).or_default().push(p);
                }
            }
        }
        for chats in groups.values_mut() {
            chats.sort_by_key(|p| (std::cmp::Reverse(p.modified), &p.title, &p.provider, &p.id));
        }
        let mut index = 0;
        let mut page = div()
            .id("sessions.archive.page")
            .test_support()
            .aria_label("Workspace archive")
            .flex()
            .flex_col()
            .gap(GAP)
            .p(GAP * 2.)
            .size_full()
            .overflow_y_scroll()
            .child(
                div()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Workspace archive"),
            )
            .child(
                div()
                    .id("archive.search")
                    .test_support()
                    .child(ui::input(&self.filter, cx)),
            );
        let shown: Vec<_> = self
            .archived
            .iter()
            .enumerate()
            .filter_map(|(i, set)| {
                let chats = groups.remove(&Some(set.id.as_str())).unwrap_or_default();
                (matching_sets.contains(set.id.as_str()) || !chats.is_empty())
                    .then_some((i, set, chats))
            })
            .collect();
        let showed_session = !shown.is_empty();
        if showed_session {
            let cleanup_label = match self.days.read(cx).value().trim().parse::<u32>() {
                Ok(n) if n <= 9999 => format!("Clean up older than {n} days…"),
                _ => "Clean up older…".into(),
            };
            let shown_ids: Vec<_> = shown.iter().map(|(_, s, _)| s.id.clone()).collect();
            let shown_trees: Vec<_> = shown
                .iter()
                .filter(|(_, s, _)| {
                    self.summaries.get(&s.id).map_or_else(
                        || s.members.iter().any(|m| m.claims_path()),
                        |(_, k)| *k > 0,
                    )
                })
                .map(|(_, s, _)| (s.id.clone(), s.name.clone()))
                .collect();
            let remove_count = shown_trees.len();
            let delete_count = shown_ids.len();
            page = page.child(
                div()
                    .flex()
                    .flex_wrap()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(GAP)
                    .child(
                        div()
                            .id("sessions.archive.head")
                            .test_support()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Archived sessions"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w_0()
                            .items_center()
                            .gap(GAP)
                            .child(
                                div()
                                    .id("archive.days")
                                    .test_support()
                                    .w(ui::theme::scale(GAP * 8.))
                                    .child(ui::input(&self.days, cx)),
                            )
                            .child(
                                ui::quiet_button("sessions.archive.cleanup", cleanup_label, cx)
                                    .test_support()
                                    .on_hint_click(
                                        cx.listener(|s, _, window, cx| s.older_than(window, cx)),
                                    ),
                            )
                            .when(remove_count > 0, |row| {
                                row.child(
                                    ui::quiet_button(
                                        "sessions.archive.removeAll",
                                        "Remove all worktrees…",
                                        cx,
                                    )
                                    .test_support()
                                    .on_hint_click(
                                        cx.listener(move |s, _, window, cx| {
                                            let title = format!(
                                                "Remove worktrees from {remove_count} archived {}?",
                                                if remove_count == 1 {
                                                    "session"
                                                } else {
                                                    "sessions"
                                                }
                                            );
                                            s.preview_remove_worktrees(
                                                title,
                                                shown_trees.clone(),
                                                window,
                                                cx,
                                            );
                                        }),
                                    ),
                                )
                            })
                            .child(
                                ui::quiet_button("sessions.archive.deleteAll", "Delete all…", cx)
                                    .test_support()
                                    .on_hint_click(cx.listener(move |s, _, window, cx| {
                                        let title = format!(
                                            "Delete {delete_count} archived {}?",
                                            if delete_count == 1 {
                                                "session"
                                            } else {
                                                "sessions"
                                            }
                                        );
                                        s.preview_delete(title, shown_ids.clone(), window, cx);
                                    })),
                            ),
                    ),
            );
        }
        for (i, set, chats) in shown {
            let expanded = self.expanded.contains(&set.id) == query.is_empty();
            let id = set.id.clone();
            let resume = set.clone();
            let cleanup = set.clone();
            let (delete_id, name) = (set.id.clone(), set.name.clone());
            let needs_recreate = set
                .members
                .iter()
                .any(|m| m.stage != Stage::Pending && !m.state.usable());
            let (worktrees, kept) = self
                .summaries
                .get(&set.id)
                .map_or(("Checking worktrees…", 0), |(label, kept)| {
                    (label.as_str(), *kept)
                });
            let when = set
                .archived
                .map(|at| crate::util::ago_text(at, detached_core::os::now()));
            let names = set
                .members
                .iter()
                .map(|m| crate::util::folder_name(&m.repo))
                .collect::<Vec<_>>()
                .join(", ");
            let repo_line = match set.default_branch() {
                Some(branch) => format!("{names} · {branch}"),
                None => names,
            };
            let tree_line = match when {
                Some(when) => format!("{worktrees} · {when}"),
                None => worktrees.to_owned(),
            };
            let tip = format!("{}\n{repo_line}", set.name);
            page = page.child(
                div()
                    .flex()
                    .min_w_0()
                    .items_start()
                    .gap(GAP)
                    .p(GAP)
                    .border_b_1()
                    .border_color(t.line)
                    .child(
                        ui::row(("sessions.archive.expand", i), false, cx)
                            .test_support()
                            .aria_label(set.name.clone())
                            .aria_expanded(expanded)
                            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
                            .on_hint_click(cx.listener(move |s, _, _, cx| {
                                if !s.expanded.remove(&id) {
                                    s.expanded.insert(id.clone());
                                }
                                cx.notify();
                            }))
                            .flex_col()
                            .items_start()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(GAP / 3.)
                            .child(
                                div()
                                    .flex()
                                    .w_full()
                                    .min_w_0()
                                    .items_center()
                                    .gap(GAP)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(ui::tree::chevron(expanded))
                                    .child(div().min_w_0().truncate().child(set.name.clone())),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(t.muted)
                                    .text_size(text::small())
                                    .child(repo_line),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(t.muted)
                                    .text_size(text::small())
                                    .child(tree_line),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .flex_col()
                            .items_end()
                            .gap(ui::space::XS)
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(GAP)
                                    .child(
                                        ui::primary_button(
                                            ("sessions.archive.resume", i),
                                            if needs_recreate {
                                                "Resume…"
                                            } else {
                                                "Resume"
                                            },
                                            cx,
                                        )
                                        .test_support()
                                        .on_hint_click(
                                            move |_, window, cx| {
                                                super::provision::resume(resume.clone(), window, cx)
                                            },
                                        ),
                                    )
                                    .child(
                                        ui::quiet_button(
                                            ("sessions.archive.delete", i),
                                            "Delete…",
                                            cx,
                                        )
                                        .test_support()
                                        .on_hint_click(
                                            cx.listener(move |s, _, window, cx| {
                                                s.preview_delete(
                                                    format!("Delete {name}?"),
                                                    vec![delete_id.clone()],
                                                    window,
                                                    cx,
                                                )
                                            }),
                                        ),
                                    ),
                            )
                            .when(kept > 0, |col| {
                                let label = if kept == 1 {
                                    "Remove 1 worktree…"
                                } else {
                                    "Remove worktrees…"
                                };
                                col.child(
                                    ui::quiet_button(("sessions.archive.remove", i), label, cx)
                                        .test_support()
                                        .on_hint_click(move |_, window, cx| {
                                            super::provision::cleanup(cleanup.clone(), window, cx)
                                        }),
                                )
                            }),
                    ),
            );
            if expanded {
                page = page.child(chat_rows(&chats, &mut index, cx));
                if chats.is_empty() && !self.past.iter().any(|(_, r)| r.read(cx).loading()) {
                    page = page.child(
                        div()
                            .text_color(t.muted)
                            .child("No archived conversations."),
                    );
                }
            }
        }
        let active = sets
            .iter()
            .filter(|s| s.archived.is_none())
            .map(|s| (s.id.as_str(), s.name.as_str()));
        for (id, name) in std::iter::once((MAIN, "Main checkouts")).chain(active) {
            let chats = groups.remove(&Some(id)).unwrap_or_default();
            if !chats.is_empty() {
                page = page
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.to_owned()),
                    )
                    .child(chat_rows(&chats, &mut index, cx));
            }
        }
        let tabs: Vec<_> = dock::archived_tabs(cx)
            .into_iter()
            .filter(|doc| {
                dock::doc_kind(doc.kind(), cx)
                    .is_some_and(|kind| matches(&kind.title(doc, None, cx)))
            })
            .collect();
        let legacy = groups.remove(&None).unwrap_or_default();
        let clearable: Vec<_> = legacy
            .iter()
            .filter(|p| p.owned && p.archived())
            .filter_map(|p| {
                Some((
                    crate::chat::provider(&p.provider),
                    p.cwd.clone()?,
                    p.id.clone(),
                ))
            })
            .collect();
        if !tabs.is_empty() || !legacy.is_empty() {
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(GAP)
                    .pt(GAP)
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Before sessions"),
                    )
                    .when(
                        !clearable.is_empty() && !self.confirm_clear && !self.clearing,
                        |d| {
                            d.child(
                                ui::quiet_button("sessions.archive.clear", "Clear…", cx)
                                    .test_support()
                                    .on_hint_click(cx.listener(|s, _, _, cx| {
                                        s.confirm_clear = true;
                                        cx.notify();
                                    })),
                            )
                        },
                    ),
            );
        }
        if self.confirm_clear && !clearable.is_empty() {
            page = page.child(div().flex().flex_col().gap(GAP).p(GAP).bg(t.popover_bg)
                .rounded(ui::radius::WIDGET)
                .child("Delete the listed Before sessions chats started by Detached? These conversations cannot be recovered.")
                .child(div().flex().gap(GAP)
                    .child(ui::quiet_button("sessions.archive.clear.cancel", "Cancel", cx).test_support()
                        .on_hint_click(cx.listener(|s, _, _, cx| { s.confirm_clear = false; cx.notify(); })))
                    .child(ui::danger_button("sessions.archive.clear.confirm", "Delete chats", cx).test_support()
                        .on_hint_click(cx.listener(move |s, _, window, cx| s.clear(clearable.clone(), window, cx))))));
        }
        let no_tabs = tabs.is_empty();
        if !no_tabs {
            let count = dock::CATEGORIES.len();
            let view = cx.entity();
            let filters = dock::CATEGORIES
                .into_iter()
                .enumerate()
                .map(|(i, (id, title))| {
                    let on = self.category == Some(id);
                    let button = SharedString::from(format!("archive.filter.{id}"));
                    let view = view.clone();
                    segmented::on_arrows(
                        segmented::label(button, title, on, cx)
                            .test_support()
                            .on_hint_click(cx.listener(move |view, _, _, cx| {
                                view.category = (!on).then_some(id);
                                cx.notify();
                            })),
                        i,
                        count,
                        move |next, _, cx| {
                            view.update(cx, |s, cx| {
                                s.category = Some(dock::CATEGORIES[next].0);
                                cx.notify();
                            });
                        },
                    )
                });
            page = page.child(
                div()
                    .flex()
                    .items_center()
                    .gap(GAP)
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child("Archived tabs"),
                    )
                    .child(segmented::group("archive.filters", cx).children(filters)),
            );
            for (i, doc) in tabs.into_iter().enumerate() {
                let Some(kind) = dock::doc_kind(doc.kind(), cx) else {
                    continue;
                };
                if self
                    .category
                    .is_some_and(|category| category != kind.category(&doc))
                {
                    continue;
                }
                let title = kind.title(&doc, None, cx);
                page = page.child(
                    ui::row(("archive.savedTab", i), false, cx)
                        .test_support()
                        .aria_label(title.clone())
                        .p(GAP)
                        .on_hint_click(move |_, w, cx| dock::open_archived(doc.clone(), w, cx))
                        .child(title),
                );
            }
        }
        page = page.child(chat_rows(&legacy, &mut index, cx));
        let failed = !errors.is_empty();
        page = page.children(errors.into_iter().enumerate().map(|(i, error)| {
            div()
                .id(("archive.error", i))
                .test_support()
                .aria_label(error.clone())
                .text_color(t.error)
                .child(error)
        }));
        let loading = self
            .past
            .iter()
            .any(|(_, history)| history.read(cx).loading());
        if loading {
            page = page.child(
                div()
                    .text_color(t.muted)
                    .child("Loading past conversations…"),
            );
        } else if !failed && index == 0 && no_tabs && !showed_session {
            page = page.child(div().text_color(t.muted).child(if query.is_empty() {
                "Nothing is archived."
            } else {
                "No matches."
            }));
        }
        page
    }
}

struct Transcript {
    title: String,
    repo: String,
    provider: &'static Provider,
    id: String,
    scope: Scope,
    result: Option<Result<Vec<Item>, String>>,
}

impl Transcript {
    fn new(
        repo: String,
        provider: &'static Provider,
        id: String,
        title: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            title,
            repo,
            provider,
            id,
            scope: Workspace::get(cx).scope().clone(),
            result: None,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.result = None;
        let repo = self.repo.clone();
        let id = self.id.clone();
        let read = if self.scope.id().is_local() {
            kernel::session::transcript(self.provider, repo, id, messages, cx)
        } else {
            let read = self
                .scope
                .chat_transcript(cx, self.provider.id.into(), repo, id);
            cx.spawn(async move |_, _| read.await.map(messages))
        };
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = read.await.map_err(|e| e.to_string());
            _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

fn messages(updates: Vec<Update>) -> Vec<Item> {
    let mut out: Vec<Item> = vec![];
    let mut split = false;
    let mut tools = HashMap::new();
    for update in updates {
        match update {
            Update::Tool(tool) => {
                if let Some(&i) = tools.get(&tool.id) {
                    if let Item::Tool(was) = &mut out[i] {
                        was.update(*tool);
                    }
                } else {
                    tools.insert(tool.id.clone(), out.len());
                    out.push(Item::Tool(*tool));
                }
            }
            Update::User(text) => match out.last_mut() {
                Some(Item::User(was)) if !split => was.push_str(&text),
                _ => out.push(Item::User(text)),
            },
            Update::Text(text) => match out.last_mut() {
                Some(Item::Text(was)) if !split => was.push_str(&text),
                _ => out.push(Item::Text(text)),
            },
            Update::Attached(chips) => out.push(Item::Attached(chips)),
            _ => {
                split = true;
                continue;
            }
        }
        split = matches!(out.last(), Some(Item::Tool(_)));
    }
    out
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let page = div()
            .id("archive.transcript")
            .test_support()
            .aria_label("Read-only transcript")
            .flex()
            .flex_col()
            .gap(GAP)
            .p(GAP * 2.)
            .size_full()
            .overflow_y_scroll()
            .child(
                ui::quiet_button("archive.transcript.back", "Back to archive", cx)
                    .test_support()
                    .role(gpui_kit::Role::Button)
                    .aria_label("Back to archive")
                    .tab_index(0)
                    .on_hint_click(|_, _, cx| {
                        Workspace::global(cx).update(cx, |w, cx| w.show(Doc::SessionArchive, cx));
                    }),
            )
            .child(
                div()
                    .text_size(text::title())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title.clone()),
            );
        match &self.result {
            None => page.child(
                ui::page::labeled("archive.transcript.loading", "Loading transcript…")
                    .role(gpui_kit::Role::Status)
                    .text_color(t.muted),
            ),
            Some(Err(e)) => page
                .child(
                    ui::page::labeled("archive.transcript.error", e.clone())
                        .role(gpui_kit::Role::Alert)
                        .text_color(t.error),
                )
                .child(
                    ui::button("archive.transcript.retry", "Retry reading transcript", cx)
                        .test_support()
                        .role(gpui_kit::Role::Button)
                        .aria_label("Retry reading transcript")
                        .tab_index(0)
                        .on_hint_click(cx.listener(|this, _, _, cx| this.load(cx))),
                ),
            Some(Ok(messages)) if messages.is_empty() => page.child(
                ui::page::labeled("archive.transcript.empty", "No saved messages")
                    .role(gpui_kit::Role::Status)
                    .text_color(t.muted),
            ),
            Some(Ok(messages)) => {
                page.children(messages.iter().enumerate().filter_map(|(i, item)| {
                    let (label, body) = match item {
                        Item::User(text) => ("You".to_owned(), text.clone()),
                        Item::Text(text) => ("Assistant".to_owned(), text.clone()),
                        Item::Attached(chips) => {
                            let names: Vec<_> = chips.iter().map(|c| c.name.as_str()).collect();
                            ("Attached".to_owned(), names.join(", "))
                        }
                        Item::Tool(tool) => {
                            let label = crate::chat::tool_title_in(tool, Some(&self.repo), None)
                                .or_else(|| tool.kind.clone())
                                .unwrap_or_else(|| "Tool".into());
                            (
                                label,
                                [
                                    tool.input.as_ref().map(|v| {
                                        v.as_str().map_or_else(|| v.to_string(), String::from)
                                    }),
                                    Some(tool.output_text()),
                                ]
                                .into_iter()
                                .flatten()
                                .filter(|s| !s.is_empty())
                                .collect::<Vec<_>>()
                                .join("\n"),
                            )
                        }
                        _ => return None,
                    };
                    Some(
                        div()
                            .id(("archive.message", i))
                            .test_support()
                            .aria_label(if body.is_empty() {
                                label.clone()
                            } else {
                                body.clone()
                            })
                            .flex()
                            .flex_col()
                            .gap(GAP / 2.)
                            .p(GAP)
                            .rounded(ui::radius::WIDGET)
                            .bg(if matches!(item, Item::User(_)) {
                                t.user_bg
                            } else {
                                t.panel_bg
                            })
                            .child(
                                div()
                                    .text_size(ui::text::label())
                                    .text_color(t.muted)
                                    .child(label),
                            )
                            .when(!body.is_empty(), |d| d.child(body)),
                    )
                }))
            }
        }
    }
}

struct ArchiveScreenState {
    scope: Scope,
    folders: Vec<String>,
    archived: Vec<Workset>,
    past: Vec<(&'static str, Interest<ArchiveHistory>)>,
    _subs: [Subscription; 2],
}

impl ArchiveScreenState {
    fn new(cx: &mut Context<Self>) -> Self {
        let _subs = [
            Workspace::observe(cx, Self::sync),
            cx.observe(&Settings::global(cx), |this, _, cx| this.sync(cx)),
        ];
        let mut this = Self {
            scope: Workspace::get(cx).scope().clone(),
            folders: Vec::new(),
            archived: Vec::new(),
            past: Vec::new(),
            _subs,
        };
        this.sync(cx);
        this
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let scope_changed = self.scope.id() != w.scope().id();
        if scope_changed {
            self.scope = w.scope().clone();
            self.folders.clear();
            self.past.clear();
        }
        let mut archived: Vec<_> = w
            .sessions()
            .iter()
            .filter(|s| s.archived.is_some())
            .cloned()
            .collect();
        archived.sort_by_key(|s| (std::cmp::Reverse(s.archived), s.name.clone()));
        let changed = self.archived != archived;
        self.archived = archived;
        if !self.scope.id().workspace.is_empty() {
            let folders = Settings::in_scope(cx, self.scope.id())
                .into_iter()
                .flat_map(|s| &s.workspaces)
                .find(|ws| ws.id == self.scope.id().workspace)
                .into_iter()
                .flat_map(|ws| ws.folders.iter());
            let places: BTreeSet<_> = w
                .repos()
                .iter()
                .map(|r| &r.path)
                .chain(folders)
                .chain(
                    w.sessions()
                        .iter()
                        .flat_map(|s| s.members.iter().map(|m| &m.path)),
                )
                .cloned()
                .collect();
            let folders: Vec<_> = places.into_iter().collect();
            if scope_changed || changed || self.folders != folders || self.past.is_empty() {
                let archived_map: BTreeMap<_, Vec<_>> = self
                    .archived
                    .iter()
                    .map(|s| {
                        (
                            s.id.clone(),
                            s.members.iter().map(|m| m.path.clone()).collect(),
                        )
                    })
                    .collect();
                self.past = PROVIDERS
                    .iter()
                    .map(|provider| {
                        let folders = folders.clone();
                        let archived = archived_map.clone();
                        let past = kernel::resource::named_for_view(
                            cx,
                            self.scope.clone(),
                            format!("chat.archive:{}:{folders:?}:{archived:?}", provider.id),
                            kernel::session::history_policy(),
                            vec![kernel::resource::On::ChatHistory],
                            move |scope, cx| {
                                scope.chat_archive(
                                    cx,
                                    provider.id.into(),
                                    folders.clone(),
                                    archived.clone(),
                                )
                            },
                        );
                        (provider.id, Interest::view(past, cx))
                    })
                    .collect();
                self.folders = folders;
            }
        }
        cx.notify();
    }

    fn session_rows(&self) -> Vec<Row> {
        self.archived
            .iter()
            .map(|set| {
                let resume_set = set.clone();
                let count = set.members.len();
                let detail = format!("{count} {}", if count == 1 { "repo" } else { "repos" });
                Row::new(set.name.clone())
                    .id(format!("session\0{}", set.id))
                    .detail(detail)
                    .meta("Session")
                    .open(move |window, cx| {
                        ui::overlay::close(window, cx);
                        super::provision::resume(resume_set.clone(), window, cx);
                    })
            })
            .collect()
    }

    fn tab_rows(&self, cx: &App) -> Vec<Row> {
        dock::archived_tabs(cx)
            .into_iter()
            .enumerate()
            .filter_map(|(i, doc)| {
                let kind = dock::doc_kind(doc.kind(), cx)?;
                let title = kind.title(&doc, None, cx);
                let category = kind.category(&doc);
                let open_doc = doc.clone();
                Some(
                    Row::new(title)
                        .id(format!("tab\0{i}"))
                        .detail(category)
                        .meta("Tab")
                        .open(move |window, cx| {
                            ui::overlay::close(window, cx);
                            dock::open_archived(open_doc.clone(), window, cx);
                        }),
                )
            })
            .collect()
    }

    fn past_chats(&self, cx: &App) -> Vec<Past> {
        let mut all = Vec::new();
        for (_, interest) in &self.past {
            if let Some(history) = &interest.read(cx).value {
                all.extend(history.history.chats.iter().cloned());
            }
        }
        all.sort_by_key(|p| (std::cmp::Reverse(p.modified), p.id.clone()));
        all
    }

    fn chat_rows(&self, cx: &App) -> Vec<Row> {
        self.past_chats(cx)
            .into_iter()
            .filter_map(|past| {
                let repo = past.cwd.clone()?;
                let provider = crate::chat::provider(&past.provider);
                let detail = format!("{} · {}", crate::chat::label(&repo, cx), provider.name);
                let doc = Doc::PastChat {
                    repo,
                    provider: past.provider.clone(),
                    id: past.id.clone(),
                    title: past.title.clone(),
                };
                Some(
                    Row::new(past.title.clone())
                        .id(format!("chat\0{}\0{}", past.provider, past.id))
                        .detail(detail)
                        .meta("Chat")
                        .open(move |window, cx| {
                            ui::overlay::close(window, cx);
                            dock::open_archived(doc.clone(), window, cx);
                        }),
                )
            })
            .collect()
    }

    fn detail(&self, row_id: &str, cx: &App) -> gpui_kit::AnyElement {
        let t = theme(cx);
        if let Some(id) = row_id.strip_prefix("session\0")
            && let Some(set) = self.archived.iter().find(|s| s.id == id)
        {
            return div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .text_size(text::heading())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(set.name.clone()),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child("Archived session · Enter resumes it."),
                )
                .children(set.members.iter().map(|m| {
                    div()
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::small())
                        .text_color(t.fg)
                        .child(format!(
                            "{} ({})",
                            m.path,
                            m.branch.as_deref().unwrap_or("detached")
                        ))
                }))
                .into_any_element();
        }
        if let Some(rest) = row_id.strip_prefix("chat\0")
            && let Some((prov, id)) = rest.split_once('\0')
            && let Some(past) = self
                .past_chats(cx)
                .into_iter()
                .find(|p| p.provider == prov && p.id == id)
        {
            let provider = crate::chat::provider(&past.provider);
            return div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .text_size(text::heading())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(past.title),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(provider.name),
                )
                .when_some(past.cwd, |d, cwd| {
                    d.child(
                        div()
                            .font_family(ui::theme::mono(cx))
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(cwd),
                    )
                })
                .into_any_element();
        }
        if let Some(idx) = row_id
            .strip_prefix("tab\0")
            .and_then(|s| s.parse::<usize>().ok())
            && let Some(doc) = dock::archived_tabs(cx).into_iter().nth(idx)
            && let Some(kind) = dock::doc_kind(doc.kind(), cx)
        {
            return div()
                .flex()
                .flex_col()
                .gap(space::MD)
                .child(
                    div()
                        .text_size(text::heading())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(kind.title(&doc, None, cx)),
                )
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(format!(
                            "Archived {} tab · Enter opens read-only.",
                            kind.category(&doc)
                        )),
                )
                .into_any_element();
        }
        ui::placeholder("Select an archived item.", cx).into_any_element()
    }
}

pub(super) fn toggle_screen(window: &mut Window, cx: &mut App) {
    screen::toggle_with(
        SCREEN_ID,
        |cx| {
            let state = cx.new(ArchiveScreenState::new);
            let all = state.clone();
            let sessions = state.clone();
            let tabs = state.clone();
            let chats = state.clone();
            let detail = state.clone();
            Screen::new(SCREEN_ID, "Session Archive")
                .action("session.archive")
                .empty("Nothing archived yet.")
                .open_label("Open")
                .section("All", move |cx| {
                    let s = all.read(cx);
                    let mut rows = s.session_rows();
                    rows.extend(s.tab_rows(cx));
                    rows.extend(s.chat_rows(cx));
                    rows
                })
                .section("Sessions", move |cx| sessions.read(cx).session_rows())
                .section("Tabs", move |cx| tabs.read(cx).tab_rows(cx))
                .section("Chats", move |cx| chats.read(cx).chat_rows(cx))
                .detail(move |row, _, cx| detail.read(cx).detail(&row.id, cx))
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    super::open_archive(window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}
