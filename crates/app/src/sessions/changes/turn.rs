//! What the last turn of the mission's chat changed.

use detached_core::types::Side;
use gpui_kit::App;
use kernel::doc::DiffDoc;
use kernel::session::Item;

use super::super::changed::ChangedFile;
use crate::chat;
use kernel::workspace::Workspace;

pub(super) fn files(repo: &str, cx: &App) -> Vec<ChangedFile> {
    let w = Workspace::get(cx);
    let Some(ws) = w.id() else {
        return vec![];
    };
    let mut last = Vec::new();
    for (.., chat) in chat::open(cx) {
        let chat = chat.read(cx);
        if !chat.owned_by(ws, w.session_id()) {
            continue;
        }
        let turn = chat.feed(cx).rev().map(|(_, item)| item);
        let turn = turn.skip_while(|item| !matches!(item, Item::Changes { .. }));
        for item in turn.take_while(|item| !(item.is_user_turn() || matches!(item, Item::Woken))) {
            if let Item::Changes {
                repo: of,
                start,
                end,
                files,
                ..
            } = item
                && of == repo
            {
                last.extend(files.iter().map(|change| ChangedFile {
                    doc: DiffDoc {
                        repo: repo.into(),
                        path: change.path.clone(),
                        orig_path: change.orig_path.clone(),
                        left: Side::Rev { rev: start.clone() },
                        right: Side::Rev { rev: end.clone() },
                    },
                    change: change.clone(),
                    lines: None,
                }));
            }
        }
        if !last.is_empty() {
            break;
        }
    }
    last.sort_by(|a, b| kit::fmt::natural(&a.doc.path, &b.doc.path));
    last
}
