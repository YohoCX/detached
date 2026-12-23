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
    fn title(&self, doc: &Doc, _: Option<&AnyView>, _: &App) -> SharedString {
        let Doc::Council { task, round, .. } = doc else {
            unreachable!()
        };
        format!("{task} / {round}").into()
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
