use std::time::Duration;

use detached_core::docs::{Docs, Need};
use gpui::{App, Entity};

use crate::calls::Scope;
use crate::resource::{self, On, Policy, Resource};

/// `repo`'s docs, reloaded when its status changes.
pub fn get(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Docs>> {
    let repo = repo.to_string();
    let key = format!("docs:{repo}");
    let policy = Policy {
        fresh_for: Some(Duration::ZERO),
        poll: None,
    };
    let on = vec![On::status_changed(scope.id(), repo.clone())];
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.docs(cx, repo.clone())
    })
}

/// What asks a session to update the docs a turn may have made stale in `repo`.
pub fn prompt(repo: &str, needs: &[Need]) -> String {
    let lines = needs.iter().map(|n| {
        let files = n.files.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>();
        format!(
            "- `{}` {}: the turn changed {}",
            n.doc,
            n.section,
            files.join(", ")
        )
    });
    let lines = lines.collect::<Vec<_>>().join("\n");
    format!(
        "In `{repo}`, this turn changed files these docs cover. Check each section against the \
         code and update what is no longer true, keeping its format; leave a section that still \
         holds. Paths are relative to that repo.\n{lines}"
    )
}

/// What asks a session to write a repo's first docs.
pub const WRITE_INDEX: &str = "This repo has no docs/INDEX.md. Write its docs: for the modules an \
    agent most needs, one doc each at `docs/<source path>.md`, with `covers:` front matter listing \
    the source paths it describes, one `# ` title and exactly the sections `## Purpose`, \
    `## Public API`, `## Flow`, `## Gotchas` and `## Tests`, at most 150 lines, facts from the code \
    with `path:line` citations; and docs/INDEX.md with one line per doc, sorted by path: \
    `- <doc path> — <covered paths> — read when <trigger>.`";
