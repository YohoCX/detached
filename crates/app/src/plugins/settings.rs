use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::plugins::{self, Plugin, Scope, State};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, IntoElement, ParentElement, PathPromptOptions,
    PromptLevel, SharedString, Window,
};
use kernel::blocking;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::ui::page::{button, card, error, item, layout, muted};

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let ws = Workspace::get(cx).id().map(str::to_owned);
    cx.new(|cx| Page {
        ws: ws.clone(),
        list: Interest::view(kernel::plugins::list(cx, ws.as_deref()), cx),
        busy: false,
        error: None,
    })
    .into()
}

struct Page {
    ws: Option<String>,
    list: Interest<Vec<Plugin>>,
    busy: bool,
    error: Option<String>,
}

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
        self.busy = true;
        self.error = None;
        let core = kernel::core(cx).clone();
        let ws = self.ws.clone();
        cx.spawn_in(window, async move |page, cx| {
            let result: Result<()> = async {
                let path = match &change {
                    Change::Add(_) | Change::Update(_) => {
                        let picked = page.update(cx, |_, cx| cx.prompt_for_paths(PathPromptOptions {
                            files: false, directories: true, multiple: false, prompt: None,
                        }));
                        let Ok(picked) = picked else { return Ok(()) };
                        let Ok(paths) = picked.await else { return Ok(()) };
                        let Some(folder) = paths.map_err(|e| Error::Other(e.to_string()))?.and_then(|paths| paths.into_iter().next()) else { return Ok(()) };
                        folder
                    }
                    _ => PathBuf::new(),
                };
                if let Change::Remove(p) = &change {
                    let title = format!("Remove {}?", p.manifest.id);
                    let detail = format!("Detached deletes its installed copy at {}.", p.dir.display());
                    let prompt = page.update_in(cx, |_, w, cx| {
                        w.prompt(PromptLevel::Warning, &title, Some(&detail), &["Remove", "Cancel"], cx)
                    });
                    let Ok(prompt) = prompt else { return Ok(()) };
                    if !matches!(prompt.await, Ok(0)) {
                        return Ok(());
                    }
                }
                let task = page.update(cx, |_, cx| {
                    let (core, ws) = (core.clone(), ws.clone());
                    blocking::run(cx, move || {
                        let p = match change {
                            Change::Add(scope) => {
                                let p = plugins::install(&core, &path, &scope)?;
                                plugins::set_on(&core, &p, true)?;
                                p
                            }
                            Change::Update(p) => {
                                plugins::update(&core, &p, &path)?;
                                p
                            }
                            Change::Enable(p) => {
                                plugins::set_on(&core, &p, true)?;
                                p
                            }
                            Change::Review(p) => return Ok(Some(p)),
                            Change::Disable(p) => return plugins::set_on(&core, &p, false).map(|()| None),
                            Change::Remove(p) => return plugins::remove(&core, &p).map(|()| None),
                        };
                        Ok(plugins::list(&core, ws.as_deref())?.into_iter().find(|now| {
                            now.scope == p.scope && now.manifest.id == p.manifest.id && now.state == State::Consent
                        }))
                    })
                });
                let Ok(task) = task else { return Ok(()) };
                let Some(plugin) = task.await? else { return Ok(()) };
                let title = format!("Allow {} to run code?", plugin.manifest.name);
                let commands = plugin.manifest.commands().map(|c| format!("{c:?}")).collect::<Vec<_>>().join("\n");
                let detail = format!(
                    "{} ({}) runs code as you. It can read, change and send anything your account can.\n\n{commands}\n\nPrograms on PATH can change independently of these files.",
                    plugin.manifest.id,
                    match plugin.scope { Scope::Global => "global", Scope::Workspace(_) => "workspace" },
                );
                let prompt = page.update_in(cx, |_, w, cx| {
                    kernel::plugins::refresh(cx);
                    w.prompt(PromptLevel::Warning, &title, Some(&detail), &["Allow", "Cancel"], cx)
                });
                let Ok(prompt) = prompt else { return Ok(()) };
                if matches!(prompt.await, Ok(0)) {
                    let task = page.update(cx, |_, cx| blocking::run(cx, move || plugins::accept(&core, &plugin)));
                    if let Ok(task) = task {
                        task.await?;
                    }
                }
                Ok(())
            }.await;
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                p.error = result.err().map(|e| e.to_string());
                kernel::plugins::refresh(cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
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
            let mut row = item(
                if p.manifest.name.is_empty() {
                    p.manifest.id.clone()
                } else {
                    p.manifest.name.clone()
                },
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
                row = row.child(button(
                    id(key),
                    label,
                    !self.busy,
                    cx,
                    move |page, window, cx| {
                        page.change(make(p.clone()), window, cx);
                    },
                ));
            }
            if p.state == State::Consent {
                let p = p.clone();
                row = row.child(button(
                    id("disable"),
                    "Turn off",
                    !self.busy,
                    cx,
                    move |page, w, cx| {
                        page.change(Change::Disable(p.clone()), w, cx);
                    },
                ));
            }
            let dir = p.dir.clone();
            row = row.child(button(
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
            ));
            rows.push(row.into_any_element());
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
        layout(
            "settings.plugins",
            "Plugins",
            "Install plugins from a folder.",
            None,
            cx,
        )
        .child(self.section("Global", Scope::Global, cx))
        .children(self.ws.as_ref().map(|ws| {
            self.section(
                Workspace::get(cx).name(cx).unwrap_or("This workspace"),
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
