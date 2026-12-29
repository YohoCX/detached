//! A round as a document.

use detached_core::council::record::Of;

use super::*;

/// The round's record, live or read.
fn record<'a>(doc: &Doc, cx: &'a App) -> Option<&'a State> {
    let Doc::Council { repo, task, round } = doc else {
        return None;
    };
    if let Some(p) = live::find_in(Workspace::get(cx).scope().id(), cx, repo, task, round) {
        return Some(&p.read(cx).state);
    }
    let rounds = kernel::council::loaded_rounds(cx, repo)?;
    rounds.records.get(&(task.clone(), round.clone()))
}

pub(in crate::council) struct CouncilDocs;
impl DocKind for CouncilDocs {
    fn view(&self, doc: &mut Doc, read_only: bool, _: &mut Window, cx: &mut App) -> AnyView {
        let Doc::Council { repo, task, round } = doc else {
            unreachable!()
        };
        let (repo, task, round) = (repo.clone(), task.clone(), round.clone());
        cx.new(|cx| RunView::new(repo, task, round, read_only, cx))
            .into()
    }
    fn id(&self, doc: &Doc) -> SharedString {
        let Doc::Council { repo, task, round } = doc else {
            unreachable!()
        };
        format!("doc.council.{repo}.{task}.{round}").into()
    }
    fn title(&self, doc: &Doc, _: Option<&AnyView>, cx: &App) -> SharedString {
        let Doc::Council { task, .. } = doc else {
            unreachable!()
        };
        let Some(started) = record(doc, cx).and_then(|s| s.started.as_ref()) else {
            return task.clone().into();
        };
        let mode = mode_name(&started.mode);
        match &started.subject.of {
            Of::Branch => format!("{mode} · {}", started.subject.branch).into(),
            Of::Mr {
                number,
                head_ref,
                url,
                ..
            } => {
                let gitlab = head_ref.starts_with("refs/merge-requests/")
                    || url.contains("/merge_requests/");
                format!("{mode} · {}", kernel::forge::format_number(gitlab, *number)).into()
            }
            Of::Issue { number, .. } => format!("{mode} · #{number}").into(),
            Of::Document { .. } | Of::Question { .. } => mode.into(),
        }
    }
    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Council { repo, task, round } = doc else {
            return None;
        };
        let state = record(doc, cx);
        let started = state.and_then(|s| s.started.as_ref());
        let branch = started.map_or(task, |s| &s.subject.branch);
        let at = state.map(|s| s.at).filter(|at| *at > 0);
        let parts = [
            Some(Workspace::get(cx).name_of(repo).to_owned()),
            Some(branch.clone()),
            Some(round.clone()),
            at.map(|at| crate::util::when(at / 1000)),
        ];
        let parts: Vec<_> = parts.into_iter().flatten().collect();
        Some(parts.join(" · ").into())
    }
    fn activated(&self, view: &AnyView, _: &mut Window, cx: &mut App) {
        if let Ok(v) = view.clone().downcast::<RunView>() {
            v.update(cx, |v, cx| {
                v.mode = kernel::ui_state::get(MODE, cx).unwrap_or(FINDINGS);
                v.sync_selection(cx);
                cx.notify();
            });
        }
    }
    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let v = view.clone().downcast::<RunView>().ok()?;
        let v = v.read(cx);
        v.shows_findings(cx).then(|| v.focus.clone())
    }
}
