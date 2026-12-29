//! Issues offered in Home's "From an issue" menu, across every connected tracker.

use detached_core::tracker::{SearchPage, TrackerInfo};
use gpui_kit::{Context, IntoElement, SharedString, WeakEntity};
use kernel::calls::{Scope, ScopeId};
use kernel::resource::{Interest, Known};
use kernel::workspace::Workspace;
use kit::controls::{button, item, menu, menu_button};

use super::start::Field;
use crate::{jira, pages, util};

pub(super) struct Issues {
    trackers: Interest<Vec<TrackerInfo>>,
    found: Vec<(TrackerInfo, Interest<SearchPage>)>,
    seen: bool,
}

impl Issues {
    pub(super) fn new(scope: Scope, cx: &mut Context<Field>) -> Self {
        let trackers = kernel::jira::sources(cx, scope);
        let mut this = Self {
            trackers: Interest::observe_view(trackers, false, Field::sync_issues, cx),
            found: Vec::new(),
            seen: true,
        };
        this.sync(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Field>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.trackers.hold(seen, cx);
        for (_, search) in &mut self.found {
            search.hold(seen, cx);
        }
        if seen {
            self.sync(cx);
        }
    }

    pub(super) fn sync(&mut self, cx: &mut Context<Field>) {
        if !self.seen {
            return;
        }
        let all = self.trackers.read(cx).value.clone().unwrap_or_default();
        let scope = Workspace::get(cx).scope().clone();
        let mut old = std::mem::take(&mut self.found);
        self.found = all
            .into_iter()
            .map(|info| {
                let query = info.source.default_query().to_owned();
                let res =
                    kernel::jira::search(cx, scope.clone(), Some(info.source.clone()), query, None);
                let had = old
                    .iter()
                    .position(|(_, prev)| prev.resource().entity_id() == res.entity_id());
                let interest = match had {
                    Some(at) => old.swap_remove(at).1,
                    None => Interest::shared_view(res, cx),
                };
                (info, interest)
            })
            .collect();
    }

    pub(super) fn button(
        &self,
        scope: &ScopeId,
        me: WeakEntity<Field>,
        cx: &Context<Field>,
    ) -> Option<impl IntoElement + use<>> {
        let trackers_error = match self.trackers.read(cx).known() {
            Known::Is(all, _) if !all.is_empty() => None,
            Known::Reading if kernel::jira::has_sources(cx, scope) => None,
            Known::Failed(why) | Known::Is(_, Some(why)) => Some(util::first_line(why).to_owned()),
            _ => return None,
        };
        let busy = trackers_error.is_none()
            && (self.found.is_empty()
                || self
                    .found
                    .iter()
                    .all(|(_, s)| matches!(s.read(cx).known(), Known::Reading)));
        let trackers_res = self.trackers.resource().clone();
        let found: Vec<_> = self
            .found
            .iter()
            .map(|(info, s)| (info.clone(), s.resource().clone()))
            .collect();
        let face = button("today.issue", "From an issue").quiet().busy(busy);
        Some(menu_button(face, move |cx| {
            let mut out = menu();
            if let Some(why) = &trackers_error {
                let retry = trackers_res.clone();
                out = out
                    .item(item("today.issue.error", why.clone()).disabled(true))
                    .item(
                        item("today.issue.again", "Try again").on_click(move |_, cx| {
                            retry.update(cx, |r, cx| r.refresh(cx));
                        }),
                    );
            } else if found.is_empty() {
                out = out.item(item("today.issue.loading", "Loading…").disabled(true));
            } else {
                let grouped = found.len() > 1;
                for (t, (info, res)) in found.iter().enumerate() {
                    if grouped {
                        out = out.group(info.label.clone());
                    }
                    let retry = res.clone();
                    let again = move || {
                        let retry = retry.clone();
                        let id = SharedString::from(format!("today.issue.again.{t}"));
                        item(id, "Try again").on_click(move |_, cx| {
                            retry.update(cx, |r, cx| r.refresh(cx));
                        })
                    };
                    match res.read(cx).known() {
                        Known::Reading => {
                            let id = SharedString::from(format!("today.issue.loading.{t}"));
                            out = out.item(item(id, "Loading…").disabled(true));
                        }
                        Known::Failed(why) => {
                            let id = SharedString::from(format!("today.issue.error.{t}"));
                            out = out
                                .item(item(id, util::first_line(why).to_owned()).disabled(true))
                                .item(again());
                        }
                        Known::Is(page, why) => {
                            if let Some(why) = why {
                                let id = SharedString::from(format!("today.issue.error.{t}"));
                                out = out
                                    .item(item(id, util::first_line(why).to_owned()).disabled(true))
                                    .item(again());
                            }
                            if page.issues.is_empty() && why.is_none() {
                                let id = SharedString::from(format!("today.issue.none.{t}"));
                                out = out.item(item(id, "No issues").disabled(true));
                            }
                            for issue in &page.issues {
                                let id =
                                    SharedString::from(format!("today.issue.{t}.{}", issue.key));
                                let (me, issue) = (me.clone(), issue.clone());
                                let words = format!("{} {}", issue.key, issue.summary);
                                out = out.item(item(id, words).on_click(move |window, cx| {
                                    pages::new_work(jira::new_work(&issue), window, cx);
                                    me.update(cx, |_, cx| cx.notify()).ok();
                                }));
                            }
                        }
                    }
                }
            }
            out.line().item(
                item("today.issue.all", "All issues").on_click(|window, cx| {
                    pages::open(pages::ISSUES, window, cx);
                }),
            )
        }))
    }
}
