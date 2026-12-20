//! Start Council button for an MR page.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{AnyElement, App, IntoElement};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;

use super::mr_page::MrPage;
use crate::council::{Prefill, open_form};

pub(super) fn button(page: &MrPage, cx: &App) -> Option<AnyElement> {
    page.mr.as_ref()?;
    if page.read_only || Workspace::get(cx).is_read_only_in(page.scope.id(), &page.repo) {
        return None;
    }
    let scope = page.scope.clone();
    let repo = page.repo.clone();
    let number = page.number;
    Some(
        ui::titled(
            ui::button("mr.council", "Council", cx),
            "Start Council on this MR",
        )
        .test_support()
        .on_hint_click(move |_, window, cx| {
            open_form(scope.clone(), repo.clone(), Prefill::Mr(number), window, cx);
        })
        .into_any_element(),
    )
}
