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
    let first = page_here(shows, window, cx);
    let first_id = first.entity_id();
    let pages = [(of.clone(), first)].into();
    cx.new(|cx| {
        crate::window::shows(cx.entity_id(), vec![first_id], cx);
        Following {
            pages,
            of,
            _workspace: cx.observe_in(
                &Workspace::global(cx),
                window,
                move |this: &mut Following, _, window, cx| {
                    let now = Workspace::get(cx).scope().id().clone();
                    if this.of != now {
                        let page = this
                            .pages
                            .entry(now.clone())
                            .or_insert_with(|| page_here(shows, window, cx))
                            .entity_id();
                        this.of = now;
                        crate::window::shows(cx.entity_id(), vec![page], cx);
                        cx.notify();
                    }
                },
            ),
        }
    })
    .into()
}
