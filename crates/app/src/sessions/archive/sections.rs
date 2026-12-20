use std::collections::{BTreeMap, BTreeSet, HashMap};

use detached_core::adapters::Provider;
use detached_core::backend::Past;
use detached_core::sessions::{MAIN, Stage, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::doc::Doc;

use super::Archive;
use crate::dock;
use ui::key_hints::HintClick;
use ui::{self, GAP, segmented, text, theme};

pub(super) struct ArchiveGroups<'a> {
    pub matching_sets: BTreeSet<&'a str>,
    pub groups: BTreeMap<Option<&'a str>, Vec<&'a Past>>,
    pub errors: BTreeSet<String>,
}

pub(super) struct ShownSession<'a> {
    pub index: usize,
    pub set: &'a Workset,
    pub chats: Vec<&'a Past>,
}

impl Archive {
    pub(super) fn collect_groups<'a>(
        &self,
        query: &str,
        sets: &'a [Workset],
        cx: &'a App,
    ) -> ArchiveGroups<'a> {
        let matches = |s: &str| s.to_lowercase().contains(query);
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
        ArchiveGroups {
            matching_sets,
            groups,
            errors,
        }
    }

    pub(super) fn archived_sessions_header(
        &self,
        shown: &[ShownSession<'_>],
        cx: &Context<Self>,
    ) -> Div {
        let cleanup_label = match self.days.read(cx).value().trim().parse::<u32>() {
            Ok(n) if n <= 9999 => format!("Clean up older than {n} days…"),
            _ => "Clean up older…".into(),
        };
        let shown_ids: Vec<_> = shown.iter().map(|s| s.set.id.clone()).collect();
        let shown_trees: Vec<_> = shown
            .iter()
            .filter(|s| {
                self.summaries.get(&s.set.id).map_or_else(
                    || s.set.members.iter().any(|m| m.claims_path()),
                    |(_, k)| *k > 0,
                )
            })
            .map(|s| (s.set.id.clone(), s.set.name.clone()))
            .collect();
        let remove_count = shown_trees.len();
        let delete_count = shown_ids.len();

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
                            .on_hint_click(cx.listener(
                                move |s, _, window, cx| {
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
                                },
                            )),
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
            )
    }

    pub(super) fn archived_session_row(
        &self,
        i: usize,
        set: &Workset,
        expanded: bool,
        cx: &Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let id = set.id.clone();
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
            .child(archived_session_actions(i, set, kept, cx))
    }

    pub(super) fn before_sessions_elements(
        &self,
        query: &str,
        legacy: &[&Past],
        index: &mut usize,
        cx: &Context<Self>,
    ) -> (Vec<AnyElement>, bool) {
        let tabs: Vec<_> = dock::archived_tabs(cx)
            .into_iter()
            .filter(|doc| {
                dock::doc_kind(doc.kind(), cx)
                    .is_some_and(|kind| kind.title(doc, None, cx).to_lowercase().contains(query))
            })
            .collect();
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
        let mut out = Vec::new();
        if !tabs.is_empty() || !legacy.is_empty() {
            out.push(
                self.before_sessions_header(!clearable.is_empty(), cx)
                    .into_any_element(),
            );
        }
        if self.confirm_clear && !clearable.is_empty() {
            out.push(clear_confirmation(clearable, cx).into_any_element());
        }
        let no_tabs = tabs.is_empty();
        if !no_tabs {
            out.extend(self.archived_tabs_elements(tabs, cx));
        }
        out.push(super::chat_rows(legacy, index, cx).into_any_element());
        (out, no_tabs)
    }

    fn before_sessions_header(&self, can_clear: bool, cx: &Context<Self>) -> Div {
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
            .when(can_clear && !self.confirm_clear && !self.clearing, |d| {
                d.child(
                    ui::quiet_button("sessions.archive.clear", "Clear…", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|s, _, _, cx| {
                            s.confirm_clear = true;
                            cx.notify();
                        })),
                )
            })
    }

    fn archived_tabs_elements(&self, tabs: Vec<Doc>, cx: &Context<Self>) -> Vec<AnyElement> {
        let t = theme(cx);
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

        let mut rows = vec![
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
                .child(segmented::group("archive.filters", cx).children(filters))
                .into_any_element(),
        ];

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
            rows.push(
                ui::row(("archive.savedTab", i), false, cx)
                    .test_support()
                    .aria_label(title.clone())
                    .p(GAP)
                    .on_hint_click(move |_, w, cx| dock::open_archived(doc.clone(), w, cx))
                    .child(title)
                    .into_any_element(),
            );
        }
        rows
    }

    pub(super) fn status_footer(
        &self,
        errors: BTreeSet<String>,
        has_content: bool,
        query: &str,
        cx: &App,
    ) -> Vec<AnyElement> {
        let t = theme(cx);
        let failed = !errors.is_empty();
        let mut out: Vec<_> = errors
            .into_iter()
            .enumerate()
            .map(|(i, error)| {
                div()
                    .id(("archive.error", i))
                    .test_support()
                    .aria_label(error.clone())
                    .text_color(t.error)
                    .child(error)
                    .into_any_element()
            })
            .collect();
        let loading = self
            .past
            .iter()
            .any(|(_, history)| history.read(cx).loading());
        if loading {
            out.push(
                div()
                    .text_color(t.muted)
                    .child("Loading past conversations…")
                    .into_any_element(),
            );
        } else if !failed && !has_content {
            out.push(
                div()
                    .text_color(t.muted)
                    .child(if query.is_empty() {
                        "Nothing is archived."
                    } else {
                        "No matches."
                    })
                    .into_any_element(),
            );
        }
        out
    }
}

fn archived_session_actions(i: usize, set: &Workset, kept: usize, cx: &Context<Archive>) -> Div {
    let resume = set.clone();
    let cleanup = set.clone();
    let (delete_id, name) = (set.id.clone(), set.name.clone());
    let needs_recreate = set
        .members
        .iter()
        .any(|m| m.stage != Stage::Pending && !m.state.usable());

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
                    .on_hint_click(move |_, window, cx| {
                        super::super::provision::resume(resume.clone(), window, cx)
                    }),
                )
                .child(
                    ui::quiet_button(("sessions.archive.delete", i), "Delete…", cx)
                        .test_support()
                        .on_hint_click(cx.listener(move |s, _, window, cx| {
                            s.preview_delete(
                                format!("Delete {name}?"),
                                vec![delete_id.clone()],
                                window,
                                cx,
                            )
                        })),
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
                        super::super::provision::cleanup(cleanup.clone(), window, cx)
                    }),
            )
        })
}

fn clear_confirmation(
    clearable: Vec<(&'static Provider, String, String)>,
    cx: &Context<Archive>,
) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .gap(GAP)
        .p(GAP)
        .bg(t.popover_bg)
        .rounded(ui::radius::WIDGET)
        .child("Delete the listed Before sessions chats started by Detached? These conversations cannot be recovered.")
        .child(
            div()
                .flex()
                .gap(GAP)
                .child(
                    ui::quiet_button("sessions.archive.clear.cancel", "Cancel", cx)
                        .test_support()
                        .on_hint_click(cx.listener(|s, _, _, cx| {
                            s.confirm_clear = false;
                            cx.notify();
                        })),
                )
                .child(
                    ui::danger_button("sessions.archive.clear.confirm", "Delete chats", cx)
                        .test_support()
                        .on_hint_click(cx.listener(move |s, _, window, cx| {
                            s.clear(clearable.clone(), window, cx)
                        })),
                ),
        )
}
