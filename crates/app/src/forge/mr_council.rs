//! Start Council button for an MR page.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{AnyElement, App, IntoElement};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;

use super::mr::{bare_title, is_gitlab};
use super::mr_page::MrPage;
use crate::files::{CouncilSubject, open_council_sheet};

pub(super) fn button(page: &MrPage, cx: &App) -> Option<AnyElement> {
    let mr = page.mr.as_ref()?;
    if page.read_only || Workspace::get(cx).is_read_only_in(page.scope.id(), &page.repo) {
        return None;
    }
    let scope = page.scope.clone();
    let repo = page.repo.clone();
    let subject = CouncilSubject::Mr {
        number: page.number,
        title: bare_title(mr).to_owned(),
        gitlab: is_gitlab(mr),
    };
    Some(
        ui::titled(
            ui::button("mr.council", "Council", cx),
            "Start Council on this MR",
        )
        .test_support()
        .on_hint_click(move |_, window, cx| {
            open_council_sheet(scope.clone(), repo.clone(), subject.clone(), window, cx);
        })
        .into_any_element(),
    )
}
