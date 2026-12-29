//! The branches agents may work on besides the usual ones, and the versions said yes to.

use detached_core::council::marks::Council;
use detached_core::settings::repo_defaults::{DefaultEdit, ExceptionEdit, TrustSetting, effective};
use detached_core::store;
use gpui_kit::{Context, IntoElement, ParentElement, SharedString};
use kernel::calls::SettingsEdit;
use kernel::settings::Settings;
use kernel::sharing::SharingEdit;
use kernel::workspace::Workspace;
use kit::controls::select;
use kit::patterns::{Setting, setting, settings};

use super::Page;
use crate::settings::project::{ABOUT, NAME};
use crate::util::notice_failure;

impl Page {
    /// The remote whose branches a trusted repository or workspace calls its own.
    fn own_remote(
        &self,
        (name, of): (String, String),
        trust: TrustSetting,
        edit: impl Fn(TrustSetting) -> SettingsEdit + 'static,
        remotes: Option<&[String]>,
        cx: &Context<Self>,
    ) -> Setting {
        let id = |what| SharedString::from(format!("sharing.marks.{of}.{what}"));
        let none = remotes.is_some_and(<[_]>::is_empty);
        let remotes = remotes.unwrap_or_default().to_vec();
        let names = std::iter::once("Default (origin)".to_owned()).chain(remotes.iter().cloned());
        let at = (trust.remote.as_ref()).map(|own| remotes.iter().position(|r| r == own));
        let scope = self.scope.clone();
        let pick = select(id("remote"), "Remote", names.collect::<Vec<_>>())
            .picked(at.map_or(Some(0), |at| at.map(|n| n + 1)))
            .disabled(self.waits(cx) || remotes.is_empty())
            .on_pick(move |n: usize, _, cx| {
                let remote = n.checked_sub(1).map(|n| remotes[n].clone());
                let edit = edit(TrustSetting {
                    remote,
                    ..trust.clone()
                });
                notice_failure(scope.edit_settings(cx, edit), cx);
            });
        setting(id("row"), name)
            .about(match none {
                true => "This repository has no remotes",
                false => "Agents may work on branches of this remote",
            })
            .control(pick)
    }

    pub(super) fn trusted(
        &self,
        council: &Council,
        remotes: Option<&[String]>,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let repo = &self.repo;
        let saved = Settings::in_scope(cx, self.scope.id());
        let holds = |w: &&detached_core::settings::Workspace| {
            let inside = (w.folders.iter()).any(|f| std::path::Path::new(repo).starts_with(f));
            inside && !w.excluded_repos.contains(repo)
        };
        let found: Vec<_> = (saved.into_iter())
            .flat_map(|s| s.workspaces.iter().filter(holds).map(move |w| (s, w)))
            .map(|(s, w)| (w, effective(s, &w.id, repo).trust))
            .collect();
        // One answer of its own decides for every workspace.
        let own = found.iter().any(|(_, trust)| trust.is_own());
        let marks = (found.into_iter())
            .filter(|(_, trust)| trust.is_own() == own && trust.value.trusted)
            .map(|(w, trust)| {
                let (workspace, repo) = (w.id.clone(), repo.clone());
                let (name, of) = match own {
                    true => ("This repository".to_owned(), "repo".to_owned()),
                    false => (
                        format!("Workspace {}", w.name),
                        format!("workspace.{}", w.name),
                    ),
                };
                let edit = move |trust| match own {
                    true => SettingsEdit::RepoException {
                        workspace: workspace.clone(),
                        repo: repo.clone(),
                        edit: ExceptionEdit::Trust(Some(trust)),
                    },
                    false => SettingsEdit::RepoDefault {
                        workspace: workspace.clone(),
                        edit: DefaultEdit::Trust(trust),
                    },
                };
                self.own_remote((name, of), trust.value, edit, remotes, cx)
            })
            .take(if own { 1 } else { usize::MAX });
        let marks: Vec<_> = marks.collect();
        let branches = council
            .branches
            .iter()
            .filter(|b| b.repo == *repo)
            .map(|b| {
                let (repo, branch) = (b.repo.clone(), b.branch.clone());
                let id = SharedString::from(format!("sharing.marks.branch.{branch}"));
                let forget = move |p: &mut Self, cx: &mut Context<Self>| {
                    let (repo, branch) = (repo.clone(), branch.clone());
                    p.write("marks", cx, SharingEdit::RemoveBranch { repo, branch });
                };
                let row = SharedString::from(format!("sharing.marks.branch.{}.row", b.branch));
                setting(row, format!("Branch {}", b.branch))
                    .about(format!("As it was at {}", kit::fmt::short_sha(&b.head, 8)))
                    .control(self.button(id, "Take back", forget, cx).quiet())
            });
        let rows: Vec<_> = marks.into_iter().chain(branches).collect();
        let fault = self.fault("marks");
        (!rows.is_empty() || fault.is_some()).then(|| {
            settings()
                .title(NAME)
                .about(ABOUT)
                .children(rows)
                .children(fault)
        })
    }

    /// Every version said yes to, on this machine.
    pub(super) fn accepted(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let items = Settings::in_scope(cx, self.scope.id())
            .map(store::accepted_items)
            .unwrap_or_default();
        let fault = self.fault("accepted");
        if items.is_empty() && fault.is_none() {
            return None;
        }
        let rows: Vec<_> = (items.into_keys().enumerate())
            .map(|(i, path)| {
                let name = Workspace::get(cx)
                    .name_of_in(self.scope.id(), &path)
                    .to_owned();
                let of = path.clone();
                let revoke = move |p: &mut Self, cx: &mut Context<Self>| {
                    p.write("accepted", cx, SharingEdit::Revoke(of.clone()));
                };
                let id = ("sharing.accepted.revoke", i);
                setting(("sharing.accepted", i), name)
                    .says(("sharing.accepted.path", i), path)
                    .control(self.button(id, "Take back", revoke, cx).quiet())
            })
            .collect();
        Some(settings().title("Accepted").children(rows).children(fault))
    }
}
