use std::collections::HashMap;
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::plugins::{Plugin, Scope, State};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, AsyncWindowContext, Context, Entity, IntoElement,
    ParentElement, PathPromptOptions, PromptLevel, SharedString, Styled, WeakEntity, Window, div,
};
use kernel::blocking;
use kernel::calls::{Machine, Scope as Route};
use kernel::plugins::Edit;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use ui::page::{button, card, error, item, item_actions, labeled, layout, muted, tag};
use ui::theme::{radius, space, text, theme};

pub(super) fn page(window: &mut Window, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    let ws = Workspace::get(cx).id().map(str::to_owned);
    cx.new(|cx| Page {
        ws,
        list: Interest::view(kernel::plugins::list(cx, scope.clone()), cx),
        logs: HashMap::new(),
        scope,
        source: None,
        path: cx.new(|cx| InputState::new(window, cx).placeholder("Absolute folder path on host")),
        busy: false,
        error: None,
    })
    .into()
}

struct Page {
    scope: Route,
    source: Option<Change>,
    path: Entity<InputState>,
    ws: Option<String>,
    list: Interest<Vec<Plugin>>,
    logs: HashMap<(Scope, String), Interest<Vec<String>>>,
    busy: bool,
    error: Option<String>,
}

#[derive(Clone)]
enum Change {
    Add(Scope),
    Update(Plugin),
    Enable(Plugin),
    Disable(Plugin),
    Review(Plugin),
    Remove(Plugin),
}

impl Page {
    fn change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if matches!(change, Change::Add(_) | Change::Update(_)) && !self.scope.id().is_local() {
            self.source = Some(change);
            self.error = None;
            cx.notify();
        } else {
            self.source = None;
            self.apply(change, None, window, cx);
        }
    }

    fn apply(
        &mut self,
        change: Change,
        folder: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let scope = self.scope.clone();
        cx.spawn_in(window, async move |page, cx| {
            let result: Result<()> = async {
                let pick = folder.is_none() && matches!(change, Change::Add(_) | Change::Update(_));
                let folder = if pick {
                    let picked = page
                        .update(cx, |_, cx| {
                            cx.prompt_for_paths(PathPromptOptions {
                                files: false,
                                directories: true,
                                multiple: false,
                                prompt: None,
                            })
                        })
                        .map_err(|_| Error::Cancelled)?;
                    let Ok(paths) = picked.await else {
                        return Ok(());
                    };
                    let Some(path) = paths
                        .map_err(|e| Error::Other(e.to_string()))?
                        .and_then(|paths| paths.into_iter().next())
                    else {
                        return Ok(());
                    };
                    Some(path)
                } else {
                    folder
                };
                if let Change::Remove(p) = &change {
                    let title = format!("Remove {}?", p.manifest.id);
                    let detail = format!(
                        "Detached deletes its installed copy at {}.",
                        p.dir.display()
                    );
                    let prompt = page.update_in(cx, |_, w, cx| {
                        w.prompt(
                            PromptLevel::Warning,
                            &title,
                            Some(&detail),
                            &["Remove", "Cancel"],
                            cx,
                        )
                    });
                    let Ok(prompt) = prompt else { return Ok(()) };
                    if !matches!(prompt.await, Ok(0)) {
                        return Ok(());
                    }
                }
                if let Change::Disable(plugin) = &change {
                    let active = page
                        .update(cx, |_, cx| {
                            super::tab::open_tuis(plugin, &scope.id().machine, cx)
                        })
                        .map_err(|_| Error::Cancelled)?;
                    if !active.is_empty() {
                        let name = if plugin.manifest.name.is_empty() {
                            &plugin.manifest.id
                        } else {
                            &plugin.manifest.name
                        };
                        let title = format!("Turn off {name}?");
                        let detail = format!(
                            "Turning it off ends these TUI sessions:\n{}",
                            active.join("\n")
                        );
                        let prompt = page
                            .update_in(cx, |_, window, cx| {
                                window.prompt(
                                    PromptLevel::Warning,
                                    &title,
                                    Some(&detail),
                                    &["Cancel", "Turn off"],
                                    cx,
                                )
                            })
                            .map_err(|_| Error::Cancelled)?;
                        if !matches!(prompt.await, Ok(1)) {
                            return Ok(());
                        }
                    }
                }
                let edit = match change {
                    Change::Add(scope) => Edit::Add(scope, folder.ok_or(Error::Cancelled)?),
                    Change::Update(p) => Edit::Update((&p).into(), folder.ok_or(Error::Cancelled)?),
                    Change::Enable(p) => Edit::Enable((&p).into(), true),
                    Change::Disable(p) => Edit::Enable((&p).into(), false),
                    Change::Remove(p) => Edit::Remove((&p).into()),
                    Change::Review(p) => {
                        return Self::review(&scope, p, &page, cx).await;
                    }
                };
                let task = page
                    .update(cx, |_, cx| scope.edit_plugin(cx, edit))
                    .map_err(|_| Error::Cancelled)?;
                if let Some(plugin) = task.await? {
                    Self::review(&scope, plugin, &page, cx).await?;
                }
                Ok(())
            }
            .await;
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                if result.is_ok() {
                    p.source = None;
                }
                p.error = result.err().map(|e| e.to_string());
                p.list.refresh(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    async fn review(
        scope: &Route,
        plugin: Plugin,
        page: &WeakEntity<Self>,
        cx: &mut AsyncWindowContext,
    ) -> Result<()> {
        let title = format!("Allow {} to run code?", plugin.manifest.name);
        let commands = plugin
            .manifest
            .commands()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        let machine = if scope.id().is_local() {
            "this machine"
        } else {
            "the host"
        };
        let hooks = if plugin.manifest.hooks.is_empty() {
            String::new()
        } else {
            let list = plugin
                .manifest
                .hooks
                .iter()
                .map(|h| format!("{}: {}", h.id, h.on.join(", ")))
                .collect::<Vec<_>>()
                .join("\n");
            format!("\n\nHooks:\n{list}")
        };
        let detail = format!(
            "{} ({}) runs code as you on {machine}. It can read, change and send anything your account can.\n\n{commands}{hooks}\n\nPrograms on PATH can change independently of these files.",
            plugin.manifest.id,
            match plugin.scope {
                Scope::Global => "global",
                Scope::Workspace(_) => "workspace",
            },
        );
        let prompt = page.update_in(cx, |p, w, cx| {
            p.list.refresh(cx);
            w.prompt(
                PromptLevel::Warning,
                &title,
                Some(&detail),
                &["Allow", "Cancel"],
                cx,
            )
        });
        let Ok(prompt) = prompt else { return Ok(()) };
        if matches!(prompt.await, Ok(0)) {
            let task = page.update(cx, |_, cx| {
                scope.edit_plugin(cx, Edit::Approve((&plugin).into()))
            });
            if let Ok(task) = task {
                task.await?;
            }
        }
        Ok(())
    }

    fn section(&self, title: &str, scope: Scope, cx: &Context<Self>) -> AnyElement {
        let list = self.list.read(cx);
        let mut rows = Vec::new();
        for p in list.value.iter().flatten().filter(|p| p.scope == scope) {
            let id = |what| SharedString::from(format!("plugins.{what}.{}", p.manifest.id));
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
                (p.manifest.themes.len(), "theme"),
                (
                    usize::from(p.manifest.worktree.is_some()),
                    "worktree provider",
                ),
                (p.manifest.hooks.len(), "hook"),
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
            let title = if p.manifest.name.is_empty() {
                p.manifest.id.clone()
            } else {
                p.manifest.name.clone()
            };
            let row = item(
                div().min_w_0().truncate().child(title),
                Some(
                    about
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ")
                        .into(),
                ),
                cx,
            );
            let mut actions: Vec<AnyElement> = Vec::new();
            let toggle: (_, _, fn(Plugin) -> Change) = match p.state {
                State::Off => ("enable", "Turn on", Change::Enable),
                State::Consent => ("review", "Review", Change::Review),
                _ => ("disable", "Turn off", Change::Disable),
            };
            for (key, label, make) in [
                toggle,
                ("update", "Update from folder", Change::Update),
                ("remove", "Remove", Change::Remove),
            ] {
                if key == "disable" && matches!(p.state, State::Broken(_)) {
                    continue;
                }
                let p = p.clone();
                actions.push(
                    button(id(key), label, !self.busy, cx, move |page, window, cx| {
                        page.change(make(p.clone()), window, cx);
                    })
                    .into_any_element(),
                );
            }
            if p.state == State::Consent {
                let p = p.clone();
                actions.push(
                    button(
                        id("disable"),
                        "Turn off",
                        !self.busy,
                        cx,
                        move |page, w, cx| {
                            page.change(Change::Disable(p.clone()), w, cx);
                        },
                    )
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
                            let dir = dir.clone();
                            let task = blocking::run(cx, move || {
                                detached_core::api::open_folder(&dir.to_string_lossy())
                            });
                            cx.spawn(async move |_, cx| {
                                if let Err(e) = task.await {
                                    cx.update(|cx| super::say(e.to_string(), true, cx));
                                }
                            })
                            .detach();
                        },
                    )
                    .into_any_element(),
                );
            }
            let log_key = (p.scope.clone(), p.manifest.id.clone());
            let showing_log = self.logs.contains_key(&log_key);
            if !p.manifest.hooks.is_empty() || showing_log {
                let key = log_key.clone();
                actions.push(
                    button(
                        id("logs"),
                        if showing_log { "Hide logs" } else { "Logs" },
                        !self.busy,
                        cx,
                        move |page, _, cx| {
                            if page.logs.remove(&key).is_none() {
                                let res = kernel::plugins::log(
                                    cx,
                                    page.scope.clone(),
                                    key.0.clone(),
                                    key.1.clone(),
                                );
                                page.logs.insert(key.clone(), Interest::view(res, cx));
                            }
                            cx.notify();
                        },
                    )
                    .into_any_element(),
                );
            }
            let mut block = div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(item_actions(row, actions));
            if !p.manifest.hooks.is_empty() {
                let t = theme(cx);
                let hooks = div()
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
                    }));
                block = block.child(hooks);
            }
            if let Some(log) = self.logs.get(&log_key) {
                let t = theme(cx);
                let log = log.read(cx);
                let mut box_ = div()
                    .mx(space::LG)
                    .mb(space::MD)
                    .p(space::SM)
                    .rounded(radius::ITEM)
                    .bg(t.code_block_bg)
                    .border_1()
                    .border_color(t.line)
                    .flex()
                    .flex_col()
                    .gap(space::XXS)
                    .font_family(ui::theme::mono(cx))
                    .text_size(text::small())
                    .text_color(t.muted);
                if let Some(err) = &log.error {
                    box_ = box_.child(div().text_color(t.error).child(err.clone()));
                } else if log.loading() && log.value.is_none() {
                    box_ = box_.child("Loading…");
                } else {
                    let lines = log.value.as_deref().unwrap_or(&[]);
                    if lines.is_empty() {
                        box_ = box_.child(labeled(
                            SharedString::from(format!("plugins.log.{}.empty", p.manifest.id)),
                            "No hook runs yet",
                        ));
                    } else {
                        for (i, line) in lines.iter().rev().take(20).enumerate() {
                            box_ = box_.child(labeled(
                                SharedString::from(format!("plugins.log.{}.{i}", p.manifest.id)),
                                line.clone(),
                            ));
                        }
                    }
                }
                block = block.child(box_);
            }
            rows.push(block.into_any_element());
        }
        if rows.is_empty() {
            rows.push(
                item(
                    muted(
                        if list.loading() {
                            "Loading…"
                        } else {
                            "No plugins installed"
                        },
                        cx,
                    ),
                    None,
                    cx,
                )
                .into_any_element(),
            );
        }
        let id = match scope {
            Scope::Global => "plugins.add.global",
            Scope::Workspace(_) => "plugins.add.workspace",
        };
        rows.push(
            item(
                button(id, "Add a plugin…", !self.busy, cx, move |p, w, cx| {
                    p.change(Change::Add(scope.clone()), w, cx)
                }),
                None,
                cx,
            )
            .into_any_element(),
        );
        card(Some(title), None, rows, cx).into_any_element()
    }
}

impl gpui_kit::Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = layout(
            "settings.plugins",
            "Plugins",
            "Install plugins from a folder.",
            None,
            cx,
        );
        if let Machine::Host(host) = &self.scope.id().machine {
            page = page.child(tag("settings.plugins.host", host.clone(), cx));
        }
        page.children(self.source.as_ref().map(|_| {
            item(ui::input(&self.path, cx).id("plugins.hostPath"), None, cx)
                .child(button(
                    "plugins.useHostPath",
                    "Use folder",
                    !self.busy,
                    cx,
                    |p, w, cx| {
                        if let Some(change) = p.source.clone() {
                            let folder = PathBuf::from(p.path.read(cx).value().trim());
                            p.apply(change, Some(folder), w, cx);
                        }
                    },
                ))
                .child(button(
                    "plugins.cancelHostPath",
                    "Cancel",
                    !self.busy,
                    cx,
                    |p, _, cx| {
                        p.source = None;
                        p.error = None;
                        cx.notify();
                    },
                ))
        }))
        .child(self.section("Global", Scope::Global, cx))
        .children(self.ws.as_ref().map(|ws| {
            self.section(
                Settings::in_scope(cx, self.scope.id())
                    .and_then(|s| s.workspaces.iter().find(|w| &w.id == ws))
                    .map_or("This workspace", |w| w.name.as_str()),
                Scope::Workspace(ws.clone()),
                cx,
            )
        }))
        .children(
            self.error
                .as_ref()
                .or(self.list.read(cx).error.as_ref())
                .map(|e| error("plugins.error", e.clone(), cx)),
        )
    }
}
