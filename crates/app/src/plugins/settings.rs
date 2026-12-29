mod catalog;
mod consent;
mod following;
mod forms;
mod installed;
mod values;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::plugins::catalog::{Catalog, Version};
use detached_core::plugins::{GitUpdate, Plugin, Scope, Secret, mcp::ToolInfo};
use gpui_kit::{
    AnyView, App, AppContext, AsyncApp, AsyncWindowContext, Context, Entity, IntoElement,
    ParentElement, PathPromptOptions, Render, Subscription, Task, WeakEntity, Window,
};
use kernel::activity::{Level, Notice, ToastAction};
use kernel::calls::Scope as Route;
use kernel::plugins::Edit;
use kernel::resource::Interest;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::controls::{FieldState, button};
use kit::patterns::{banner, said, settings_page};

use crate::window::{confirm, in_sight};
use following::page;

pub(super) fn installed(window: &mut Window, cx: &mut App) -> AnyView {
    page(Shows::Installed, window, cx)
}

pub(super) fn catalog(window: &mut Window, cx: &mut App) -> AnyView {
    page(Shows::Catalog, window, cx)
}

fn page_here(shows: Shows, window: &mut Window, cx: &mut App) -> Entity<Page> {
    let scope = Workspace::get(cx).scope().clone();
    let ws = Workspace::get(cx).id().map(str::to_owned);
    cx.new(|cx| {
        let mut page = Page {
            ws,
            list: Interest::observe_view(
                kernel::plugins::list(cx, scope.clone()),
                true,
                Page::read_catalog,
                cx,
            ),
            scope,
            source: None,
            path: cx.new(|cx| FieldState::new(window, cx).placeholder("/home/me/plugin")),
            secrets: None,
            tested: None,
            git: None,
            git_open: false,
            update: None,
            catalog: None,
            open: HashSet::new(),
            into_all: true,
            catalog_loading: false,
            _stored: None,
            catalog_error: None,
            texts: HashMap::new(),
            shows,
            busy: false,
            error: None,
        };
        page.read_catalog(cx);
        if shows == Shows::Catalog {
            page.load_catalog(cx);
        }
        page
    })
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
    /// What was typed for a plugin from Git; kept while its sheet is closed.
    git: Option<GitForm>,
    git_open: bool,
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
    /// Reads the stored catalog, until a newer one is loaded.
    _stored: Option<Task<()>>,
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
        self.git_open = true;
        let mut typed =
            |example: &'static str| cx.new(|cx| FieldState::new(window, cx).placeholder(example));
        self.git.get_or_insert_with(|| GitForm {
            url: typed("https://host/org/plugin.git"),
            rev: typed("v1.0.0"),
            subdir: typed("plugins/mine"),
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
        let install_scope = self.chosen_scope();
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
        let name = catalog::git_name(&url, subdir.as_deref());
        let edit = Edit::AddGit {
            scope: install_scope,
            url,
            rev,
            subdir,
        };
        self.run_edit(edit, Some(name), None, window, cx);
    }

    /// Shows why an act failed; whether somebody sees it.
    fn fail(&mut self, why: &str, cx: &mut Context<Self>) -> bool {
        self.error = Some(why.to_owned());
        cx.notify();
        in_sight(cx.entity_id(), cx)
    }

    fn run_edit(
        &mut self,
        edit: Edit,
        install_name: Option<String>,
        clear_tested: Option<(Scope, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        let clear_git = install_name.is_some();
        let scope = self.scope.clone();
        let done = scope.edit_plugin(cx, edit);
        crate::spawn_entity_in(window, cx, async move |page, cx| {
            let (waits, error) = outcome(done.await);
            let seen = is_seen(&page, cx);
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                if error.is_none() {
                    if clear_git {
                        (p.git, p.git_open) = (None, false);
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
                p.list.refresh(cx);
                cx.notify();
            });
            if error.is_none() {
                catalog::installed(install_name, seen, waits.is_some(), cx);
            }
            told(&page, error, cx);
            review(scope, waits, seen, &page, cx);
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
        self.run_edit(edit, None, clear_tested, window, cx);
    }

    /// Asks first when `change` deletes files or ends what runs.
    fn change(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((title, says, act)) = self.asks(&change, cx) else {
            return self.start(change, window, cx);
        };
        let page = cx.weak_entity();
        let go = move |window: &mut Window, cx: &mut App| {
            let change = change.clone();
            _ = page.update(cx, |page, cx| page.start(change, window, cx));
        };
        confirm("plugins.sure", title, says, (act, go)).show(window, cx);
    }

    fn asks(&self, change: &Change, cx: &App) -> Option<(String, String, &'static str)> {
        match change {
            Change::Remove(p) if !p.dev => Some((
                format!("Remove {}?", plugin_title(p)),
                "Its files and the secrets saved for it are deleted.".into(),
                "Remove",
            )),
            Change::Disable(p) => {
                let live = super::tab::open_tuis(p, &self.scope.id().machine, cx);
                (!live.is_empty()).then(|| {
                    let title = format!("Turn off {}?", plugin_title(p));
                    (
                        title,
                        format!("This ends:\n{}", live.join("\n")),
                        "Turn off",
                    )
                })
            }
            _ => None,
        }
    }

    fn start(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        if let Change::Review(plugin) = change {
            return consent::ask(self.scope.clone(), plugin, window, cx);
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
        let catalog_name = match &change {
            Change::InstallCatalog(_, id, _) => {
                Some(catalog::catalog_name(self.catalog.as_ref(), id))
            }
            _ => None,
        };
        let clear_for = match &change {
            Change::Remove(p) => Some((p.scope.clone(), p.manifest.id.clone(), true)),
            Change::Disable(p) | Change::Update(p) | Change::UpdateCatalog(p, _) => {
                Some((p.scope.clone(), p.manifest.id.clone(), false))
            }
            _ => None,
        };
        crate::spawn_entity_in(window, cx, async move |page, cx| {
            let mut install_name = None;
            let result: Result<Option<Option<Plugin>>> = async {
                let pick = folder.is_none()
                    && matches!(
                        change,
                        Change::Add(_) | Change::AddDev(_) | Change::Update(_)
                    );
                let folder = if pick {
                    let options = PathPromptOptions {
                        files: false,
                        directories: true,
                        multiple: false,
                        prompt: None,
                    };
                    match crate::util::ask_paths(options, cx)
                        .await
                        .and_then(|paths| paths.into_iter().next())
                    {
                        Some(path) => Some(path),
                        None => return Ok(None),
                    }
                } else {
                    folder
                };
                install_name = match &change {
                    Change::Add(_) | Change::AddDev(_) => {
                        Some(catalog::folder_name(folder.as_deref()))
                    }
                    Change::InstallCatalog(..) => catalog_name,
                    _ => None,
                };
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
                    Change::Review(_) => return Ok(None),
                };
                let task = cx
                    .update(|_, cx| scope.edit_plugin(cx, edit))
                    .map_err(|_| Error::Cancelled)?;
                task.await.map(Some)
            }
            .await;
            let applied = matches!(result, Ok(Some(_)));
            let (waits, error) = outcome(result.map(Option::flatten));
            let seen = is_seen(&page, cx);
            let _ = page.update(cx, |p, cx| {
                p.busy = false;
                if error.is_none() {
                    p.source = None;
                    if applied {
                        p.update = None;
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
                p.list.refresh(cx);
                cx.notify();
            });
            if error.is_none() && applied {
                catalog::installed(install_name, seen, waits.is_some(), cx);
            }
            told(&page, error, cx);
            review(scope, waits, seen, &page, cx);
        })
        .detach();
        cx.notify();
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
                if done.is_ok() {
                    (page.secrets, page.tested) = (None, None);
                }
                cx.notify();
            });
            told(&page, done.err(), cx);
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
            let error = match done {
                Ok(tools) => {
                    let tested = Some(TestResult {
                        plugin_scope,
                        plugin_id,
                        tools,
                    });
                    _ = page.update(cx, |page, _| page.tested = tested);
                    None
                }
                Err(e) => Some(e),
            };
            _ = page.update(cx, |page, cx| {
                page.busy = false;
                cx.notify();
            });
            told(&page, error, cx);
        })
        .detach();
        cx.notify();
    }

    /// Takes the catalog that was read last, on this page or the other.
    fn read_catalog(&mut self, cx: &mut Context<Self>) {
        let stored = self.scope.plugin_catalog(cx, false);
        self._stored = Some(kernel::spawn_entity(cx, async move |page, cx| {
            if let Ok(Some(cat)) = stored.await {
                _ = page.update(cx, |p, cx| {
                    p.catalog = Some(cat);
                    cx.notify();
                });
            }
        }));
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
                    Ok(cat) => {
                        (p.catalog, p._stored) = (cat, None);
                        p.list.refresh(cx);
                    }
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

/// The plugin that waits for a yes, or what went wrong.
fn outcome(done: Result<Option<Plugin>>) -> (Option<Plugin>, Option<Error>) {
    match done {
        Ok(waits) => (waits, None),
        Err(e) => (None, Some(e)),
    }
}

fn told(page: &WeakEntity<Page>, error: Option<Error>, cx: &mut AsyncApp) {
    match error {
        Some(Error::Cancelled) | None => {}
        Some(e) => crate::tell(page, cx, e.to_string(), Page::fail),
    }
}

fn is_seen(page: &WeakEntity<Page>, cx: &mut AsyncWindowContext) -> bool {
    page.update_in(cx, |_, window, cx| {
        crate::settings::shows_page(cx.entity_id(), window, cx)
    })
    .unwrap_or(false)
}

/// Shows what `plugin` would run, once the page it was added on has given way; a notice tells of
/// it when that page was left.
fn review(
    scope: Route,
    plugin: Option<Plugin>,
    seen: bool,
    page: &WeakEntity<Page>,
    cx: &mut AsyncWindowContext,
) {
    let Some(plugin) = plugin else { return };
    if seen {
        _ = page.update_in(cx, |_, window, cx| consent::ask(scope, plugin, window, cx));
        return;
    }
    let cx: &mut AsyncApp = cx;
    cx.update(|cx| {
        let open = ToastAction::Open {
            what: "plugins",
            of: plugin.manifest.id.clone(),
        };
        let notice = Notice {
            level: Level::Warn,
            title: format!("{} waits for your yes", plugin_title(&plugin)),
            action: Some(("Look".into(), open)),
            ..Notice::default()
        };
        kernel::activity::notify(notice, cx);
    });
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_texts(window, cx);
        let fault = match (&self.error, self.list.read(cx).error.as_ref()) {
            (Some(e), _) => Some(said("plugins.error", e.clone(), Tone::Bad).into_any_element()),
            (None, Some(e)) => Some(
                banner("plugins.error", e.clone())
                    .tone(Tone::Bad)
                    .button(
                        button("plugins.error.retry", "Try again")
                            .quiet()
                            .on_click(cx.listener(|p, _, _, cx| p.list.refresh(cx))),
                    )
                    .into_any_element(),
            ),
            (None, None) => None,
        };
        let on = crate::settings::on_host("settings.plugins.host", self.scope.id(), cx);
        let page = match self.shows {
            Shows::Installed => settings_page("settings.plugins", "Installed", []),
            Shows::Catalog => settings_page("settings.catalog", "Catalog", []),
        };
        let page = page.children(on);
        match (self.shows, self.git.as_ref().filter(|_| self.git_open)) {
            (Shows::Installed, _) => page.children(fault).children(self.installed(cx)),
            (_, Some(form)) => (page.children(self.add_to_row(cx)))
                .child(self.catalog(cx))
                .child(self.sources(cx))
                .child(self.git_sheet(form, fault, cx)),
            _ => (page.children(fault).children(self.add_to_row(cx)))
                .child(self.catalog(cx))
                .child(self.sources(cx)),
        }
    }
}
