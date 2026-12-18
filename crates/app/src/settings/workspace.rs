//! The Workspace settings page: current workspace repos, knowledge base, removed repos, and defaults.

use detached_core::chat_settings::Preset;
use detached_core::council::marks::{self, Council};
use detached_core::knowledge;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::calls::{Machine, WorkspaceEdit};
use kernel::settings::Settings;
use kernel::sharing::{SharingEdit, TrustEdit, TrustTarget};
use kernel::workspace::Workspace;

use ui::key_hints::HintClick;
use ui::page::{Tone, button, card, empty_section, item, layout, muted, path, state, tag, toggle};
use ui::{self, Icon, space, theme};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Page {
        busy: false,
        _workspace: Workspace::observe(cx, |_, cx| cx.notify()),
        _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
    })
    .into()
}

struct Page {
    busy: bool,
    _workspace: Subscription,
    _settings: Subscription,
}

impl Page {
    fn edit_trust(&mut self, name: String, edit: TrustEdit, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let done = scope.edit_sharing(
            cx,
            SharingEdit::Trust {
                target: TrustTarget::Workspace(name),
                edit,
            },
        );
        self.busy = true;
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                if let Err(e) = result {
                    Activity::global(cx).update(cx, |a, cx| a.say(e.to_string(), true, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let w = Workspace::get(cx);
        let scope = w.scope().clone();
        let ws_id = scope.id().workspace.clone();
        let ws_name = w.name(cx).unwrap_or("Workspace").to_owned();
        let repos: Vec<_> = w
            .repos()
            .iter()
            .filter(|r| r.worktree_of.is_none())
            .cloned()
            .collect();
        let settings = Settings::in_scope(cx, scope.id());
        let workspaces = settings.map_or(&[][..], |s| s.workspaces.as_slice());
        let current_ws = workspaces.iter().find(|ws| ws.id == ws_id);
        let folders = current_ws.map_or(&[][..], |ws| ws.folders.as_slice());

        let mut page = layout(
            "settings.workspace",
            &format!("Workspace · {ws_name}"),
            "Repositories, knowledge base, and defaults for this workspace.",
            None,
            cx,
        );
        if let Machine::Host(host) = &scope.id().machine {
            page = page.child(tag("settings.workspace.host", host.clone(), cx));
        }

        // Repositories in this workspace
        let mut repo_rows: Vec<_> = repos
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let repo_path = r.path.clone();
                let label = div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .when(r.read_only, |d| {
                        d.child(
                            div()
                                .text_color(t.muted)
                                .child(Icon::Book.size(ui::theme::control::ICON)),
                        )
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(r.name.clone()),
                    )
                    .when(r.read_only, |d| {
                        d.child(ui::badge("Read only", t.muted, cx))
                    });
                item(label, None, cx)
                    .id(("settings.workspace.repo", i))
                    .test_support()
                    .aria_label(r.name.clone())
                    .child(path(
                        ("settings.workspace.repo.path", i),
                        r.path.clone(),
                        cx,
                    ))
                    .child(button(
                        ("settings.workspace.repo.open", i),
                        "Project settings",
                        true,
                        cx,
                        move |_, _, cx| super::open_project(cx, repo_path.clone()),
                    ))
                    .into_any_element()
            })
            .collect();
        if repo_rows.is_empty() {
            repo_rows.push(
                item(muted("No repositories in this workspace.", cx), None, cx).into_any_element(),
            );
        }
        let folders_about = (!folders.is_empty()).then(|| {
            let n = folders.len();
            format!(
                "{n} {} watched in this workspace.",
                if n == 1 { "folder" } else { "folders" }
            )
            .into()
        });
        page = page.child(card(Some("Repositories"), folders_about, repo_rows, cx));

        // Knowledge base repos in this workspace
        let kb_entries = settings
            .map(|s| knowledge::paths(s, &ws_id))
            .unwrap_or_default();
        let kb_rows: Vec<_> = kb_entries
            .into_iter()
            .enumerate()
            .map(|(i, entry)| {
                let p = entry.clone();
                let scope = scope.clone();
                item(path("path", entry.clone(), cx), None, cx)
                    .id(("settings.knowledge.entry", i))
                    .test_support()
                    .aria_label(entry)
                    .child(ui::badge("Read only", t.muted, cx))
                    .child(button(
                        "writable",
                        "Make writable",
                        true,
                        cx,
                        move |_, _, cx| {
                            let edit = WorkspaceEdit::SetReadOnly {
                                path: p.clone(),
                                read_only: false,
                            };
                            crate::repos::workspace_then(&scope, edit, cx, |_, _| {}).detach();
                        },
                    ))
                    .into_any_element()
            })
            .collect();
        let kb_about =
            "Agents read knowledge base repositories for context; nothing writes to them.";
        let kb = if kb_rows.is_empty() {
            empty_section(
                "settings.knowledge",
                "Knowledge base",
                "No read-only knowledge base repositories in this workspace.",
                Some(kb_about),
                cx,
            )
            .relative()
            .child(ui::anchor("settings.knowledge"))
            .into_any_element()
        } else {
            card(Some("Knowledge base"), Some(kb_about.into()), kb_rows, cx)
                .id("settings.knowledge")
                .test_support()
                .relative()
                .child(ui::anchor("settings.knowledge"))
                .into_any_element()
        };
        page = page.child(kb);

        // Removed repositories
        let several = workspaces.len() > 1;
        let removed_rows: Vec<_> = workspaces
            .iter()
            .flat_map(|ws| {
                ws.excluded_repos
                    .iter()
                    .map(move |p| (ws.name.clone(), ws.id.clone(), p.clone()))
            })
            .enumerate()
            .map(|(i, (ws, id, path_))| {
                let (w, p) = (id, path_.clone());
                let scope = scope.clone();
                item(path("path", path_.clone(), cx), None, cx)
                    .id(("settings.excluded", i))
                    .test_support()
                    .aria_label(path_)
                    .when(several, |r| r.child(tag("workspace", ws, cx)))
                    .child(button("restore", "Restore", true, cx, move |_, _, cx| {
                        let edit = WorkspaceEdit::IncludeRepo {
                            workspace: w.clone(),
                            path: p.clone(),
                        };
                        crate::repos::workspace_then(&scope, edit, cx, |_, _| {}).detach();
                    }))
                    .into_any_element()
            })
            .collect();
        let removed_about = "Taken off the sidebar; Restore lists one again.";
        let removed = if removed_rows.is_empty() {
            empty_section(
                "settings.removed",
                "Removed repositories",
                "None.",
                Some(removed_about),
                cx,
            )
            .into_any_element()
        } else {
            card(
                Some("Removed repositories"),
                Some(removed_about.into()),
                removed_rows,
                cx,
            )
            .id("settings.removed")
            .test_support()
            .into_any_element()
        };
        page = page.child(removed);

        // Workspace defaults: council trust & session chat defaults
        let council: Council = settings
            .and_then(|s| s.block(marks::BLOCK))
            .unwrap_or_default();
        let mark = council.workspaces.iter().find(|m| m.name == ws_name);
        let trusted = mark.is_some();
        let trust_name = ws_name.clone();
        let mut default_rows = vec![
            item(
                "Council trust",
                Some(
                    "Trusted workspaces run councils unsandboxed across their repositories.".into(),
                ),
                cx,
            )
            .child(if trusted {
                state("trusted", Tone::Good, cx)
            } else {
                state("not trusted", Tone::Muted, cx)
            })
            .child(button(
                "settings.workspace.trust",
                if trusted { "Stop trusting" } else { "Trust" },
                !self.busy,
                cx,
                move |this, _, cx| {
                    this.edit_trust(trust_name.clone(), TrustEdit::Trusted(!trusted), cx);
                },
            ))
            .into_any_element(),
        ];
        if let Some(mark) = mark {
            let forks = mark.forks;
            let forks_name = ws_name.clone();
            default_rows.push(
                item("Include forks in trusted councils", None, cx)
                    .child(
                        toggle(
                            "settings.workspace.forks",
                            forks,
                            "Include forks",
                            window,
                            cx,
                        )
                        .when(!self.busy, |t| {
                            t.on_hint_click(cx.listener(move |this, _, _, cx| {
                                this.edit_trust(forks_name.clone(), TrustEdit::Forks(!forks), cx);
                            }))
                        }),
                    )
                    .into_any_element(),
            );
        }
        let preset = Settings::in_scope(cx, scope.id())
            .map(Preset::read)
            .unwrap_or_default();
        let provider_summary = if preset.provider.is_empty() {
            "Default provider".to_owned()
        } else {
            let model = preset
                .providers
                .get(&preset.provider)
                .and_then(|c| c.model.as_deref())
                .unwrap_or("provider default");
            format!("{} · {model}", preset.provider)
        };
        default_rows.push(
            item("Session chat defaults", Some(provider_summary.into()), cx)
                .child(button(
                    "settings.workspace.chatDefaults",
                    "Edit in Chat",
                    true,
                    cx,
                    |_, _, cx| super::switch_page(cx, "chat"),
                ))
                .into_any_element(),
        );
        page.child(
            card(Some("Session defaults"), None, default_rows, cx)
                .id("settings.workspace.defaults")
                .test_support(),
        )
    }
}
