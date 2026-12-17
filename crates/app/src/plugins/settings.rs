use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::plugins::{Plugin, Scope, SettingDef, SettingKind, SettingValue, State};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, AsyncWindowContext, Context, Entity, InteractiveElement,
    IntoElement, ParentElement, PathPromptOptions, PromptLevel, SharedString, Styled, Subscription,
    WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::blocking;
use kernel::calls::{Machine, Scope as Route};
use kernel::plugins::Edit;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use ui::key_hints::HintClick;
use ui::page::{
    Opt, Pick, button, card, error, item, item_actions, layout, muted, select, tag, toggle,
};

pub(super) fn page(window: &mut Window, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    let ws = Workspace::get(cx).id().map(str::to_owned);
    cx.new(|cx| Page {
        ws,
        list: Interest::view(kernel::plugins::list(cx, scope.clone()), cx),
        scope,
        source: None,
        path: cx.new(|cx| InputState::new(window, cx).placeholder("Absolute folder path on host")),
        controls: HashMap::new(),
        busy: false,
        error: None,
    })
    .into()
}

type SettingKey = (Option<String>, String, String);

enum Control {
    Text {
        input: Entity<InputState>,
        synced: Option<String>,
        saved: String,
        pending: usize,
        _sub: Subscription,
    },
    Enum {
        pick: Pick<String>,
        options: Vec<String>,
        synced: Option<String>,
        saved: String,
        pending: usize,
        _sub: Subscription,
    },
}

impl Control {
    fn state_mut(&mut self) -> (&mut Option<String>, &mut usize) {
        match self {
            Self::Text {
                synced, pending, ..
            }
            | Self::Enum {
                synced, pending, ..
            } => (synced, pending),
        }
    }
}

fn scope_key(scope: &Scope) -> Option<String> {
    match scope {
        Scope::Global => None,
        Scope::Workspace(ws) => Some(ws.clone()),
    }
}

struct Page {
    scope: Route,
    source: Option<Change>,
    path: Entity<InputState>,
    ws: Option<String>,
    list: Interest<Vec<Plugin>>,
    controls: HashMap<SettingKey, Control>,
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
        let commands = plugin
            .manifest
            .commands()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        let title = if commands.is_empty() {
            format!("Allow {}'s skills and playbooks?", plugin.manifest.name)
        } else {
            format!("Allow {} to run code?", plugin.manifest.name)
        };
        let machine = if scope.id().is_local() {
            "this machine"
        } else {
            "the host"
        };
        let detail = if commands.is_empty() {
            format!(
                "{} ({}) provides agent skills or playbooks on {machine}. Review its files before allowing agents to load them.",
                plugin.manifest.id,
                match plugin.scope {
                    Scope::Global => "global",
                    Scope::Workspace(_) => "workspace",
                },
            )
        } else {
            format!(
                "{} ({}) runs code as you on {machine}. It can read, change and send anything your account can.\n\n{commands}\n\nPrograms on PATH can change independently of these files.",
                plugin.manifest.id,
                match plugin.scope {
                    Scope::Global => "global",
                    Scope::Workspace(_) => "workspace",
                },
            )
        };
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

    fn sync_controls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plugins = self.list.read(cx).value.clone().unwrap_or_default();
        let mut active = HashSet::new();
        for p in &plugins {
            if matches!(p.state, State::Broken(_)) {
                continue;
            }
            let sk = scope_key(&p.scope);
            for def in &p.manifest.settings {
                let key = (sk.clone(), p.manifest.id.clone(), def.key.clone());
                let val = p.setting_value(def);
                match def.kind {
                    SettingKind::Bool => {}
                    SettingKind::String => {
                        active.insert(key.clone());
                        let text = val.as_str().to_string();
                        if let Some(Control::Text {
                            input,
                            synced,
                            saved,
                            pending,
                            ..
                        }) = self.controls.get_mut(&key)
                        {
                            if *pending == 0 && synced.as_deref() != Some(text.as_str()) {
                                *synced = Some(text.clone());
                                if *saved != text {
                                    *saved = text.clone();
                                    input.update(cx, |s, cx| s.set_value(text, window, cx));
                                }
                            }
                        } else {
                            let input = cx
                                .new(|cx| InputState::new(window, cx).default_value(text.clone()));
                            let sub_key = key.clone();
                            let _sub = cx.subscribe_in(
                                &input,
                                window,
                                move |page, input, e: &InputEvent, _, cx| {
                                    if !matches!(
                                        e,
                                        InputEvent::PressEnter { .. } | InputEvent::Blur
                                    ) {
                                        return;
                                    }
                                    let next = input.read(cx).value().to_string();
                                    if let Some(Control::Text { saved, .. }) =
                                        page.controls.get_mut(&sub_key)
                                        && *saved != next
                                    {
                                        *saved = next.clone();
                                        page.save_setting(&sub_key, SettingValue::String(next), cx);
                                    }
                                },
                            );
                            self.controls.insert(
                                key,
                                Control::Text {
                                    input,
                                    synced: Some(text.clone()),
                                    saved: text,
                                    pending: 0,
                                    _sub,
                                },
                            );
                        }
                    }
                    SettingKind::Enum => {
                        active.insert(key.clone());
                        let chosen = val.as_str().to_string();
                        let opts = |options: &[String]| -> Vec<Opt<String>> {
                            options
                                .iter()
                                .map(|o| Opt(o.clone(), o.clone().into()))
                                .collect()
                        };
                        let at = def.options.iter().position(|o| o == &chosen).unwrap_or(0);
                        if let Some(Control::Enum {
                            pick,
                            options,
                            synced,
                            saved,
                            pending,
                            ..
                        }) = self.controls.get_mut(&key)
                        {
                            if *options != def.options {
                                *options = def.options.clone();
                                *synced = Some(chosen.clone());
                                *saved = chosen;
                                let items = opts(&def.options);
                                pick.update(cx, |s, cx| {
                                    s.set_items(items, window, cx);
                                    s.set_selected_index(Some(IndexPath::new(at)), window, cx);
                                });
                            } else if *pending == 0 && synced.as_deref() != Some(chosen.as_str()) {
                                *synced = Some(chosen.clone());
                                if *saved != chosen {
                                    *saved = chosen;
                                    pick.update(cx, |s, cx| {
                                        s.set_selected_index(Some(IndexPath::new(at)), window, cx);
                                    });
                                }
                            }
                        } else {
                            let items = opts(&def.options);
                            let pick = cx.new(|cx| {
                                SelectState::new(items, Some(IndexPath::new(at)), window, cx)
                            });
                            let sub_key = key.clone();
                            let _sub = cx.subscribe(
                                &pick,
                                move |page, _, e: &SelectEvent<Vec<Opt<String>>>, cx| {
                                    let SelectEvent::Confirm(Some(next)) = e else {
                                        return;
                                    };
                                    if let Some(Control::Enum { saved, .. }) =
                                        page.controls.get_mut(&sub_key)
                                        && *saved != *next
                                    {
                                        *saved = next.clone();
                                        page.save_setting(
                                            &sub_key,
                                            SettingValue::String(next.clone()),
                                            cx,
                                        );
                                    }
                                },
                            );
                            self.controls.insert(
                                key,
                                Control::Enum {
                                    pick,
                                    options: def.options.clone(),
                                    synced: Some(chosen.clone()),
                                    saved: chosen,
                                    pending: 0,
                                    _sub,
                                },
                            );
                        }
                    }
                }
            }
        }
        self.controls.retain(|k, _| active.contains(k));
    }

    fn save_setting(&mut self, key: &SettingKey, value: SettingValue, cx: &mut Context<Self>) {
        let plugin = self
            .list
            .read(cx)
            .value
            .iter()
            .flatten()
            .find(|p| scope_key(&p.scope) == key.0 && p.manifest.id == key.1)
            .cloned();
        let Some(plugin) = plugin else {
            if let Some(control) = self.controls.get_mut(key) {
                *control.state_mut().0 = None;
            }
            return;
        };
        if let Some(control) = self.controls.get_mut(key) {
            *control.state_mut().1 += 1;
        }
        let key = key.clone();
        let task = self
            .scope
            .edit_plugin(cx, Edit::SetSetting((&plugin).into(), key.2.clone(), value));
        cx.spawn(async move |page, cx| {
            let result = task.await;
            let _ = page.update(cx, |p, cx| {
                if let Some(control) = p.controls.get_mut(&key) {
                    let (synced, pending) = control.state_mut();
                    *pending = pending.saturating_sub(1);
                    if result.is_err() && *pending == 0 {
                        *synced = None;
                    }
                }
                p.error = result.err().map(|e| e.to_string());
                p.list.refresh(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn setting_row(
        &self,
        plugin: &Plugin,
        def: &SettingDef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let scope_tag = match plugin.scope {
            Scope::Global => "global",
            Scope::Workspace(_) => "workspace",
        };
        let el_id = SharedString::from(format!(
            "plugins.setting.{scope_tag}.{}.{}",
            plugin.manifest.id, def.key
        ));
        let key = (
            scope_key(&plugin.scope),
            plugin.manifest.id.clone(),
            def.key.clone(),
        );
        let label = div().min_w_0().truncate().child(def.title.clone());
        match def.kind {
            SettingKind::Bool => {
                let on = plugin.setting_value(def).as_bool().unwrap_or(false);
                let switch =
                    toggle(el_id, on, def.title.clone(), window, cx).when(!self.busy, |t| {
                        t.on_hint_click(cx.listener(move |page, _, _, cx| {
                            page.save_setting(&key, SettingValue::Bool(!on), cx);
                        }))
                    });
                item(label, None, cx).child(switch).into_any_element()
            }
            SettingKind::String => {
                let control = self.controls.get(&key).and_then(|c| match c {
                    Control::Text { input, .. } => {
                        Some(div().w(ui::TAB_TITLE).child(ui::input(input, cx).id(el_id)))
                    }
                    _ => None,
                });
                item(label, None, cx).children(control).into_any_element()
            }
            SettingKind::Enum => {
                let control = self.controls.get(&key).and_then(|c| match c {
                    Control::Enum { pick, .. } => {
                        Some(div().w(ui::TAB_TITLE).child(select(pick, el_id, cx)))
                    }
                    _ => None,
                });
                item(label, None, cx).children(control).into_any_element()
            }
        }
    }

    fn section(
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
        let mut rows = Vec::new();
        for p in &plugins {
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
            let mut entry = item_actions(row, actions);
            if !matches!(p.state, State::Broken(_)) {
                for def in &p.manifest.settings {
                    entry = entry.child(self.setting_row(p, def, window, cx));
                }
            }
            rows.push(entry.into_any_element());
        }
        if rows.is_empty() {
            rows.push(
                item(
                    muted(
                        if loading {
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
        let (add_id, section_id) = match scope {
            Scope::Global => ("plugins.add.global", "plugins.section.global"),
            Scope::Workspace(_) => ("plugins.add.workspace", "plugins.section.workspace"),
        };
        rows.push(
            item(
                button(
                    add_id,
                    "Add a plugin…",
                    !self.busy,
                    cx,
                    move |p, w, cx| p.change(Change::Add(scope.clone()), w, cx),
                ),
                None,
                cx,
            )
            .into_any_element(),
        );
        card(Some(title), None, rows, cx)
            .id(section_id)
            .into_any_element()
    }
}

impl gpui_kit::Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_controls(window, cx);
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
        .child(self.section("Global", Scope::Global, window, cx))
        .children(self.ws.as_ref().map(|ws| {
            let ws_title = Settings::in_scope(cx, self.scope.id())
                .and_then(|s| s.workspaces.iter().find(|w| &w.id == ws))
                .map_or_else(|| "This workspace".to_string(), |w| w.name.clone());
            self.section(&ws_title, Scope::Workspace(ws.clone()), window, cx)
        }))
        .children(
            self.error
                .as_ref()
                .or(self.list.read(cx).error.as_ref())
                .map(|e| error("plugins.error", e.clone(), cx)),
        )
    }
}
