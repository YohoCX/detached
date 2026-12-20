use std::path::PathBuf;

use detached_core::adapters;
use detached_core::plugins::catalog::{Entry, Version};
use detached_core::plugins::{Plugin, Scope, State};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::blocking;
use ui::fmt::short_sha;
use ui::key_hints::HintClick;
use ui::page::{button, card, item, item_actions, labeled, primary, tag};
use ui::{space, text, theme};

use super::{Change, Page, plugin_title};

fn plugin_about(p: &Plugin) -> String {
    let parts = [
        (
            p.manifest
                .tabs
                .iter()
                .filter(|t| t.source.is_some())
                .count(),
            "table",
        ),
        (
            p.manifest.tabs.iter().filter(|t| t.tui.is_some()).count(),
            "TUI",
        ),
        (p.manifest.actions.len(), "action"),
        (p.manifest.schedules.len(), "schedule"),
        (p.manifest.themes.len(), "theme"),
        (
            usize::from(p.manifest.worktree.is_some()),
            "worktree provider",
        ),
        (usize::from(p.manifest.tracker.is_some()), "issue tracker"),
        (usize::from(p.manifest.mcp.is_some()), "MCP server"),
        (p.manifest.hooks.len(), "hook"),
        (usize::from(p.manifest.docs.is_some()), "docs provider"),
    ];
    let mut about = vec![p.manifest.description.clone(), p.manifest.version.clone()];
    about.extend(
        parts
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, part)| format!("{n} {part}{}", if n == 1 { "" } else { "s" })),
    );
    about.push(match &p.state {
        State::Off => "Off".into(),
        State::On => "On".into(),
        State::Consent => "Review required".into(),
        State::Broken(e) => e.clone(),
    });
    if p.shadowed {
        about.push("Overridden in this workspace".into());
    }
    about
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn plugin_hooks(p: &Plugin, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .gap(space::XXS)
        .px(space::LG)
        .pb(space::MD)
        .children(p.manifest.hooks.iter().map(|h| {
            let mut label = format!("{} · {}", h.id, h.on.join(", "));
            if !h.branches.is_empty() {
                label.push_str(&format!(" ({})", h.branches.join(", ")));
            }
            labeled(
                SharedString::from(format!("plugins.hook.{}.{}", p.manifest.id, h.id)),
                label,
            )
            .text_size(text::small())
            .text_color(t.muted)
        }))
        .into_any_element()
}

fn open_plugin_folder(dir: PathBuf, cx: &App) {
    let task = blocking::run(cx, move || {
        detached_core::api::open_folder(&dir.to_string_lossy())
    });
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = task.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
}

fn section_action(
    id: &'static str,
    label: &'static str,
    tip: &'static str,
    enabled: bool,
    cx: &Context<Page>,
    click: impl Fn(&mut Page, &mut Window, &mut Context<Page>) + 'static,
) -> AnyElement {
    let b = ui::titled(ui::quiet_button(id, label, cx), tip).map(|b| match enabled {
        true => b.on_hint_click(cx.listener(move |p, _, w, cx| click(p, w, cx))),
        false => b.opacity(0.5),
    });
    ui::disabled(b, !enabled).test_support().into_any_element()
}

impl Page {
    fn change_btn(
        &self,
        id: SharedString,
        label: &'static str,
        change: Change,
        cx: &Context<Self>,
    ) -> AnyElement {
        button(id, label, !self.busy, cx, move |page, window, cx| {
            page.change(change.clone(), window, cx);
        })
        .into_any_element()
    }

    fn push_tool_actions(
        &self,
        p: &Plugin,
        id: &impl Fn(&str) -> SharedString,
        actions: &mut Vec<AnyElement>,
        cx: &Context<Self>,
    ) {
        let broken = matches!(p.state, State::Broken(_));
        if !p.manifest.secrets.is_empty() && !broken {
            let p = p.clone();
            actions.push(
                button(
                    id("secrets"),
                    "Secrets",
                    !self.busy,
                    cx,
                    move |page, w, cx| {
                        page.open_secrets(p.clone(), w, cx);
                    },
                )
                .into_any_element(),
            );
        }
        if p.manifest.mcp.is_some() && p.state == State::On {
            let p = p.clone();
            actions.push(
                button(id("test"), "Test", !self.busy, cx, move |page, _, cx| {
                    page.test_mcp(p.clone(), cx);
                })
                .into_any_element(),
            );
        }
        if !broken {
            let p = p.clone();
            actions.push(
                button(id("logs"), "Logs", !self.busy, cx, move |_, window, cx| {
                    super::super::open_logs(&p, window, cx);
                })
                .into_any_element(),
            );
        }
        if self.scope.id().is_local() {
            let dir = p.dir.clone();
            actions.push(
                button(
                    id("folder"),
                    "Open folder",
                    !self.busy,
                    cx,
                    move |_, _, cx| {
                        open_plugin_folder(dir.clone(), cx);
                    },
                )
                .into_any_element(),
            );
        }
    }

    fn plugin_actions(
        &self,
        p: &Plugin,
        update: Option<&Entry>,
        id: &impl Fn(&str) -> SharedString,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let broken = matches!(p.state, State::Broken(_));
        let mut actions: Vec<AnyElement> = Vec::new();
        if !broken {
            if let Some(next) = update {
                let p = p.clone();
                let version = next.version.clone();
                actions.push(
                    primary(
                        id("catalog_update"),
                        "Update",
                        !self.busy,
                        cx,
                        move |page, w, cx| {
                            page.change(Change::UpdateCatalog(p.clone(), version.clone()), w, cx);
                        },
                    )
                    .into_any_element(),
                );
            }
            let (btn_id, label, change) = match p.state {
                State::Off => ("enable", "Turn on", Change::Enable(p.clone())),
                State::Consent => ("review", "Review", Change::Review(p.clone())),
                _ => ("disable", "Turn off", Change::Disable(p.clone())),
            };
            actions.push(self.change_btn(id(btn_id), label, change, cx));
        }
        if !broken || p.has_source {
            if p.git.is_some() {
                let p_check = p.clone();
                actions.push(
                    button(
                        id("check"),
                        "Check for update",
                        !self.busy,
                        cx,
                        move |page, window, cx| page.check_update(p_check.clone(), window, cx),
                    )
                    .into_any_element(),
                );
            } else if !p.dev {
                actions.push(self.change_btn(
                    id("update"),
                    "Update from folder",
                    Change::Update(p.clone()),
                    cx,
                ));
            }
        }
        actions.push(self.change_btn(id("remove"), "Remove", Change::Remove(p.clone()), cx));
        if p.state == State::Consent {
            actions.push(self.change_btn(
                id("disable"),
                "Turn off",
                Change::Disable(p.clone()),
                cx,
            ));
        }
        self.push_tool_actions(p, id, &mut actions, cx);
        actions
    }

    fn plugin_entry(
        &self,
        p: &Plugin,
        app: &Version,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let id = |what: &str| SharedString::from(format!("plugins.{what}.{}", p.manifest.id));
        let update = self.catalog.as_ref().and_then(|c| c.update_for(p, app));
        let title = plugin_title(p).to_owned();
        let heading = div()
            .flex()
            .items_center()
            .gap(space::SM)
            .min_w_0()
            .child(div().min_w_0().truncate().child(title))
            .children(p.dev.then(|| {
                ui::badge("DEV", t.wait, cx)
                    .id(id("dev"))
                    .aria_label("DEV")
                    .test_support()
            }));
        let row = item(heading, Some(plugin_about(p).into()), cx).children(update.map(|_| {
            tag(id("update_available"), "Update available", cx)
                .aria_label("Update available")
                .test_support()
        }));
        let actions = self.plugin_actions(p, update, &id, cx);
        let mut block = div().flex().flex_col().min_w_0().child(row);
        if let Some(git) = &p.git {
            let mut src = format!("{} · {} ({})", git.url, git.rev, short_sha(&git.commit, 7));
            if let Some(sub) = &git.subdir {
                src.push_str(&format!(" · {sub}"));
            }
            block = block.child(
                div()
                    .px(space::LG)
                    .pb(space::XS)
                    .min_w_0()
                    .truncate()
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(labeled(id("git"), src)),
            );
        }
        let mut entry = item_actions(block, actions);
        if !p.manifest.hooks.is_empty() {
            entry = entry.child(plugin_hooks(p, cx));
        }
        if let Some((u_scope, u_id, view)) = &self.update
            && u_scope == &p.scope
            && u_id == &p.manifest.id
        {
            entry = entry.child(self.update_panel(&id, view, cx));
        }
        if !matches!(p.state, State::Broken(_)) {
            for def in &p.manifest.settings {
                entry = entry.child(self.setting_row(p, def, window, cx));
            }
        }
        entry.into_any_element()
    }

    fn section_header(
        &self,
        title: &str,
        scope: &Scope,
        empty_note: Option<&'static str>,
        cx: &Context<Self>,
    ) -> Div {
        let t = theme(cx);
        let (add_id, git_id, dev_id) = match scope {
            Scope::Global => (
                "plugins.add.global",
                "plugins.addGit.global",
                "plugins.add_dev.global",
            ),
            Scope::Workspace(_) => (
                "plugins.add.workspace",
                "plugins.addGit.workspace",
                "plugins.add_dev.workspace",
            ),
        };
        let add_scope = scope.clone();
        let git_scope = scope.clone();
        let is_global = matches!(scope, Scope::Global);
        let git_btn = section_action(
            git_id,
            "From Git…",
            "Add a plugin from a Git repository",
            !self.busy,
            cx,
            move |p, w, cx| p.open_git(git_scope.clone(), w, cx),
        );
        let git_btn = if is_global {
            div()
                .relative()
                .child(git_btn)
                .child(ui::anchor("plugins.addGit.global"))
                .into_any_element()
        } else {
            git_btn
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(space::SM)
            .px(space::XXS)
            .when(is_global, |d| {
                d.relative().child(ui::anchor("plugins.section.global"))
            })
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap(space::SM)
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(title.to_string()),
                    )
                    .when_some(empty_note, |d, note| {
                        d.child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(note),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(space::XS)
                    .ml_auto()
                    .child(section_action(
                        add_id,
                        "Add…",
                        "Add a plugin from a folder",
                        !self.busy,
                        cx,
                        move |p, w, cx| p.change(Change::Add(add_scope.clone()), w, cx),
                    ))
                    .child(git_btn)
                    .children(self.scope.id().is_local().then(|| {
                        let dev_scope = scope.clone();
                        section_action(
                            dev_id,
                            "Dev…",
                            "Link a local dev plugin folder",
                            !self.busy,
                            cx,
                            move |p, w, cx| p.change(Change::AddDev(dev_scope.clone()), w, cx),
                        )
                    })),
            )
    }

    pub(super) fn section(
        &self,
        title: &str,
        scope: Scope,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (loading, plugins) = {
            let list = self.list.read(cx);
            (
                list.loading(),
                list.value
                    .iter()
                    .flatten()
                    .filter(|p| p.scope == scope)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        };
        let app = adapters::app_version();
        let rows: Vec<AnyElement> = plugins
            .iter()
            .map(|p| self.plugin_entry(p, &app, window, cx))
            .collect();
        let section_id = match scope {
            Scope::Global => "plugins.section.global",
            Scope::Workspace(_) => "plugins.section.workspace",
        };
        let empty_note = if loading {
            "Loading…"
        } else {
            "No plugins installed"
        };
        let header = self.section_header(title, &scope, rows.is_empty().then_some(empty_note), cx);
        if rows.is_empty() {
            return header
                .id(section_id)
                .test_support()
                .aria_label(format!("{title} · {empty_note}"))
                .into_any_element();
        }
        div()
            .id(section_id)
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(header)
            .child(card(None, None, rows, cx))
            .into_any_element()
    }
}
