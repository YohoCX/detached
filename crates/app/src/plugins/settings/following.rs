//! The pages of the plugins go with the workspace, which one can switch in the settings.

use kernel::calls::ScopeId;

use super::*;

/// The pages by workspace, as what is typed in one waits there.
struct Following {
    pages: HashMap<ScopeId, Entity<Page>>,
    of: ScopeId,
    _workspace: Subscription,
}

impl Render for Following {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.pages[&self.of].clone();
        crate::window::shows(cx.entity_id(), vec![page.entity_id()], cx);
        page
    }
}

pub(super) fn page(shows: Shows, window: &mut Window, cx: &mut App) -> AnyView {
    let of = Workspace::get(cx).scope().id().clone();
    let pages = [(of.clone(), page_here(shows, window, cx))].into();
    cx.new(|cx| Following {
        pages,
        of,
        _workspace: cx.observe_in(
            &Workspace::global(cx),
            window,
            move |this: &mut Following, _, window, cx| {
                let now = Workspace::get(cx).scope().id().clone();
                if this.of != now {
                    let here = this.pages.entry(now.clone());
                    here.or_insert_with(|| page_here(shows, window, cx));
                    this.of = now;
                    cx.notify();
                }
            },
        ),
    })
    .into()
}
