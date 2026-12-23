//! A round as a document.

use super::*;

pub(in crate::council) struct CouncilDocs;
impl DocKind for CouncilDocs {
    fn category(&self, _: &Doc) -> &'static str {
        "chats"
    }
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
        let Doc::Council { repo, .. } = doc else {
            unreachable!()
        };
        if panel::open_count("council", cx) > 1 {
            let name = Workspace::get(cx).name_of(repo);
            let name = if name == repo {
                crate::util::folder_name(repo)
            } else {
                name
            };
            return format!("Council · {name}").into();
        }
        "Council".into()
    }
    fn tip(&self, doc: &Doc, cx: &App) -> Option<SharedString> {
        let Doc::Council { repo, task, round } = doc else {
            return None;
        };
        let scope = Workspace::get(cx).scope().id();
        let (branch, at) = if let Some(p) = live::find_in(scope, cx, repo, task, round) {
            let p = p.read(cx);
            let branch = p
                .state
                .started
                .as_ref()
                .map(|s| s.subject.branch.clone())
                .unwrap_or_else(|| p.start.branch.clone());
            (branch, (p.state.at > 0).then_some(p.state.at))
        } else if let Some(rounds) = kernel::council::loaded_rounds(cx, repo)
            && let Some(s) = rounds.records.get(&(task.clone(), round.clone()))
        {
            let branch = s
                .started
                .as_ref()
                .map(|x| x.subject.branch.clone())
                .unwrap_or_else(|| task.clone());
            (branch, (s.at > 0).then_some(s.at))
        } else {
            (task.clone(), None)
        };
        let mut parts = Vec::new();
        if !branch.is_empty() {
            parts.push(branch);
        }
        parts.push(round.clone());
        if let Some(at) = at {
            parts.push(crate::util::when(at / 1000));
        }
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
