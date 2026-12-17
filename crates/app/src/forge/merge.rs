use detached_core::types::{MergeMethod, MergeRequest, MrAction};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, PromptLevel,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};

use super::mr::is_gitlab;
use super::mr_page::MrPage;
use kernel::forge::active;
use ui::key_hints::HintChange;
use ui::{self, radius, space, text, theme};

/// The merge status and controls of an open MR; its choices last while its Overview shows.
#[derive(Default)]
pub struct MergeWidget {
    picked: Option<MergeMethod>,
    delete: bool,
    auto: bool,
}

fn running(mr: &MergeRequest) -> bool {
    mr.pipeline.as_ref().is_some_and(active)
}

fn label(m: &MergeMethod) -> &'static str {
    match m {
        MergeMethod::Merge => "Merge commit",
        MergeMethod::Squash => "Squash",
        MergeMethod::Rebase => "Rebase",
    }
}

impl MergeWidget {
    /// The picked method while the MR allows it, else its first.
    fn method(&self, mr: &MergeRequest) -> MergeMethod {
        let picked = self.picked.clone().filter(|m| mr.merge_methods.contains(m));
        picked
            .or_else(|| mr.merge_methods.first().cloned())
            .unwrap_or(MergeMethod::Merge)
    }

    fn auto(&self, mr: &MergeRequest) -> bool {
        self.auto && running(mr)
    }

    // GitHub deletes the branch itself after a merge, which it cannot do after an auto-merge.
    fn can_delete(&self, mr: &MergeRequest) -> bool {
        mr.can_delete_source_branch && (is_gitlab(mr) || !self.auto(mr))
    }

    fn action(&self, mr: &MergeRequest) -> MrAction {
        MrAction::Merge {
            method: self.method(mr),
            delete_source_branch: self.can_delete(mr) && self.delete,
            auto_merge: self.auto(mr),
            head_sha: mr.head_sha.clone(),
        }
    }

    fn plan_fate(&self, mr: &MergeRequest) -> (&'static str, &'static str) {
        let plan = if self.auto(mr) {
            "When CI succeeds"
        } else {
            "Merge now"
        };
        let fate = if self.can_delete(mr) && self.delete {
            "Delete source branch"
        } else {
            "Keep source branch"
        };
        (plan, fate)
    }

    fn details(&self, mr: &MergeRequest) -> String {
        let (plan, fate) = self.plan_fate(mr);
        format!(
            "{plan} · {} → {} · {fate}",
            mr.source_branch, mr.target_branch
        )
    }

    pub fn submit(
        &self,
        mr: &MergeRequest,
        busy: bool,
        cx: &Context<MrPage>,
    ) -> Option<AnyElement> {
        if mr.auto_merge {
            return None;
        }
        let auto = self.auto(mr);
        let delete = self.can_delete(mr) && self.delete;
        let action = self.action(mr);
        let source = mr.source_branch.clone();
        let summary = self.details(mr);
        let label = match (auto, delete) {
            (true, true) => "Schedule merge and delete…",
            (true, false) => "Schedule merge",
            (false, true) => "Merge and delete…",
            (false, false) => "Merge",
        };
        Some(
            ui::page::primary(
                "merge.submit",
                label,
                !busy && (mr.blocking.is_none() || auto),
                cx,
                move |p, window, cx| {
                    if !delete {
                        p.act(action.clone(), cx).detach();
                        return;
                    }
                    let action = action.clone();
                    let title = if auto {
                        format!("Schedule merge and delete {source} after CI succeeds?")
                    } else {
                        format!("Merge and delete {source}?")
                    };
                    let prompt = window.prompt(
                        PromptLevel::Warning,
                        &title,
                        Some(&summary),
                        &[
                            if auto {
                                "Schedule merge and delete"
                            } else {
                                "Merge and delete"
                            },
                            "Cancel",
                        ],
                        cx,
                    );
                    let page = cx.weak_entity();
                    window
                        .spawn(cx, async move |cx| {
                            if matches!(prompt.await, Ok(0)) {
                                let _ = cx.update(|_, cx| {
                                    let _ = page.update(cx, |p, cx| p.act(action, cx).detach());
                                });
                            }
                        })
                        .detach();
                },
            )
            .into_any_element(),
        )
    }

    pub fn render(&self, mr: &MergeRequest, busy: bool, cx: &Context<MrPage>) -> impl IntoElement {
        let t = theme(cx);
        let (dot, status) = match (mr.auto_merge, &mr.blocking) {
            (true, _) => (t.accent, "Set to merge when the pipeline succeeds".into()),
            (_, Some(b)) => (t.warning, format!("Cannot merge: {b}")),
            _ => (t.success, "Ready to merge".to_string()),
        };
        let methods = mr.merge_methods.clone();
        let options: Vec<_> = methods
            .iter()
            .enumerate()
            .map(|(i, m)| (i, label(m)))
            .collect();
        let at = methods.iter().position(|m| *m == self.method(mr));
        let at = at.unwrap_or(0);
        let page = cx.weak_entity();
        let pick = move |i: usize, _: &mut _, cx: &mut _| {
            page.update(cx, |p: &mut MrPage, cx| {
                p.merge.picked = methods.get(i).cloned();
                cx.notify();
            })
            .ok();
        };
        let check = |id: &'static str, text: &'static str, on: bool, set: fn(&mut Self, bool)| {
            Checkbox::new(id).label(text).checked(on).on_hint_change(
                !busy,
                cx.listener(move |p, on: &bool, _, cx| {
                    set(&mut p.merge, *on);
                    cx.notify();
                }),
            )
        };
        let (plan, fate) = self.plan_fate(mr);
        let plan_fate = format!("{plan} · {fate}");
        let has_options = options.len() > 1 || self.can_delete(mr) || running(mr);
        let options_row = has_options.then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::LG)
                .when(options.len() > 1, |d| {
                    d.child(ui::segmented("merge.method", &options, at, pick, cx))
                })
                .when(self.can_delete(mr), |d| {
                    d.child(check(
                        "merge.delete",
                        "Delete source branch",
                        self.delete,
                        |m, on| m.delete = on,
                    ))
                })
                .when(running(mr), |d| {
                    d.child(check(
                        "merge.auto",
                        "When the pipeline succeeds",
                        self.auto,
                        |m, on| m.auto = on,
                    ))
                })
        });
        div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .px(space::LG)
            .py(space::MD)
            .border_1()
            .border_color(t.line)
            .rounded(radius::FIELD)
            .bg(t.header_bg)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(space::MD)
                    .min_w_0()
                    .child(
                        div()
                            .id("merge.status")
                            .test_support()
                            .aria_label(status.clone())
                            .flex()
                            .items_center()
                            .min_w_0()
                            .gap(space::MD)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(ui::dot(dot))
                            .child(div().min_w_0().child(status)),
                    )
                    .when(!mr.auto_merge, |d| {
                        d.child(
                            div()
                                .id("merge.target")
                                .test_support()
                                .aria_label(plan_fate.clone())
                                .min_w_0()
                                .truncate()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(plan_fate),
                        )
                    }),
            )
            .when(!mr.auto_merge, |d| d.children(options_row))
    }
}
