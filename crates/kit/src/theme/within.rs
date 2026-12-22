use std::cell::Cell;

use gpui_kit::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window,
};

use super::Colors;

thread_local! {
    static COLORS: Cell<Option<Colors>> = const { Cell::new(None) };
}

pub(super) fn current() -> Option<Colors> {
    COLORS.get()
}

/// `child`, for which [`colors`](super::colors) are these: a menu on a ground, a solid page over it.
pub fn within(colors: Colors, child: impl IntoElement) -> Within {
    Within {
        colors,
        child: child.into_any_element(),
    }
}

pub struct Within {
    colors: Colors,
    child: AnyElement,
}

impl Within {
    fn scoped<T>(&mut self, f: impl FnOnce(&mut AnyElement) -> T) -> T {
        let before = COLORS.replace(Some(self.colors));
        let done = f(&mut self.child);
        COLORS.set(before);
        done
    }
}

impl IntoElement for Within {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Within {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.scoped(|child| child.request_layout(window, cx)), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.scoped(|child| child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.scoped(|child| child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui_kit::{ParentElement, RenderOnce, TestAppContext, deferred, div};

    use super::*;
    use crate::stage::stage;
    use crate::theme::colors;

    #[derive(IntoElement)]
    struct Probe(&'static str, Rc<RefCell<Vec<(&'static str, bool)>>>);

    impl RenderOnce for Probe {
        fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
            self.1.borrow_mut().push((self.0, colors(cx).grounded));
            div()
        }
    }

    #[gpui_kit::test]
    fn the_colors_are_for_what_is_in_it_and_not_for_what_is_beside(cx: &mut TestAppContext) {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let log = seen.clone();
        stage(cx, move |_, cx| {
            log.borrow_mut().clear();
            let probe = |name| Probe(name, log.clone());
            let inner = div()
                .child(probe("in"))
                .child(deferred(probe("floats from it")));
            div()
                .child(within(colors(cx).over_ground(), inner))
                .child(probe("beside"))
        });
        let mut seen = seen.take();
        seen.sort();
        assert_eq!(
            seen,
            [("beside", false), ("floats from it", true), ("in", true)]
        );
    }
}
