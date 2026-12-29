//! What opens under a plugin or a source: where it is, its secrets, its tools, what an update changes.

use std::path::PathBuf;

use detached_core::plugins::SectionDiff;
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, ParentElement, SharedString, Styled, div,
};
use kit::Tone;
use kit::basis::{code, column, row, small};
use kit::controls::{Button, FieldState, button, field};
use kit::fmt::short_sha;
use kit::patterns::{said, setting, settings, sheet};
use kit::tokens::{space, width};

use super::{GitForm, Page, SecretsForm, TestResult, UpdateView};

/// The acts of a form, the main one last.
fn foot(acts: impl IntoIterator<Item = Button>) -> impl IntoElement {
    row().w_full().justify_end().py(space::SM).children(acts)
}

impl Page {
    fn cancel(&self, id: &'static str, close: fn(&mut Self), cx: &Context<Self>) -> Button {
        button(id, "Cancel")
            .quiet()
            .disabled(self.busy)
            .on_click(cx.listener(move |page, _, _, cx| {
                page.error = None;
                close(page);
                cx.notify();
            }))
    }

    pub(super) fn git_sheet(
        &self,
        form: &GitForm,
        fault: Option<AnyElement>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let line = |id: &'static str, name: &'static str, input: &Entity<FieldState>| {
            setting(SharedString::from(format!("{id}.row")), name)
                .control(div().w(width::letters(40)).child(field(id, input, name)))
        };
        let close = |page: &mut Self| page.git_open = false;
        let install = button("plugins.git.submit", "Continue")
            .main()
            .busy(self.busy)
            .on_click(cx.listener(|page, _, w, cx| page.install_git(w, cx)));
        let this = cx.weak_entity();
        sheet("plugins.git", "Plugin from Git", move |_, cx| {
            _ = this.update(cx, |page, cx| {
                close(page);
                page.error = None;
                cx.notify();
            });
        })
        .wide()
        .child(
            settings()
                .child(line("plugins.git.url", "Address", &form.url))
                .child(line("plugins.git.rev", "Tag, branch or commit", &form.rev))
                .child(
                    line("plugins.git.subdir", "Folder", &form.subdir)
                        .about("If it is not at the top"),
                ),
        )
        .children(fault)
        .act(self.cancel("plugins.git.cancel", close, cx))
        .act(install)
    }

    /// Asks for a folder of another machine by its path.
    pub(super) fn host_path(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        self.source.as_ref()?;
        let go = button("plugins.useHostPath", "Continue")
            .main()
            .busy(self.busy)
            .on_click(cx.listener(|page, _, w, cx| {
                if let Some(change) = page.source.clone() {
                    let folder = PathBuf::from(page.path.read(cx).value().trim());
                    page.apply(change, Some(folder), w, cx);
                }
            }));
        Some(
            setting("plugins.hostPath.row", "Folder on that machine")
                .under(field("plugins.hostPath", &self.path, "Folder"))
                .under(foot([
                    self.cancel("plugins.cancelHostPath", |page| page.source = None, cx),
                    go,
                ])),
        )
    }

    pub(super) fn secrets_form(
        &self,
        form: &SecretsForm,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = form.fields.iter().enumerate().map(|(n, of)| {
            let secret = &of.secret;
            let id = |what: &str| {
                SharedString::from(format!(
                    "plugins.secret{what}.{}.{}",
                    form.plugin_id, secret.name
                ))
            };
            let name = match secret.title.is_empty() {
                true => secret.name.clone(),
                false => secret.title.clone(),
            };
            let need = secret.required.then_some("Needed");
            let about = Some(secret.description.as_str()).filter(|d| !d.is_empty());
            let line: Vec<_> = [about, need].into_iter().flatten().collect();
            let input = field(id(""), &of.input, name.clone());
            let clears = (of.saved && !secret.required).then(|| {
                let label = if of.cleared { "Keep it" } else { "Forget it" };
                button(id(".clear"), label)
                    .quiet()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |page, _, w, cx| {
                        page.toggle_clear_secret(n, w, cx);
                    }))
            });
            setting(id(".row"), name)
                .about(line.join(". "))
                .under(row().w_full().child(input).children(clears))
        });
        let save = button("plugins.secrets.save", "Save")
            .main()
            .busy(self.busy)
            .on_click(cx.listener(|page, _, _, cx| page.save_secrets(cx)));
        column().children(rows).child(foot([
            self.cancel("plugins.secrets.cancel", |page| page.secrets = None, cx),
            save,
        ]))
    }

    pub(super) fn tools(&self, found: &TestResult, cx: &Context<Self>) -> impl IntoElement + use<> {
        let rows = found.tools.iter().map(|tool| {
            let id = |what: &str| {
                SharedString::from(format!(
                    "plugins.tool{what}.{}.{}",
                    found.plugin_id, tool.name
                ))
            };
            let asks = match (tool.always_confirm, tool.read_only) {
                (true, _) => "Always asks",
                (_, true) => "Only reads",
                _ => "Asks",
            };
            setting(id(""), tool.name.clone())
                .about(tool.description.clone())
                .control(said(id(".mode"), asks, Tone::Dim))
        });
        let none = (found.tools.is_empty())
            .then(|| said("plugins.tools.none", "It offers no tools", Tone::Dim));
        let close = button("plugins.tools.close", "Hide its tools")
            .quiet()
            .on_click(cx.listener(|page, _, _, cx| {
                page.tested = None;
                cx.notify();
            }));
        column().children(none).children(rows).child(foot([close]))
    }

    pub(super) fn update_panel(
        &self,
        id: &dyn Fn(&str) -> SharedString,
        view: &UpdateView,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let UpdateView::Available(found) = view else {
            let line = said(id("upToDate"), "It is the newest", Tone::Dim);
            return column().child(line);
        };
        let (target, next) = found.as_ref();
        let mut line = format!(
            "From {} ({}) to {} ({})",
            next.current_rev,
            short_sha(&next.current_commit, 7),
            next.next_rev,
            short_sha(&next.next_commit, 7),
        );
        let diff = &next.diff;
        if diff.old_version != diff.new_version {
            let version = |v: &str| if v.is_empty() { "none" } else { v }.to_owned();
            let (old, new) = (version(&diff.old_version), version(&diff.new_version));
            line.push_str(&format!(", version {old} to {new}"));
        }
        let parts: [(&str, &SectionDiff); 7] = [
            ("What it runs", &diff.commands),
            ("Binaries", &diff.binaries),
            ("Secrets", &diff.secrets),
            ("Hooks", &diff.hooks),
            ("Tool servers", &diff.mcp),
            ("Skills", &diff.skills),
            ("Playbooks", &diff.playbooks),
        ];
        let parts = parts
            .into_iter()
            .filter(|(_, d)| !d.is_empty())
            .map(|(name, d)| {
                let lines = |sign, tone: Tone, of: &[String]| -> Vec<_> {
                    of.iter()
                        .map(|text| code(format!("{sign} {text}")).tone(tone).wraps())
                        .collect()
                };
                column()
                    .child(small(name))
                    .children(lines('-', Tone::Bad, &d.removed))
                    .children(lines('+', Tone::Good, &d.added))
                    .children(lines('~', Tone::Waits, &d.changed))
            });
        let note = diff.is_empty().then_some(match next.files_changed {
            true => "Its files changed: you look at it once more after the update",
            false => "Its files are the same",
        });
        let (target, rev, commit) = (
            target.clone(),
            next.next_rev.clone(),
            next.next_commit.clone(),
        );
        let go = button("plugins.git.applyUpdate", "Update")
            .main()
            .busy(self.busy)
            .on_click(cx.listener(move |page, _, w, cx| {
                page.apply_git_update(target.clone(), rev.clone(), commit.clone(), w, cx);
            }));
        column()
            .child(said(id("updateSummary"), line, Tone::Ink))
            .children(parts)
            .children(note.map(|note| small(note).dim().wraps()))
            .child(foot([
                self.cancel("plugins.git.dismissUpdate", |page| page.update = None, cx),
                go,
            ]))
    }
}
