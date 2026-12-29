//! How an open merge request is merged: whether it can be, and the sheet with the choices.

use detached_core::said::Hold;
use detached_core::types::{MergeMethod, MergeRequest, MrAction, PipelineStatus};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, prelude::FluentBuilder,
};
use kernel::forge::active;
use kit::Tone;
use kit::basis::{row, small};
use kit::controls::{Button, button, checkbox, dot, segmented};
use kit::patterns::{Sheet, sheet};

use super::mr::{is_gitlab, number};
use super::mr_page::MrPage;

/// The sheet and its choices, which go with it.
#[derive(Default)]
pub struct MergeWidget {
    open: bool,
    picked: Option<MergeMethod>,
    /// Unticked or ticked by the person; till then as the request asks itself.
    delete: Option<bool>,
    auto: bool,
}

fn running(mr: &MergeRequest) -> bool {
    mr.pipeline.as_ref().is_some_and(active)
}

fn label(mr: &MergeRequest, m: &MergeMethod) -> &'static str {
    match m {
        MergeMethod::Merge => "Merge commit",
        MergeMethod::Squash => "Squash",
        MergeMethod::Rebase if is_gitlab(mr) => "Fast-forward",
        MergeMethod::Rebase => "Rebase",
    }
}

/// What the server names in its own words, said plainly.
pub(crate) fn held(why: &Hold) -> &str {
    match why {
        Hold::PipelineFailed(_) => "the pipeline must pass",
        Hold::PipelineRuns(_) => "the pipeline is still running",
        Hold::Conflicts(_) => "it has conflicts",
        Hold::Threads(_) => "some threads are not resolved",
        Hold::Draft(_) => "it is a draft",
        Hold::Behind(_) => "it needs a rebase",
        Hold::Unapproved(_) => "it needs an approval",
        Hold::ChangesAsked(_) => "changes are requested",
        Hold::Checking(_) => "the server is still checking it",
        Hold::Protected(words) | Hold::Other(words) => words,
    }
}

fn held_with(blocking: Option<&Hold>, waiting: bool) -> bool {
    match blocking {
        None => false,
        Some(Hold::PipelineRuns(_) | Hold::PipelineFailed(_)) if waiting => false,
        Some(_) => true,
    }
}

fn block_reason(mr: &MergeRequest, waiting: bool) -> Option<String> {
    mr.blocking
        .as_ref()
        .filter(|why| held_with(Some(why), waiting))
        .map(|why| format!("Cannot merge: {}", held(why)))
}

impl MergeWidget {
    /// The picked method while the MR allows it, else its own.
    fn method(&self, mr: &MergeRequest) -> MergeMethod {
        let picked = self.picked.clone().filter(|m| mr.merge_methods.contains(m));
        picked.unwrap_or_else(|| mr.method())
    }

    fn auto(&self, mr: &MergeRequest) -> bool {
        self.auto && running(mr)
    }

    // GitHub deletes the branch itself after a merge, which it cannot do after an auto-merge.
    fn can_delete(&self, mr: &MergeRequest) -> bool {
        mr.can_delete_source_branch && (is_gitlab(mr) || !self.auto(mr))
    }

    fn deletes(&self, mr: &MergeRequest) -> bool {
        self.can_delete(mr) && self.delete.unwrap_or(mr.delete_source_branch)
    }

    fn action(&self, mr: &MergeRequest) -> MrAction {
        MrAction::Merge {
            method: self.method(mr),
            delete_source_branch: self.deletes(mr),
            auto_merge: self.auto(mr),
            head_sha: mr.head_sha.clone(),
        }
    }

    /// Opens the sheet; none once the merge is set to follow the pipeline.
    pub fn button(&self, mr: &MergeRequest, busy: bool, cx: &Context<MrPage>) -> Option<Button> {
        let blocked = block_reason(mr, running(mr));
        let ready = blocked.is_none()
            && match &mr.pipeline {
                None
                | Some(
                    PipelineStatus::Success
                    | PipelineStatus::Skipped
                    | PipelineStatus::Pending
                    | PipelineStatus::Running,
                ) => true,
                Some(
                    PipelineStatus::Failed | PipelineStatus::Cancelled | PipelineStatus::Manual,
                ) => false,
            };
        (!mr.auto_merge).then(|| {
            button("merge.open", "Merge…")
                .when(ready, Button::main)
                .disabled(busy)
                .grey(blocked)
                .on_click(cx.listener(|p, _, _, cx| {
                    p.merge.open = true;
                    cx.notify();
                }))
        })
    }

    /// Whether it can be merged now, and why not.
    pub fn status(&self, mr: &MergeRequest) -> AnyElement {
        let (tone, status) = match (mr.auto_merge, &mr.blocking, &mr.pipeline) {
            (true, _, _) => (Tone::Runs, "Merges when the pipeline passes".into()),
            (_, Some(why), _) => (Tone::Waits, format!("Cannot merge: {}", held(why))),
            (_, None, Some(PipelineStatus::Failed)) => {
                (Tone::Waits, "Can be merged, but its pipeline failed".into())
            }
            (_, None, Some(PipelineStatus::Cancelled)) => (
                Tone::Waits,
                "Can be merged, but its pipeline was cancelled".into(),
            ),
            (_, None, Some(PipelineStatus::Manual)) => (
                Tone::Waits,
                "Can be merged, but its pipeline starts by hand".into(),
            ),
            (
                _,
                None,
                None
                | Some(
                    PipelineStatus::Success
                    | PipelineStatus::Skipped
                    | PipelineStatus::Pending
                    | PipelineStatus::Running,
                ),
            ) => (Tone::Good, "Ready to merge".to_string()),
        };
        row()
            .id("merge.status")
            .test_support()
            .aria_label(status.clone())
            .min_w_0()
            .child(dot(tone, status).worded())
            .into_any_element()
    }

    pub fn sheet(&self, mr: &MergeRequest, busy: bool, cx: &Context<MrPage>) -> Option<Sheet> {
        if !self.open {
            return None;
        }
        let page = cx.weak_entity();
        let close = move |cx: &mut gpui_kit::App| {
            page.update(cx, |p, cx| {
                p.merge = MergeWidget::default();
                cx.notify();
            })
            .ok();
        };
        let cancel = close.clone();
        let auto = self.auto(mr);
        let submit = if auto {
            "Merge when it passes"
        } else {
            "Merge"
        };
        let blocked = block_reason(mr, auto);
        let action = self.action(mr);
        let title = format!("Merge {}", number(mr));
        let branches = format!("{} → {}", mr.source_branch, mr.target_branch);
        let sheet = sheet("merge.sheet", title, move |_, cx| close(cx))
            .child(small(branches).wraps())
            .children(self.choices(mr, busy, cx));
        Some(
            sheet
                .act(button("merge.cancel", "Cancel").on_click(move |_, _, cx| cancel(cx)))
                .act(
                    button("merge.submit", submit)
                        .main()
                        .disabled(busy)
                        .grey(blocked)
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.merge = MergeWidget::default();
                            p.act(action.clone(), cx).detach();
                        })),
                ),
        )
    }

    fn choices(&self, mr: &MergeRequest, busy: bool, cx: &Context<MrPage>) -> Vec<AnyElement> {
        let methods = mr.merge_methods.clone();
        let names: Vec<_> = methods.iter().map(|m| label(mr, m)).collect();
        let at = methods.iter().position(|m| *m == self.method(mr));
        let page = cx.weak_entity();
        let method = (names.len() > 1).then(|| {
            segmented("merge.method", "How to merge", names)
                .picked(at.unwrap_or(0))
                .on_pick(move |n, _, cx| {
                    page.update(cx, |p, cx| {
                        p.merge.picked = methods.get(n).cloned();
                        cx.notify();
                    })
                    .ok();
                })
                .into_any_element()
        });
        let check = |id: &'static str, text: &'static str, on: bool, set: fn(&mut Self, bool)| {
            let page = cx.weak_entity();
            checkbox(id, text)
                .checked(on)
                .disabled(busy)
                .on_change(move |on, _, cx| {
                    page.update(cx, |p, cx| {
                        set(&mut p.merge, on);
                        cx.notify();
                    })
                    .ok();
                })
                .into_any_element()
        };
        let delete = self.can_delete(mr).then(|| {
            check(
                "merge.delete",
                "Delete source branch",
                self.deletes(mr),
                |m, on| m.delete = Some(on),
            )
        });
        let auto = running(mr).then(|| {
            check(
                "merge.auto",
                "Wait for the pipeline to pass",
                self.auto,
                |m, on| m.auto = on,
            )
        });
        method.into_iter().chain(delete).chain(auto).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_pipeline_only_lifts_pipeline_holds() {
        for lifted in [
            Hold::PipelineRuns("ci still running".into()),
            Hold::PipelineFailed("ci must pass".into()),
        ] {
            assert!(held_with(Some(&lifted), false), "{lifted:?}");
            assert!(!held_with(Some(&lifted), true), "{lifted:?}");
        }
        for kept in [
            Hold::Conflicts("conflict".into()),
            Hold::Draft("draft".into()),
            Hold::Unapproved("not approved".into()),
            Hold::Threads("discussions not resolved".into()),
            Hold::Behind("need rebase".into()),
            Hold::ChangesAsked("requested changes".into()),
            Hold::Protected("blocked by branch protection".into()),
            Hold::Checking("checking".into()),
            Hold::Other("other".into()),
        ] {
            assert!(held_with(Some(&kept), false), "{kept:?}");
            assert!(held_with(Some(&kept), true), "{kept:?}");
        }
        assert!(!held_with(None, false));
        assert!(!held_with(None, true));
    }
}
