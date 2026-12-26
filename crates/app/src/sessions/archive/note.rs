//! The note written when a mission was finished.

use detached_core::sessions::finish::{Job, Outcome, Record};
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, relative,
};
use kernel::calls::Scope;
use kernel::resource::{self, Interest, On};
use kit::TestSupportExt;
use kit::basis::{column, small};
use kit::tokens::space;

use super::Archive;
use crate::sessions::finish::FIELDS;

pub(super) type Notes = Interest<Vec<Record>>;

pub(super) fn notes(scope: &Scope, cx: &mut Context<Archive>) -> Notes {
    let notes = resource::named_for_view(
        cx,
        scope.clone(),
        "work.history".into(),
        kernel::session::history_policy(),
        vec![On::ChatHistory],
        |scope, cx| scope.work_history(cx),
    );
    Interest::view(notes, cx)
}

fn finished(record: &Record, mission: &str) -> bool {
    record.jobs.iter().any(|job| {
        matches!(job, Job::Archive { session, .. } if session == mission)
            && matches!(record.results.get(&job.key()), Some(Outcome::Confirmed(_)))
    })
}

/// The words of the mission's last finish.
pub(super) fn note(notes: &Notes, mission: &str, cx: &App) -> Option<AnyElement> {
    let records = notes.read(cx).value.as_ref()?;
    let mut last = records.iter().rev();
    let said = &last.find(|r| finished(r, mission))?.summary;
    let texts = [&said.goal, &said.outcome, &said.checks, &said.remaining];
    let lines = FIELDS.into_iter().zip(texts);
    let lines: Vec<_> = lines
        .filter(|(_, text)| !text.is_empty())
        .map(|(name, text)| format!("{name}: {text}"))
        .collect();
    (!lines.is_empty()).then(|| {
        column()
            .id("history.note")
            .test_support()
            .aria_label(lines.join("\n"))
            .flex_none()
            .max_h(relative(0.35))
            .overflow_y_scroll()
            .gap(space::XS)
            .children(lines.into_iter().map(|line| small(line).wraps()))
            .into_any_element()
    })
}
