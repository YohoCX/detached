//! The words a plugin offers at the caret.

use std::rc::Rc;
use std::time::Duration;

use detached_core::plugins::files::MAX_TEXT_BYTES;
use futures::future::{self, Either};
use futures::pin_mut;
use gpui_kit::Task;
use kernel::calls::Scope;
use kit::code::{Word, Words};

const TIMEOUT: Duration = Duration::from_secs(2);
/// Typing on drops the question before it is asked.
const PAUSE: Duration = Duration::from_millis(60);

pub(super) fn make_words(scope: Scope, plugin: String, path: String) -> Words {
    Rc::new(move |text, line, column, _, cx| {
        if text.len() > MAX_TEXT_BYTES {
            return Task::ready(Vec::new());
        }
        let (scope, plugin, path) = (scope.clone(), plugin.clone(), path.clone());
        kernel::spawn_or(cx, Vec::new, async move |cx| {
            cx.background_executor().timer(PAUSE).await;
            let query =
                cx.update(|cx| scope.plugin_file_complete(cx, plugin, path, text, line, column));
            let timeout = cx.background_executor().timer(TIMEOUT);
            pin_mut!(query, timeout);
            let Ok(result) = (match future::select(query, timeout).await {
                Either::Left((res, _)) => res,
                Either::Right(_) => return Vec::new(),
            }) else {
                return Vec::new();
            };
            result
                .items
                .into_iter()
                .map(|item| Word {
                    label: item.label.into(),
                    insert: item.insert.into(),
                    about: item.about.map(Into::into),
                })
                .collect()
        })
    })
}
