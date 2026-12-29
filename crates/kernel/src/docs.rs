use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use detached_core::docs::{Docs, Need};
use detached_core::types::CommitSummary;
use gpui::{App, Entity};

use crate::calls::Scope;
use crate::repo::Repo;
use crate::resource::{self, On, Policy, Resource};

type Stale = HashMap<(String, Vec<String>), Vec<CommitSummary>>;

fn remember(cache: &RefCell<Option<(String, Stale)>>, head: String, docs: &Docs) {
    let stale = docs
        .all
        .iter()
        .filter(|d| d.error.is_none() && !d.covers.is_empty())
        .map(|d| ((d.path.clone(), d.covers.clone()), d.newer.clone()))
        .collect();
    *cache.borrow_mut() = Some((head, stale));
}

/// `repo`'s docs, reading texts on status changes and running git log for staleness only when HEAD moved.
pub fn get(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Docs>> {
    let repo = repo.to_string();
    let key = format!("docs:{repo}");
    let policy = Policy {
        fresh_for: Some(Duration::ZERO),
        poll: None,
    };
    let on = vec![
        On::status_changed(scope.id(), repo.clone()),
        On::Head(repo.clone()),
    ];
    let cached: Rc<RefCell<Option<(String, Stale)>>> = Rc::default();
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        let head = Repo::get_in(cx, scope.id(), &repo).and_then(|r| r.status()?.head.clone());
        if scope.id().is_local()
            && let Some(head) = head.clone()
            && let Some((at, stale)) = cached.borrow().as_ref()
            && *at == head
        {
            let (path, stale) = (repo.clone(), stale.clone());
            let read = crate::blocking::run(cx, move || {
                let mut docs = Docs::read(Path::new(&path));
                let mut missing = false;
                for d in (docs.all.iter_mut()).filter(|d| d.error.is_none() && !d.covers.is_empty())
                {
                    match stale.get(&(d.path.clone(), d.covers.clone())) {
                        Some(newer) => d.newer = newer.clone(),
                        None => missing = true,
                    }
                }
                (docs, missing)
            });
            let (scope, repo, cached) = (scope.clone(), repo.clone(), cached.clone());
            return crate::spawn_or(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    let (docs, missing) = read.await;
                    if !missing {
                        return Ok(docs);
                    }
                    let full = cx.update(|cx| scope.docs(cx, repo)).await?;
                    remember(&cached, head, &full);
                    Ok(full)
                },
            );
        }
        let load = scope.docs(cx, repo.clone());
        let cached = cached.clone();
        crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |_| {
                let docs = load.await?;
                if let Some(head) = head {
                    remember(&cached, head, &docs);
                }
                Ok(docs)
            },
        )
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
