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
        let scope = Workspace::get(cx).scope().clone();
        let live = (!read_only)
            .then(|| live::find_in(scope.id(), cx, &repo, &task, &round))
            .flatten();
        cx.new(|cx| RunView {
            read_only,
            scope,
            live: live.map(|p| RunView::attach_live(p, cx)),
            _runs: Subscription::join(
                live::observe_runs(cx),
                kernel::council::fixes::observe_runs(cx),
            ),
            confirm: None,
            reason: None,
            fixes: HashMap::new(),
            timeline_events: false,
            timeline_toggle: cx.focus_handle().tab_stop(true),
            findings_focus: cx.focus_handle().tab_stop(true),
            filter: FindingsFilter::All,
            flow_focus: HashMap::new(),
            flow_selection: None,
            rounds: Interest::view(kernel::council::rounds_view(cx, &repo, read_only), cx),
            mode: kernel::ui_state::get("council.mode", cx).unwrap_or(2),
            repo,
            task,
            round,
            diff: None,
            show_aside: false,
            selected: None,
            selected_data: None,
            range: None,
            markdown: None,
        })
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
                v.mode = kernel::ui_state::get("council.mode", cx).unwrap_or(2);
                v.sync_selection(cx);
                cx.notify();
                if let Some(diff) = &v.diff {
                    diff.read(cx).raise(cx);
                }
            });
        }
    }
    fn input_focus(&self, view: &AnyView, cx: &App) -> Option<FocusHandle> {
        let v = view.clone().downcast::<RunView>().ok()?;
        let v = v.read(cx);
        v.shows_findings(cx).then(|| v.findings_focus.clone())
    }
}
