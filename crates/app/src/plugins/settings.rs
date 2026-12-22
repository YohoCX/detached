mod catalog;
mod consent;
mod forms;
mod installed;
mod values;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::plugins::catalog::{Catalog, Version};
use detached_core::plugins::{GitUpdate, Plugin, Scope, Secret, mcp::ToolInfo};
use gpui_kit::{
    AnyView, App, AppContext, AsyncWindowContext, Context, Entity, IntoElement, ParentElement,
    PathPromptOptions, PromptLevel, Render, Subscription, WeakEntity, Window,
};
use kernel::calls::{Machine, Scope as Route};
use kernel::plugins::Edit;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::FieldState;
use kit::patterns::{said, settings_page};

pub(super) fn installed(window: &mut Window, cx: &mut App) -> AnyView {
    page(Shows::Installed, window, cx)
}

pub(super) fn catalog(window: &mut Window, cx: &mut App) -> AnyView {
    page(Shows::Catalog, window, cx)
}

fn page(shows: Shows, window: &mut Window, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    let ws = Workspace::get(cx).id().map(str::to_owned);
    cx.new(|cx| {
        let stored = scope.plugin_catalog(cx, false);
        kernel::spawn_entity(cx, async move |page, cx| {
            if let Ok(Some(cat)) = stored.await {
                let _ = page.update(cx, |p: &mut Page, cx| {
                    if p.catalog.is_none() {
                        p.catalog = Some(cat);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        let mut page = Page {
            ws,
            list: Interest::view(kernel::plugins::list(cx, scope.clone()), cx),
            scope,
            source: None,
            path: cx.new(|cx| FieldState::new(window, cx).placeholder("/home/me/plugin")),
            secrets: None,
            tested: None,
            git: None,
            update: None,
            catalog: None,
            open: HashSet::new(),
            into_all: true,
            catalog_loading: false,
            catalog_error: None,
            texts: HashMap::new(),
            shows,
            busy: false,
            error: None,
        };
        if shows == Shows::Catalog {
            page.load_catalog(cx);
        }
        page
    })
    .into()
}

struct SecretField {
    secret: Secret,
    input: Entity<FieldState>,
    saved: bool,
    cleared: bool,
}

struct SecretsForm {
    plugin_scope: Scope,
    plugin_id: String,
    fields: Vec<SecretField>,
}

struct TestResult {
    plugin_scope: Scope,
    plugin_id: String,
    tools: Vec<ToolInfo>,
}

struct GitForm {
    url: Entity<FieldState>,
    rev: Entity<FieldState>,
    subdir: Entity<FieldState>,
}

enum UpdateView {
    UpToDate,
    Available(Box<(Plugin, GitUpdate)>),
}

type SettingKey = (Option<String>, String, String);

/// A text setting while it is being typed.
struct Text {
    input: Entity<FieldState>,
    synced: Option<String>,
    saved: String,
    pending: usize,
    _typed: Subscription,
}

#[derive(Clone, Copy, PartialEq)]
enum Shows {
    Installed,
    Catalog,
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
    path: Entity<FieldState>,
    git: Option<GitForm>,
    update: Option<(Scope, String, UpdateView)>,
    ws: Option<String>,
    list: Interest<Vec<Plugin>>,
    secrets: Option<SecretsForm>,
    tested: Option<TestResult>,
    catalog: Option<Catalog>,
    /// The plugins whose details are shown.
    open: HashSet<(Scope, String)>,
    /// A new one works in every workspace, not in this alone.
    into_all: bool,
    catalog_loading: bool,
    catalog_error: Option<String>,
    texts: HashMap<SettingKey, Text>,
    shows: Shows,
    busy: bool,
    error: Option<String>,
}

#[derive(Clone)]
enum Change {
    Add(Scope),
    AddDev(Scope),
    Update(Plugin),
    InstallCatalog(Scope, String, Version),
    UpdateCatalog(Plugin, Version),
    Enable(Plugin),
    Disable(Plugin),
    Review(Plugin),
    Remove(Plugin),
}

impl Page {
    fn open_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.source = None;
        self.error = None;
        self.git = Some(GitForm {
            url: cx
                .new(|cx| FieldState::new(window, cx).placeholder("https://host/org/plugin.git")),
            rev: cx.new(|cx| {
                FieldState::new(window, cx).placeholder("Tag, branch, or full commit SHA")
            }),
            subdir: cx.new(|cx| FieldState::new(window, cx).placeholder("Optional subfolder")),
        });
        cx.notify();
    }

    fn install_git(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(form) = &self.git else { return };
        let url = form.url.read(cx).value().trim().to_string();
        let rev = form.rev.read(cx).value().trim().to_string();
        let subdir = form.subdir.read(cx).value().trim().to_string();
        let subdir = (!subdir.is_empty()).then_some(subdir);
        let install_scope = self.into_scope();
        if url.is_empty() {
            self.error = Some("Give the address of its repository".into());
            cx.notify();
            return;
        }
        if rev.is_empty() {
            self.error = Some("Give a tag, a branch or a commit".into());
            cx.notify();
            return;
        }
        let edit = Edit::AddGit {
            scope: install_scope,
            url,
            rev,
            subdir,
        };
        self.run_edit(edit, true, None, window, cx);
    }

    fn run_edit(
        &mut self,
        edit: Edit,
        clear_git: bool,
        clear_tested: Option<(Scope, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        let scope = self.scope.clone();
        crate::spawn_entity_in(window, cx, async move |page, cx| {
            let result: Result<()> = async {
                let task = page
                    .update(cx, |_, cx| scope.edit_plugin(cx, edit))
                    .map_err(|_| Error::Cancelled)?;
                if let Some(plugin) = task.await? {
                    let _ = page.update(cx, |p, _| p.update = None);
                    Self::review(&scope, plugin, &page, cx).await?;
                }
                Ok(())
            }
            .await;
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                if result.is_ok() {
                    if clear_git {
                        p.git = None;
                        crate::settings::open(cx, "plugins");
                    }
                    p.update = None;
                    if let Some((plugin_scope, id)) = clear_tested
                        && p.tested
                            .as_ref()
                            .is_some_and(|t| t.plugin_scope == plugin_scope && t.plugin_id == id)
                    {
                        p.tested = None;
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

    fn check_update(&mut self, plugin: Plugin, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.update = None;
        let scope = self.scope.clone();
        let target = (&plugin).into();
        crate::spawn_entity_in(window, cx, async move |page, cx| {
            let result: Result<Option<GitUpdate>> = async {
                let task = page
                    .update(cx, |_, cx| scope.check_plugin_update(cx, target))
                    .map_err(|_| Error::Cancelled)?;
                task.await
            }
            .await;
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                match result {
                    Ok(Some(upd)) => {
                        p.update = Some((
                            plugin.scope.clone(),
                            plugin.manifest.id.clone(),
                            UpdateView::Available(Box::new((plugin, upd))),
                        ));
                    }
                    Ok(None) => {
                        p.update = Some((
                            plugin.scope.clone(),
                            plugin.manifest.id.clone(),
                            UpdateView::UpToDate,
                        ));
                    }
                    Err(e) => p.error = Some(e.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn apply_git_update(
        &mut self,
        plugin: Plugin,
        rev: String,
        commit: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let clear_tested = Some((plugin.scope.clone(), plugin.manifest.id.clone()));
        let edit = Edit::UpdateGit {
            target: (&plugin).into(),
            rev,
            commit,
        };
        self.run_edit(edit, false, clear_tested, window, cx);
    }

    fn change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.git = None;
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
        let adds = matches!(
            change,
            Change::Add(_) | Change::AddDev(_) | Change::InstallCatalog(..)
        );
        let clear_for = match &change {
            Change::Remove(p) => Some((p.scope.clone(), p.manifest.id.clone(), true)),
            Change::Disable(p) | Change::Update(p) | Change::UpdateCatalog(p, _) => {
                Some((p.scope.clone(), p.manifest.id.clone(), false))
            }
            _ => None,
        };
        crate::spawn_entity_in(window, cx, async move |page, cx| {
            let result: Result<bool> = async {
                let pick = folder.is_none()
                    && matches!(
                        change,
                        Change::Add(_) | Change::AddDev(_) | Change::Update(_)
                    );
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
                if let Change::Remove(p) = &change
                    && !p.dev
                {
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
                    Change::AddDev(scope) => Edit::AddDev(scope, folder.ok_or(Error::Cancelled)?),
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
                    if *applied {
                        p.update = None;
                        if adds {
                            crate::settings::open(cx, "plugins");
                        }
                        if let Some((plugin_scope, id, removed)) = clear_for {
                            if removed
                                && p.secrets.as_ref().is_some_and(|s| {
                                    s.plugin_scope == plugin_scope && s.plugin_id == id
                                })
                            {
                                p.secrets = None;
                            }
                            if p.tested.as_ref().is_some_and(|t| {
                                t.plugin_scope == plugin_scope && t.plugin_id == id
                            }) {
                                p.tested = None;
                            }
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
        let (title, detail) = consent::prompt(&plugin, scope.id().is_local());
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
        crate::spawn_entity_in(window, cx, async move |page, cx| {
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
                                    FieldState::new(window, cx)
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
        kernel::spawn_entity(cx, async move |page, cx| {
            let done = task.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match done {
                    Ok(()) => {
                        page.secrets = None;
                        page.tested = None;
                        kernel::activity::say("Plugin secrets saved.", false, cx);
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
        let task = self.scope.test_plugin_mcp(cx, (&p).into());
        kernel::spawn_entity(cx, async move |page, cx| {
            let done = task.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match done {
                    Ok(tools) => {
                        page.tested = Some(TestResult {
                            plugin_scope,
                            plugin_id,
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

    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.catalog_loading {
            return;
        }
        self.catalog_loading = true;
        self.catalog_error = None;
        let task = self.scope.plugin_catalog(cx, true);
        kernel::spawn_entity(cx, async move |page, cx| {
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

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_texts(window, cx);
        let fault = self.error.as_ref().or(self.list.read(cx).error.as_ref());
        let fault = fault.map(|e| said("plugins.error", e.clone(), Tone::Bad));
        let on = match &self.scope.id().machine {
            Machine::Host(host) => Some(said(
                "settings.plugins.host",
                format!("On {}", crate::remote::host_name(host, cx)),
                Tone::Dim,
            )),
            Machine::Local => None,
        };
        let page = match self.shows {
            Shows::Installed => settings_page("settings.plugins", "Installed", []),
            Shows::Catalog => settings_page("settings.catalog", "Catalog", []),
        };
        let page = page.children(on).children(fault);
        match self.shows {
            Shows::Installed => page.children(self.installed(cx)),
            Shows::Catalog => page.child(self.sources(cx)).child(self.catalog(cx)),
        }
    }
}
