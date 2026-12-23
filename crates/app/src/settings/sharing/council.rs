//! What councils may trust besides the repository itself, and how much they may take.

use detached_core::council::marks::Council;
use detached_core::settings::repo_defaults::{DefaultEdit, ExceptionEdit, TrustSetting, effective};
use detached_core::store;
use gpui_kit::{Context, IntoElement, ParentElement, SharedString, Styled, div};
use kernel::calls::SettingsEdit;
use kernel::settings::Settings;
use kernel::sharing::SharingEdit;
use kernel::workspace::Workspace;
use kit::controls::{field, select};
use kit::patterns::{Setting, setting, settings};
use kit::tokens::width;

use super::Page;
use crate::settings::notice_failure;

impl Page {
    /// The remote whose branches a trusted repository or workspace calls its own.
    fn own_remote(
        &self,
        (name, of): (String, String),
        trust: TrustSetting,
        edit: impl Fn(TrustSetting) -> SettingsEdit + 'static,
        remotes: &[String],
        cx: &Context<Self>,
    ) -> Setting {
        let id = |what| SharedString::from(format!("sharing.marks.{of}.{what}"));
        let names = std::iter::once("Default (origin)".to_owned()).chain(remotes.iter().cloned());
        let at = (trust.remote.as_ref()).map(|own| remotes.iter().position(|r| r == own));
        let remotes = remotes.to_vec();
        let scope = Workspace::get(cx).scope().clone();
        let pick = select(id("remote"), "Remote", names.collect::<Vec<_>>())
            .picked(at.map_or(Some(0), |at| at.map(|n| n + 1)))
            .disabled(self.busy || remotes.is_empty())
            .on_pick(move |n: usize, _, cx| {
                let remote = n.checked_sub(1).map(|n| remotes[n].clone());
                let edit = edit(TrustSetting {
                    remote,
                    ..trust.clone()
                });
                notice_failure(scope.edit_settings(cx, edit), cx);
            });
        setting(id("row"), name)
            .about("Branches of this remote are trusted")
            .control(pick)
    }

    pub(super) fn trusted(
        &self,
        council: &Council,
        remotes: &[String],
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let repo = self.target.1.as_ref()?;
        let saved = Settings::in_scope(cx, &self.target.0);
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
                    .control(self.button(id, "Stop trusting", forget, cx).quiet())
            });
        let rows: Vec<_> = marks.into_iter().chain(branches).collect();
        let fault = self.fault("marks");
        (!rows.is_empty() || fault.is_some()).then(|| {
            settings()
                .title("Trusted by councils")
                .about("They work on these without a sandbox")
                .children(rows)
                .children(fault)
        })
    }

    pub(super) fn identities(
        &self,
        council: &Council,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows: Vec<_> = (council.identities.iter().enumerate())
            .map(|(i, email)| {
                let row = setting(("sharing.identities.row", i), email.clone());
                let of = email.clone();
                if self.removing.as_ref() != Some(email) {
                    let ask = move |p: &mut Self, cx: &mut Context<Self>| {
                        p.removing = Some(of.clone());
                        cx.notify();
                    };
                    let id = ("sharing.identities.remove", i);
                    return row.control(self.button(id, "Remove", ask, cx).quiet());
                }
                let keep = |p: &mut Self, cx: &mut Context<Self>| {
                    p.removing = None;
                    cx.notify();
                };
                let remove = move |p: &mut Self, cx: &mut Context<Self>| {
                    p.removing = None;
                    p.write("identities", cx, SharingEdit::RemoveIdentity(of.clone()));
                };
                let (no, yes) = ("sharing.identities.cancel", "sharing.identities.confirm");
                row.control(self.button((no, i), "Keep it", keep, cx))
                    .control(self.button((yes, i), "Remove", remove, cx).bad())
            })
            .collect();
        let add = |p: &mut Self, cx: &mut Context<Self>| {
            let email = p.email.read(cx).value().trim().to_string();
            p.write("identities", cx, SharingEdit::AddIdentity(email));
        };
        let email = field("sharing.identities.email", &self.email, "Email");
        let new = setting("sharing.identities.new", "Another email")
            .control(div().w(width::letters(30)).child(email))
            .control(self.button("sharing.identities.add", "Add", add, cx));
        settings()
            .title("Your commits")
            .about("Councils know a commit is yours by the email git has, and by these")
            .children(rows)
            .child(new)
            .children(self.fault("identities"))
    }

    pub(super) fn limits(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows = [
            ("cap", "At once", "Agents in councils; empty is no limit"),
            (
                "stall",
                "Silence",
                "Seconds before an agent counts as stuck",
            ),
            ("tool", "One tool", "Seconds a tool may run"),
        ];
        let rows = self
            .limits
            .iter()
            .zip(rows)
            .map(|(input, (id, name, about))| {
                let of = SharedString::from(format!("sharing.limits.{id}"));
                let row = SharedString::from(format!("sharing.limits.{id}.row"));
                setting(row, name)
                    .about(about)
                    .control(div().w(width::letters(10)).child(field(of, input, name)))
            });
        let save = self.button("sharing.limits.save", "Save", Self::save_limits, cx);
        settings()
            .title("Limits of councils")
            .action(save)
            .children(rows)
            .children(self.fault("limits"))
    }

    fn save_limits(&mut self, cx: &mut Context<Self>) {
        let [cap, stall, tool] =
            (self.limits.each_ref()).map(|i| i.read(cx).value().trim().to_owned());
        let cap = (!cap.is_empty()).then(|| cap.parse::<usize>()).transpose();
        match (cap, stall.parse::<u64>(), tool.parse::<u64>()) {
            (Ok(cap), Ok(stall), Ok(tool)) => {
                self.write("limits", cx, SharingEdit::Limits { cap, stall, tool });
            }
            _ => self.fail("limits", "Whole numbers only, zero or more", cx),
        }
    }

    /// Every version said yes to, on this machine.
    pub(super) fn accepted(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let items = Settings::in_scope(cx, &self.target.0)
            .map(store::accepted_items)
            .unwrap_or_default();
        let fault = self.fault("accepted");
        if items.is_empty() && fault.is_none() {
            return None;
        }
        let rows: Vec<_> = (items.into_keys().enumerate())
            .map(|(i, path)| {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned();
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
        Some(
            settings()
                .title("Accepted on this machine")
                .children(rows)
                .children(fault),
        )
    }
}
