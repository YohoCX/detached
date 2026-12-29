//! What the MR list, chip and page share.

use detached_core::types::MergeRequest;
use gpui_kit::{AnyView, App, AppContext, Window};
use kernel::calls::ScopeId;
use kernel::doc::{DocRef, Location};
use kernel::nav;
use kernel::workspace::Workspace;

use super::mr_page::MrPage;
use crate::files::Links;
use crate::pages::{self, Page};

pub fn is_gitlab(mr: &MergeRequest) -> bool {
    kernel::forge::is_gitlab(&mr.provider)
}

/// Where an MR's text resolves links: its project, and the forge's base URL, sub-path included.
pub fn links(mr: &MergeRequest) -> Links {
    let p = mr.project_url.strip_suffix('/').unwrap_or(&mr.project_url);
    let base = match p.strip_suffix(&format!("/{}", mr.target_project.path)) {
        Some(base) => base,
        None => {
            let host = p.find("://").map_or(0, |i| i + 3);
            &p[..p[host..].find('/').map_or(p.len(), |i| host + i)]
        }
    };
    Links::Forge {
        project_url: p.into(),
        base_url: base.into(),
        gitlab: is_gitlab(mr),
    }
}

pub fn number(mr: &MergeRequest) -> String {
    mr.label()
}

/// `!N` or `#N` for a repository whose MR may not be loaded yet.
pub(crate) fn number_in(scope: &ScopeId, repo: &str, number: u64, cx: &App) -> String {
    kernel::forge::number_in(cx, scope, repo, number, false)
}

/// The title without a draft's prefix (`Draft:`, `[draft]`, `(draft)`, `WIP:`, `[WIP]`).
pub fn bare_title(mr: &MergeRequest) -> &str {
    if mr.draft {
        detached_core::forge::strip_draft(&mr.title)
    } else {
        &mr.title
    }
}

pub(super) fn page(repo: &str, number: u64) -> Page {
    Page::of(pages::MERGE_REQUEST, format!("{number} {repo}"))
}

/// The view behind [`page`].
pub(super) fn page_view(page: &Page, window: &mut Window, cx: &mut App) -> AnyView {
    let (number, repo) = (page.of.as_deref())
        .and_then(|of| of.split_once(' '))
        .unwrap_or_default();
    let (repo, number) = (repo.to_owned(), number.parse().unwrap_or_default());
    cx.new(|cx| MrPage::new(repo, number, false, window, cx))
        .into()
}

/// Whether the mission is in sight with nothing over it, so that a new thing gets a tab beside its chat.
pub(super) fn beside_chat(window: &Window, cx: &App) -> bool {
    pages::is_open(pages::MISSION, window, cx) && !pages::is_floating(window, cx)
}

/// Shows an MR of the mission in its panel, and any other over what is in sight.
pub fn show_mr(cx: &mut App, window: &mut Window, repo: String, number: u64) {
    let own = Workspace::get(cx)
        .session_repos()
        .iter()
        .any(|r| r.path == repo);
    if !(own && beside_chat(window, cx)) {
        return look_at(repo, number, window, cx);
    }
    let loc = location(repo, number);
    nav::visit(cx, &loc);
    crate::dock::show(loc.into(), window, cx);
}

/// Puts an MR over what is in sight.
pub(super) fn look_at(repo: String, number: u64, window: &mut Window, cx: &mut App) {
    let title = number_in(Workspace::get(cx).scope().id(), &repo, number, cx);
    let page = page(&repo, number);
    let view = page_view(&page, window, cx);
    pages::peek(Some(page), title.into(), view, None, window, cx);
}

pub(super) fn location(repo: String, number: u64) -> Location {
    let doc = DocRef::Mr {
        repo: repo.clone(),
        number,
    };
    Location {
        repo,
        rev: None,
        path: String::new(),
        line: None,
        doc: Some(doc),
    }
}

#[cfg(test)]
mod tests {
    use detached_core::types::{MrState, Project, Provider};

    use super::*;

    fn mr(title: &str, draft: bool) -> MergeRequest {
        let project = Project {
            host: "h".into(),
            path: "g/a".into(),
        };
        MergeRequest {
            provider: Provider::GitlabSelfHosted,
            number: 7,
            title: title.into(),
            description: String::new(),
            state: MrState::Open,
            draft,
            author: String::new(),
            source_project: project.clone(),
            source_branch: String::new(),
            target_project: project,
            target_branch: String::new(),
            base_sha: String::new(),
            start_sha: String::new(),
            head_sha: String::new(),
            labels: vec![],
            reviewers: vec![],
            approved_by: vec![],
            approved: false,
            approvals_required: None,
            has_conflicts: false,
            blocking: None,
            merge_methods: vec![],
            squash: false,
            delete_source_branch: false,
            can_delete_source_branch: false,
            auto_merge: false,
            pipeline: None,
            web_url: String::new(),
            project_url: String::new(),
            updated: 0,
        }
    }

    #[test]
    fn strips_the_draft_prefix_of_drafts_only() {
        assert_eq!(bare_title(&mr("Draft: Add x", true)), "Add x");
        assert_eq!(bare_title(&mr("[DRAFT]  Add x", true)), "Add x");
        assert_eq!(bare_title(&mr("Draft: Add x", false)), "Draft: Add x");
        let github = MergeRequest {
            provider: Provider::GithubEnterprise,
            ..mr("x", false)
        };
        assert_eq!(
            (number(&mr("x", false)), number(&github)),
            ("!7".into(), "#7".into())
        );
    }

    #[test]
    fn strips_legacy_wip_prefixes_of_drafts_only() {
        assert_eq!(bare_title(&mr("WIP: Add x", true)), "Add x");
        assert_eq!(bare_title(&mr("[WIP]  Add x", true)), "Add x");
        assert_eq!(bare_title(&mr("wip: Add x", true)), "Add x");
        assert_eq!(bare_title(&mr("WIP: Add x", false)), "WIP: Add x");
    }

    #[test]
    fn links_resolve_under_the_project_and_the_base_url_with_its_sub_path() {
        let at = |url: &str, github: bool| {
            let m = MergeRequest {
                project_url: url.into(),
                provider: match github {
                    true => Provider::GithubEnterprise,
                    false => Provider::GitlabSelfHosted,
                },
                ..mr("x", false)
            };
            links(&m)
        };
        let forge = |project: &str, base: &str, gitlab| Links::Forge {
            project_url: project.into(),
            base_url: base.into(),
            gitlab,
        };
        let sub = "https://git.example.com/gitlab/g/a";
        assert_eq!(
            at(&format!("{sub}/"), false),
            forge(sub, "https://git.example.com/gitlab", true)
        );
        assert_eq!(
            at("https://github.com/g/a", true),
            forge("https://github.com/g/a", "https://github.com", false)
        );
        let moved = "http://127.0.0.1:9/ghe/other/app";
        assert_eq!(at(moved, true), forge(moved, "http://127.0.0.1:9", false));
    }
}
