//! The button of a merge request that starts a council on it.

use gpui_kit::App;
use kernel::workspace::Workspace;
use kit::controls::{Button, button as kit_button};

use super::mr_page::MrPage;
use crate::council::{Prefill, open_form};

pub(super) fn button(page: &MrPage, cx: &App) -> Option<Button> {
    page.mr.as_ref()?;
    if page.read_only || Workspace::get(cx).is_read_only_in(page.scope.id(), &page.repo) {
        return None;
    }
    let (scope, repo, number) = (page.scope.clone(), page.repo.clone(), page.number);
    Some(
        kit_button("mr.council", "Council")
            .quiet()
            .tip("Start a council on this merge request")
            .on_click(move |_, window, cx| {
                let over = Some(Prefill::Mr(number));
                open_form(scope.clone(), repo.clone(), over, window, cx);
            }),
    )
}
