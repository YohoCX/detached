//! The keyboard in the list: arrows walk the runs and the jobs of the open ones.

use std::rc::Rc;

use gpui_kit::base::actions::Confirm;
use gpui_kit::{
    AnyElement, App, Axis, Context, Div, FocusHandle, Focusable, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Styled, Window, canvas, div,
};
use kit::basis::{column, walks};
use kit::patterns::ListRow;

use super::Pipelines;
use super::rows::CachedPipeline;

/// A run, or a job of it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct At {
    repo: String,
    run: u64,
    job: Option<u64>,
}

/// Which row the frame rings, and whether it scrolls there.
pub(super) struct Held {
    at: Option<At>,
    reveal: bool,
}

impl Held {
    pub(super) fn row(&self, row: ListRow, repo: &str, run: u64, job: Option<u64>) -> AnyElement {
        let here =
            (self.at.as_ref()).is_some_and(|at| at.repo == repo && at.run == run && at.job == job);
        let row = row.ringed(here);
        if !(here && self.reveal) {
            return row.into_any_element();
        }
        let place = canvas(
            |bounds, window, _| window.request_autoscroll(bounds),
            |_, _, _, _| {},
        );
        div()
            .relative()
            .w_full()
            .child(row)
            .child(place.absolute().size_full())
            .into_any_element()
    }
}

impl Pipelines {
    /// All places the arrows lead to, each with the index of its run.
    fn places(&self, rows: &[CachedPipeline], cx: &App) -> Vec<(usize, At)> {
        let mut places = Vec::new();
        for (ix, row) in rows.iter().enumerate() {
            let (repo, run) = (row.repo.clone(), row.pipeline.id);
            let key = (repo.clone(), run);
            let jobs = (self
                .expanded
                .contains(&key)
                .then(|| self.jobs.get(&key))
                .flatten())
            .and_then(|(_, _, jobs)| jobs.read(cx).value.as_ref())
            .into_iter()
            .flatten()
            .flat_map(|stage| &stage.jobs)
            .map(|job| Some(job.id));
            let at = |job| {
                (
                    ix,
                    At {
                        repo: repo.clone(),
                        run,
                        job,
                    },
                )
            };
            places.extend(std::iter::once(None).chain(jobs).map(at));
        }
        places
    }

    /// Where the keyboard is among `places`: at the run when its job is folded away.
    fn standing(&self, places: &[(usize, At)]) -> usize {
        let Some(at) = &self.at else { return 0 };
        let run = At {
            job: None,
            ..at.clone()
        };
        let of = |at: &At| places.iter().position(|(_, place)| place == at);
        of(at).or_else(|| of(&run)).unwrap_or(0)
    }

    pub(super) fn held(&mut self, rows: &[CachedPipeline], ringed: bool, cx: &App) -> Held {
        let places = if ringed {
            self.places(rows, cx)
        } else {
            vec![]
        };
        Held {
            at: places.get(self.standing(&places)).map(|(_, at)| at.clone()),
            reveal: std::mem::take(&mut self.reveal),
        }
    }

    /// What the list stands in; it has the keyboard.
    pub(super) fn walked(&mut self, cx: &mut Context<Self>) -> Div {
        let place = column()
            .flex_1()
            .min_h_0()
            .w_full()
            .gap_0()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key));
        if self.active_repos.is_empty() {
            return place;
        }
        let rows = self.cached_rows(cx);
        let places = Rc::new(self.places(&rows, cx));
        let at = self.standing(&places);
        let Some((ix, here)) = places.get(at).cloned() else {
            return place;
        };
        let count = places.len();
        let go = cx.processor(move |this, to: usize, window, cx| {
            let (ix, at) = places[to].clone();
            this.go(ix, at, cx);
            window.focus(&this.focus, cx);
        });
        walks(place, Axis::Vertical, at, count, go).on_action(cx.listener(
            move |this, _: &Confirm, window, cx| match this.focus.is_focused(window) {
                true => this.open_at(&rows[ix], &here, window, cx),
                false => cx.propagate(),
            },
        ))
    }

    fn go(&mut self, ix: usize, at: At, cx: &mut Context<Self>) {
        let view = self.list.viewport_bounds();
        let run = self.list.bounds_for_item(ix);
        // Only a drawn row can ask to be scrolled to.
        if !run.is_some_and(|run| run.intersects(&view)) {
            self.list.scroll_to_reveal_item(ix);
        }
        (self.at, self.reveal) = (Some(at), true);
        cx.notify();
    }

    /// Unfolds or folds a run; shows the log of a job.
    fn open_at(
        &mut self,
        row: &CachedPipeline,
        at: &At,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = at.job else {
            self.at = Some(at.clone());
            return self.toggle(&row.repo, &row.pipeline, cx);
        };
        let jobs = self.jobs.get(&(row.repo.clone(), row.pipeline.id));
        let open = jobs
            .and_then(|(_, _, jobs)| jobs.read(cx).value.as_ref())
            .and_then(|stages| stages.iter().flat_map(|s| &s.jobs).find(|j| j.id == id))
            .map(|job| self.opens(&row.repo, &row.pipeline, job));
        if let Some(open) = open {
            window.defer(cx, open);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if e.keystroke.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        match e.keystroke.key.as_str() {
            "r" => self.refresh(cx),
            "n" => self.open_run_for(None, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Focusable for Pipelines {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
