//! The pages of the plugins go with the workspace, which one can switch in the settings.

use kernel::calls::ScopeId;

use super::*;

/// The page of the workspace that is shown now.
struct Following {
    page: Entity<Page>,
    of: ScopeId,
    _workspace: Subscription,
}

impl Render for Following {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::window::shows(cx.entity_id(), vec![self.page.entity_id()], cx);
        self.page.clone()
    }
}

pub(super) fn page(shows: Shows, window: &mut Window, cx: &mut App) -> AnyView {
    let page = page_here(shows, window, cx);
    cx.new(|cx| Following {
        page,
        of: Workspace::get(cx).scope().id().clone(),
        _workspace: cx.observe_in(
            &Workspace::global(cx),
            window,
            move |this: &mut Following, _, window, cx| {
                let now = Workspace::get(cx).scope().id().clone();
                if this.of != now {
                    (this.page, this.of) = (page_here(shows, window, cx), now);
                    cx.notify();
                }
            },
        ),
    })
    .into()
}
