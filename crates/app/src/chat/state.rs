use std::collections::HashMap;
use std::path::{Path, PathBuf};

use detached_core::backend::{Chip, Part};
use detached_core::sessions::MAIN;
use gpui_kit::{Entity, Global};
use kernel::calls::{Attachment, IMAGE_MAX, ScopeId};
use kernel::chat::{Chat, KeptPart};
use kit::input::InputContent;

use super::view::Outgoing;

pub(super) struct CreatingMission;

impl Global for CreatingMission {}

fn next_id() -> usize {
    static ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// A file or an image held beside the composer until Send.
pub(super) struct Attached {
    pub(super) id: usize,
    pub(super) part: Part,
    pub(super) source: Option<PathBuf>,
    /// The copy that keeps it over a restart.
    pub(super) saved: Option<PathBuf>,
    pub(super) size: usize,
    /// A file that is not under the session's repos.
    pub(super) outside: bool,
    /// Still being read.
    pub(super) reading: bool,
    /// The path is one of the chat's machine, not of this computer.
    pub(super) there: bool,
    /// Why Send refuses it.
    pub(super) note: Option<String>,
}

impl Attached {
    pub(super) fn restored(part: Part) -> Self {
        let (size, note) = match &part {
            Part::Image { data, .. } => (data.len(), Self::too_big(data.len())),
            Part::File { text, .. } => (text.as_ref().map_or(0, String::len), None),
        };
        let source = match &part {
            Part::File { path, .. } => Some(path.clone()),
            _ => None,
        };
        Attached {
            id: next_id(),
            part,
            source,
            saved: None,
            size,
            outside: false,
            reading: false,
            there: false,
            note,
        }
    }

    fn too_big(size: usize) -> Option<String> {
        (size > IMAGE_MAX).then(|| "Over 5 MB: the agent refuses it".into())
    }

    /// The chip a file shows while it is read.
    pub(super) fn reading(path: &Path, there: bool) -> Self {
        let part = Part::File {
            path: path.into(),
            text: None,
        };
        Attached {
            reading: true,
            there,
            ..Self::restored(part)
        }
    }

    /// The chip of a kept part while it is read.
    pub(super) fn kept(part: &KeptPart) -> Self {
        Attached {
            reading: true,
            source: part.path.clone(),
            saved: part.saved.clone(),
            ..Self::restored(part.unread())
        }
    }

    /// A file of a message that was sent; `file` is what was read of its copy.
    pub(super) fn sent(chip: &Chip, file: Option<Attachment>) -> Self {
        // `Image 1`, or `File 2 · notes.txt`.
        let name = chip.name.split(" · ").last().unwrap_or_default();
        let Some(file) = file else {
            return Attached {
                reading: false,
                note: Some("It could not be read. Attach it again.".into()),
                ..Self::reading(Path::new(name), false)
            };
        };
        let mut a = Self::loaded(file);
        if let Part::File {
            path,
            text: Some(_),
        } = &mut a.part
        {
            *path = name.into();
        }
        a
    }

    pub(super) fn loaded(file: Attachment) -> Self {
        let (part, size, outside) = (file.part, file.size, file.outside);
        let note = matches!(part, Part::Image { .. })
            .then(|| Self::too_big(size))
            .flatten();
        Self {
            size,
            outside,
            note,
            ..Self::restored(part)
        }
    }
}

pub(super) struct Draft {
    pub(super) text: InputContent,
    pub(super) pasted: Vec<String>,
    pub(super) attached: Vec<Attached>,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            text: InputContent::new(""),
            pasted: Vec::new(),
            attached: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct Composer {
    pub(super) draft: Draft,
    pub(super) outgoing: Vec<Entity<Outgoing>>,
    /// The draft goes as soon as it can, and whether past the running turn.
    pub(super) unsent: Option<bool>,
}

/// What was typed for a chat of another machine, by its mission, folder and tab: they stay when
/// that machine opens the chat again.
#[derive(Default)]
pub(super) struct HostDrafts(pub(super) HashMap<(ScopeId, String, String, u32), Composer>);

impl Global for HostDrafts {}

impl HostDrafts {
    pub(super) fn key(chat: &Chat) -> (ScopeId, String, String, u32) {
        let mission = chat.owner().map_or(MAIN, |(_, id)| id).to_owned();
        let (scope, repo) = (chat.scope().clone(), chat.repo.clone());
        (scope, mission, repo, chat.number)
    }
}
