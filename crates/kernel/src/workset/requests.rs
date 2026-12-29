//! Opening the merge requests of a mission, and how each went.

use std::time::Duration;

use detached_core::error::Result;
use detached_core::sessions::acceptance::{Action, Outcome, Selection};
use detached_core::types::MergeRequest;
use futures::channel::mpsc;
use futures::future::{Either, select};
use futures::{FutureExt, StreamExt};
use gpui::{App, Task};

use super::acceptance::{Run, run};
use crate::calls::Scope;

/// How long a machine that answered may take to tell what became of the requests.
const LATE: Duration = Duration::from_secs(10);

/// A checkout and its request, or why there is none.
pub type Opened = (String, std::result::Result<MergeRequest, String>);

fn opened(run: &Run, rows: &[Selection]) -> Vec<Opened> {
    let found = |checkout: &str| {
        let mut all = run.results.iter().rev();
        all.find_map(|(row, action, outcome)| {
            let publish = matches!(action, Action::Publish { .. });
            (publish && row.checkout == checkout).then_some(outcome)
        })
    };
    let rows = rows.iter().map(|row| {
        let went = match found(&row.checkout) {
            Some(Outcome::Published(Ok(mr))) => Ok((**mr).clone()),
            Some(Outcome::Published(Err(e)) | Outcome::Failed(e)) => Err(e.clone()),
            _ => Err("The machine did not say whether the request is open.".into()),
        };
        (row.checkout.clone(), went)
    });
    rows.collect()
}

/// Sends the commits of `rows` and opens their requests in the words of `action`.
pub fn open_requests(
    cx: &mut App,
    scope: &Scope,
    id: &str,
    rows: Vec<Selection>,
    action: Action,
) -> Task<Result<Vec<Opened>>> {
    let run = run(cx, scope.id(), id);
    let before = (run.read(cx).ended, opened(run.read(cx), &rows));
    let here = scope.id().is_local();
    let (tx, mut news) = mpsc::unbounded();
    let watch = cx.observe(&run, move |_, _| _ = tx.unbounded_send(()));
    let done = scope.accept_session(cx, id.to_owned(), rows.clone(), action);
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let _watch = watch;
            done.await?;
            loop {
                let now = cx.update(|cx| (run.read(cx).ended, opened(run.read(cx), &rows)));
                if here || now != before {
                    return Ok(now.1);
                }
                let late = cx.background_executor().timer(LATE).fuse();
                if let Either::Right(_) = select(news.next(), late).await {
                    return Ok(now.1);
                }
            }
        },
    )
}
