use std::path::PathBuf;

use detached_core::adapters;
use detached_core::error::{Error, Result};
use detached_core::plugins::catalog::{Catalog, Version};
use detached_core::plugins::{Plugin, Scope, Secret, State, mcp::ToolInfo};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, AsyncWindowContext, Context, Entity, IntoElement,
    ParentElement, PathPromptOptions, PromptLevel, SharedString, StatefulInteractiveElement,
    Styled, WeakEntity, Window, div,
};
use kernel::blocking;
use kernel::calls::{Machine, Scope as Route};
use kernel::plugins::Edit;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use ui::page::{button, card, error, item, item_actions, labeled, layout, muted, primary, tag};
use ui::{text, theme::space};

pub(super) fn page(window: &mut Window, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    let ws = Workspace::get(cx).id().map(str::to_owned);
    cx.new(|cx| {
        let stored = scope.plugin_catalog(cx, false);
        cx.spawn(async move |page, cx| {
            if let Ok(Some(cat)) = stored.await {
                let _ = page.update(cx, |p: &mut Page, cx| {
                    if p.catalog.is_none() && !p.catalog_loading {
                        p.catalog = Some(cat);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        Page {
            ws,
            list: Interest::view(kernel::plugins::list(cx, scope.clone()), cx),
            scope,
            source: None,
            path: cx
                .new(|cx| InputState::new(window, cx).placeholder("Absolute folder path on host")),
            secrets: None,
            tested: None,
            catalog: None,
            catalog_open: false,
            catalog_loading: false,
            catalog_error: None,
            busy: false,
            error: None,
        }
    })
    .into()
}

struct SecretField {
    secret: Secret,
    input: Entity<InputState>,
    saved: bool,
    cleared: bool,
}

struct SecretsForm {
    plugin_scope: Scope,
    plugin_id: String,
    plugin_name: String,
    fields: Vec<SecretField>,
}

struct TestResult {
    plugin_scope: Scope,
    plugin_id: String,
    plugin_name: String,
    tools: Vec<ToolInfo>,
}

struct Page {
    scope: Route,
    source: Option<Change>,
    path: Entity<InputState>,
    ws: Option<String>,
    list: Interest<Vec<Plugin>>,
    secrets: Option<SecretsForm>,
    tested: Option<TestResult>,
    catalog: Option<Catalog>,
    catalog_open: bool,
    catalog_loading: bool,
    catalog_error: Option<String>,
    busy: bool,
    error: Option<String>,
}

#[derive(Clone)]
enum Change {
    Add(Scope),
    Update(Plugin),
    InstallCatalog(Scope, String, Version),
    UpdateCatalog(Plugin, Version),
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
        let clear_for = match &change {
            Change::Remove(p) => Some((p.scope.clone(), p.manifest.id.clone(), true)),
            Change::Disable(p) | Change::Update(p) | Change::UpdateCatalog(p, _) => {
                Some((p.scope.clone(), p.manifest.id.clone(), false))
            }
            _ => None,
        };
        cx.spawn_in(window, async move |page, cx| {
            let result: Result<bool> = async {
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
                        return Ok(false);
                    };
                    let Some(path) = paths
                        .map_err(|e| Error::Other(e.to_string()))?
                        .and_then(|paths| paths.into_iter().next())
                    else {
                        return Ok(false);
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
                    let Ok(prompt) = prompt else { return Ok(false) };
                    if !matches!(prompt.await, Ok(0)) {
                        return Ok(false);
                    }
                }
                if let Change::Disable(plugin) = &change {
                    let active = page
                        .update(cx, |_, cx| {
                            super::tab::open_tuis(plugin, &scope.id().machine, cx)
                        })
                        .map_err(|_| Error::Cancelled)?;
                    if !active.is_empty() {
                        let name = plugin_title(plugin);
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
                            return Ok(false);
                        }
                    }
                }
                let edit = match change {
                    Change::Add(scope) => Edit::Add(scope, folder.ok_or(Error::Cancelled)?),
                    Change::Update(p) => Edit::Update((&p).into(), folder.ok_or(Error::Cancelled)?),
                    Change::InstallCatalog(scope, id, version) => {
                        Edit::InstallCatalog(scope, id, version)
                    }
                    Change::UpdateCatalog(p, version) => Edit::UpdateCatalog((&p).into(), version),
                    Change::Enable(p) => Edit::Enable((&p).into(), true),
                    Change::Disable(p) => Edit::Enable((&p).into(), false),
                    Change::Remove(p) => Edit::Remove((&p).into()),
                    Change::Review(p) => {
                        Self::review(&scope, p, &page, cx).await?;
                        return Ok(true);
                    }
                };
                let task = page
                    .update(cx, |_, cx| scope.edit_plugin(cx, edit))
                    .map_err(|_| Error::Cancelled)?;
                if let Some(plugin) = task.await? {
                    Self::review(&scope, plugin, &page, cx).await?;
                }
                Ok(true)
            }
            .await;
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                if let Ok(applied) = &result {
                    p.source = None;
                    if *applied && let Some((plugin_scope, id, removed)) = clear_for {
                        if removed
                            && p.secrets.as_ref().is_some_and(|s| {
                                s.plugin_scope == plugin_scope && s.plugin_id == id
                            })
                        {
                            p.secrets = None;
                        }
                        if p.tested
                            .as_ref()
                            .is_some_and(|t| t.plugin_scope == plugin_scope && t.plugin_id == id)
                        {
                            p.tested = None;
                        }
                    }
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
        let mut commands = plugin
            .manifest
            .commands()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        if let Some(mcp) = &plugin.manifest.mcp {
            if scope.id().is_local() {
                if let Some(bin) = detached_core::plugins::catalog::select_binary(&mcp.binary) {
                    commands.push_str(&format!("\nBinary: {}", bin.url));
                }
            } else {
                for (target, bin) in &mcp.binary {
                    commands.push_str(&format!("\nBinary ({target}): {}", bin.url));
                }
            }
        }
        let machine = if scope.id().is_local() {
            "this machine"
        } else {
            "the host"
        };
        let detail = format!(
            "{} ({}) runs code as you on {machine}. It can read, change and send anything your account can.\n\n{commands}\n\nPrograms on PATH can change independently of these files.",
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

    fn open_secrets(&mut self, p: Plugin, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let scope = self.scope.clone();
        cx.spawn_in(window, async move |page, cx| {
            let Ok(task) = page.update(cx, |_, cx| {
                scope.plugin_secrets(cx, p.scope.clone(), p.manifest.id.clone())
            }) else {
                return;
            };
            let saved = task.await;
            let _ = page.update_in(cx, |page, window, cx| {
                page.busy = false;
                match saved {
                    Ok(saved) => {
                        let fields = p
                            .manifest
                            .secrets
                            .iter()
                            .cloned()
                            .map(|secret| {
                                let is_saved = saved.contains(&secret.name);
                                let placeholder = secret_placeholder(&secret, is_saved);
                                let input = cx.new(|cx| {
                                    InputState::new(window, cx)
                                        .masked(true)
                                        .placeholder(placeholder)
                                });
                                SecretField {
                                    secret,
                                    input,
                                    saved: is_saved,
                                    cleared: false,
                                }
                            })
                            .collect();
                        page.secrets = Some(SecretsForm {
                            plugin_scope: p.scope.clone(),
                            plugin_name: plugin_title(&p).to_owned(),
                            plugin_id: p.manifest.id.clone(),
                            fields,
                        });
                    }
                    Err(e) => page.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_clear_secret(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.secrets else {
            return;
        };
        let Some(field) = form.fields.get_mut(idx) else {
            return;
        };
        field.cleared = !field.cleared;
        let placeholder = secret_placeholder(&field.secret, field.saved && !field.cleared);
        field.input.update(cx, |input, cx| {
            if field.cleared {
                input.set_value("", window, cx);
            }
            input.set_placeholder(placeholder, window, cx);
        });
        cx.notify();
    }

    fn save_secrets(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(form) = &self.secrets else { return };
        let plugin_scope = form.plugin_scope.clone();
        let id = form.plugin_id.clone();
        let vars: Vec<(String, Option<String>)> = form
            .fields
            .iter()
            .filter_map(|field| {
                let value = field.input.read(cx).value().to_string();
                if !value.is_empty() {
                    Some((field.secret.name.clone(), Some(value)))
                } else if field.cleared {
                    Some((field.secret.name.clone(), None))
                } else {
                    None
                }
            })
            .collect();
        self.busy = true;
        self.error = None;
        let task = self.scope.save_plugin_secrets(cx, plugin_scope, id, vars);
        cx.spawn(async move |page, cx| {
            let done = task.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match done {
                    Ok(()) => {
                        page.secrets = None;
                        page.tested = None;
                        super::say("Plugin secrets saved.".into(), false, cx);
                    }
                    Err(e) => page.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn test_mcp(&mut self, p: Plugin, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.tested = None;
        let plugin_scope = p.scope.clone();
        let plugin_id = p.manifest.id.clone();
        let plugin_name = plugin_title(&p).to_owned();
        let task = self.scope.test_plugin_mcp(cx, (&p).into());
        cx.spawn(async move |page, cx| {
            let done = task.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match done {
                    Ok(tools) => {
                        page.tested = Some(TestResult {
                            plugin_scope,
                            plugin_id,
                            plugin_name,
                            tools,
                        });
                    }
                    Err(e) => page.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_log(&self, p: &Plugin, cx: &mut Context<Self>) {
        let path =
            detached_core::plugins::mcp::log_path(kernel::core(cx), &p.scope, &p.manifest.id);
        let task = blocking::run(cx, move || {
            if !path.exists() {
                return Err(Error::Other(
                    "No MCP log yet. Run Test or use a tool first.".into(),
                ));
            }
            detached_core::os::open_path(&path)
        });
        cx.spawn(async move |_, cx| {
            if let Err(e) = task.await {
                cx.update(|cx| super::say(e.to_string(), true, cx));
            }
        })
        .detach();
    }

    fn secrets_card(&self, form: &SecretsForm, cx: &Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = form
            .fields
            .iter()
            .enumerate()
            .map(|(idx, field)| {
                let secret = &field.secret;
                let heading = if secret.title.is_empty() {
                    secret.name.clone()
                } else {
                    format!("{} ({})", secret.title, secret.name)
                };
                let desc = match (secret.description.is_empty(), secret.required) {
                    (true, true) => Some(SharedString::from("Required")),
                    (true, false) => None,
                    (false, true) => Some(SharedString::from(format!(
                        "{} · Required",
                        secret.description
                    ))),
                    (false, false) => Some(SharedString::from(secret.description.clone())),
                };
                let id = SharedString::from(format!(
                    "plugins.secret.{}.{}",
                    form.plugin_id, secret.name
                ));
                let right = div()
                    .w_1_2()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(ui::input(&field.input, cx).id(id)),
                    )
                    .children((field.saved && !secret.required).then(|| {
                        let clear_id = SharedString::from(format!(
                            "plugins.secret.clear.{}.{}",
                            form.plugin_id, secret.name
                        ));
                        let label = if field.cleared { "Undo" } else { "Clear" };
                        button(clear_id, label, !self.busy, cx, move |p, window, cx| {
                            p.toggle_clear_secret(idx, window, cx);
                        })
                    }));
                item(heading, desc, cx).child(right).into_any_element()
            })
            .collect();
        rows.push(
            item_actions(
                item(
                    muted("An empty value keeps the stored one.", cx).text_size(text::small()),
                    None,
                    cx,
                ),
                [
                    button(
                        "plugins.secrets.cancel",
                        "Cancel",
                        !self.busy,
                        cx,
                        |p, _, cx| {
                            p.secrets = None;
                            p.error = None;
                            cx.notify();
                        },
                    )
                    .into_any_element(),
                    primary(
                        "plugins.secrets.save",
                        "Save",
                        !self.busy,
                        cx,
                        |p, _, cx| {
                            p.save_secrets(cx);
                        },
                    )
                    .into_any_element(),
                ],
            )
            .into_any_element(),
        );
        let title = format!("{} · Secrets", form.plugin_name);
        card(Some(&title), None, rows, cx).into_any_element()
    }

    fn tested_card(&self, result: &TestResult, cx: &Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = if result.tools.is_empty() {
            vec![item(muted("This MCP server reported no tools.", cx), None, cx).into_any_element()]
        } else {
            result
                .tools
                .iter()
                .map(|tool| {
                    let id = SharedString::from(format!(
                        "plugins.tool.{}.{}",
                        result.plugin_id, tool.name
                    ));
                    let mode_id = SharedString::from(format!(
                        "plugins.tool.mode.{}.{}",
                        result.plugin_id, tool.name
                    ));
                    let mode = if tool.always_confirm {
                        "Always confirms"
                    } else if tool.read_only {
                        "Read-only"
                    } else {
                        "Confirms"
                    };
                    let desc = (!tool.description.is_empty())
                        .then(|| SharedString::from(tool.description.clone()));
                    item(labeled(id, tool.name.clone()), desc, cx)
                        .child(tag(mode_id, mode, cx).aria_label(mode).test_support())
                        .into_any_element()
                })
                .collect()
        };
        rows.push(
            item(
                button(
                    "plugins.tools.close",
                    "Dismiss",
                    !self.busy,
                    cx,
                    |p, _, cx| {
                        p.tested = None;
                        cx.notify();
                    },
                ),
                None,
                cx,
            )
            .into_any_element(),
        );
        let title = format!(
            "{} · {} tool{}",
            result.plugin_name,
            result.tools.len(),
            if result.tools.len() == 1 { "" } else { "s" }
        );
        card(Some(&title), None, rows, cx).into_any_element()
    }

    fn browse_catalog(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.catalog_loading {
            return;
        }
        self.catalog_open = true;
        self.catalog_loading = true;
        self.catalog_error = None;
        let task = self.scope.plugin_catalog(cx, true);
        cx.spawn(async move |page, cx| {
            let done = task.await;
            let _ = page.update(cx, |p, cx| {
                p.catalog_loading = false;
                match done {
                    Ok(cat) => p.catalog = cat,
                    Err(e) => p.catalog_error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn catalog_card(&self, cx: &Context<Self>) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if self.catalog_loading {
            rows.push(item(muted("Loading catalog…", cx), None, cx).into_any_element());
        } else if let Some(err) = &self.catalog_error {
            rows.push(error("plugins.catalog.error", err.clone(), cx));
        } else if let Some(cat) = &self.catalog {
            let app = adapters::app_version();
            let entries = cat.compatible(&app);
            let installed = self.list.read(cx).value.as_deref().unwrap_or(&[]);
            if entries.is_empty() {
                rows.push(
                    item(muted("No compatible plugins in the catalog.", cx), None, cx)
                        .into_any_element(),
                );
            } else {
                for entry in entries {
                    let detail = [entry.description.as_str(), &entry.version.to_string()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join(" · ");
                    let label = labeled(
                        SharedString::from(format!("plugins.catalog.item.{}", entry.id)),
                        entry.name.clone(),
                    );
                    let row = item(label, Some(detail.into()), cx);
                    let existing = installed
                        .iter()
                        .find(|p| p.scope == Scope::Global && p.manifest.id == entry.id);
                    let mut actions: Vec<AnyElement> = Vec::new();
                    if let Some(p) = existing {
                        if let Some(next) = cat.update_for(p, &app) {
                            let status_id =
                                SharedString::from(format!("plugins.catalog.status.{}", entry.id));
                            let update_id =
                                SharedString::from(format!("plugins.catalog.update.{}", entry.id));
                            let p = p.clone();
                            let version = next.version.clone();
                            actions.push(
                                tag(status_id, "Update available", cx)
                                    .aria_label("Update available")
                                    .test_support()
                                    .into_any_element(),
                            );
                            actions.push(
                                primary(update_id, "Update", !self.busy, cx, move |page, w, cx| {
                                    page.change(
                                        Change::UpdateCatalog(p.clone(), version.clone()),
                                        w,
                                        cx,
                                    );
                                })
                                .into_any_element(),
                            );
                        } else {
                            let status_id =
                                SharedString::from(format!("plugins.catalog.status.{}", entry.id));
                            actions.push(
                                tag(status_id, "Installed", cx)
                                    .aria_label("Installed")
                                    .test_support()
                                    .into_any_element(),
                            );
                        }
                    } else {
                        let install_id =
                            SharedString::from(format!("plugins.catalog.install.{}", entry.id));
                        let id = entry.id.clone();
                        let version = entry.version.clone();
                        actions.push(
                            primary(install_id, "Install", !self.busy, cx, move |page, w, cx| {
                                page.change(
                                    Change::InstallCatalog(
                                        Scope::Global,
                                        id.clone(),
                                        version.clone(),
                                    ),
                                    w,
                                    cx,
                                );
                            })
                            .into_any_element(),
                        );
                    }
                    rows.push(item_actions(row, actions).into_any_element());
                }
            }
        }
        rows.push(
            item(
                button(
                    "plugins.catalog.close",
                    "Close",
                    !self.busy && !self.catalog_loading,
                    cx,
                    |p, _, cx| {
                        p.catalog_open = false;
                        p.catalog_error = None;
                        cx.notify();
                    },
                ),
                None,
                cx,
            )
            .into_any_element(),
        );
        card(Some("Catalog"), None, rows, cx).into_any_element()
    }

    fn section(&self, title: &str, scope: Scope, cx: &Context<Self>) -> AnyElement {
        let list = self.list.read(cx);
        let app = adapters::app_version();
        let mut rows = Vec::new();
        for p in list.value.iter().flatten().filter(|p| p.scope == scope) {
            let id = |what| SharedString::from(format!("plugins.{what}.{}", p.manifest.id));
            let update = self.catalog.as_ref().and_then(|c| c.update_for(p, &app));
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
                (usize::from(p.manifest.mcp.is_some()), "MCP server"),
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
            let title = plugin_title(p).to_owned();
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
            )
            .children(update.map(|_| {
                tag(id("update_available"), "Update available", cx)
                    .aria_label("Update available")
                    .test_support()
            }));
            let mut actions: Vec<AnyElement> = Vec::new();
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
            if !p.manifest.secrets.is_empty() && !matches!(p.state, State::Broken(_)) {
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
            if self.scope.id().is_local() && p.manifest.mcp.is_some() {
                let p = p.clone();
                actions.push(
                    button(id("log"), "Open log", !self.busy, cx, move |page, _, cx| {
                        page.open_log(&p, cx);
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
            rows.push(item_actions(row, actions).into_any_element());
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

fn plugin_title(p: &Plugin) -> &str {
    if p.manifest.name.is_empty() {
        &p.manifest.id
    } else {
        &p.manifest.name
    }
}

fn secret_placeholder(secret: &Secret, saved: bool) -> String {
    if saved {
        "Saved (leave blank to keep)".to_owned()
    } else if let Some(def) = &secret.default {
        format!("Default: {def}")
    } else if secret.required {
        "Required".to_owned()
    } else {
        "Optional".to_owned()
    }
}

impl gpui_kit::Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let browse = button(
            "plugins.catalog.browse",
            if self.catalog_open {
                "Refresh catalog"
            } else {
                "Browse catalog"
            },
            !self.busy && !self.catalog_loading,
            cx,
            |p, _, cx| p.browse_catalog(cx),
        )
        .into_any_element();
        let mut page = layout(
            "settings.plugins",
            "Plugins",
            "Install plugins from a folder or the signed catalog.",
            Some(browse),
            cx,
        );
        if let Machine::Host(host) = &self.scope.id().machine {
            page = page.child(tag("settings.plugins.host", host.clone(), cx));
        }
        page.children(self.catalog_open.then(|| self.catalog_card(cx)))
            .children(self.source.as_ref().map(|_| {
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
            .children(self.secrets.as_ref().map(|f| self.secrets_card(f, cx)))
            .children(self.tested.as_ref().map(|r| self.tested_card(r, cx)))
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
