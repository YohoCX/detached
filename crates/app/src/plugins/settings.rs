use std::collections::HashMap;
use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::plugins::{GitUpdate, Plugin, Scope, Secret, SectionDiff, State, mcp::ToolInfo};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, AsyncWindowContext, Context, Entity, FontWeight,
    IntoElement, ParentElement, PathPromptOptions, PromptLevel, SharedString,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div,
};
use kernel::blocking;
use kernel::calls::{Machine, Scope as Route};
use kernel::plugins::Edit;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use ui::page::{
    button, card, error, heading, item, item_actions, labeled, layout, muted, primary, tag,
};
use ui::{radius, space, text, theme};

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
        secrets: None,
        tested: None,
        git: None,
        update: None,
        busy: false,
        error: None,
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

fn short(s: &str) -> &str {
    s.char_indices().nth(7).map_or(s, |(i, _)| &s[..i])
}

struct GitForm {
    scope: Scope,
    url: Entity<InputState>,
    rev: Entity<InputState>,
    subdir: Entity<InputState>,
}

enum UpdateView {
    UpToDate,
    Available(Box<(Plugin, GitUpdate)>),
}

struct Page {
    scope: Route,
    source: Option<Change>,
    path: Entity<InputState>,
    git: Option<GitForm>,
    update: Option<(Scope, String, UpdateView)>,
    ws: Option<String>,
    list: Interest<Vec<Plugin>>,
    secrets: Option<SecretsForm>,
    tested: Option<TestResult>,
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
    fn open_git(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.source = None;
        self.error = None;
        self.git = Some(GitForm {
            scope,
            url: cx
                .new(|cx| InputState::new(window, cx).placeholder("https://host/org/plugin.git")),
            rev: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Tag, branch, or full commit SHA")
            }),
            subdir: cx.new(|cx| InputState::new(window, cx).placeholder("Optional subfolder")),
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
        let install_scope = form.scope.clone();
        if url.is_empty() {
            self.error = Some("Enter a Git repository URL.".into());
            cx.notify();
            return;
        }
        if rev.is_empty() {
            self.error = Some("Enter a tag, branch, or commit SHA.".into());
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
        cx.spawn_in(window, async move |page, cx| {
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
        cx.spawn_in(window, async move |page, cx| {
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
        let clear_for = match &change {
            Change::Remove(p) => Some((p.scope.clone(), p.manifest.id.clone(), true)),
            Change::Disable(p) | Change::Update(p) => {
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
                        if let Some((plugin_scope, id, removed)) = clear_for {
                            if removed {
                                p.logs.remove(&(plugin_scope.clone(), id.clone()));
                                if p.secrets.as_ref().is_some_and(|s| {
                                    s.plugin_scope == plugin_scope && s.plugin_id == id
                                }) {
                                    p.secrets = None;
                                }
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
        let commands = plugin
            .manifest
            .commands()
            .map(|c| format!("{c:?}"))
            .collect::<Vec<_>>()
            .join("\n");
        let title = if commands.is_empty() {
            format!("Allow {}'s skills?", plugin.manifest.name)
        } else {
            format!("Allow {} to run code?", plugin.manifest.name)
        };
        let machine = if scope.id().is_local() {
            "this machine"
        } else {
            "the host"
        };
        let scope_label = match plugin.scope {
            Scope::Global => "global",
            Scope::Workspace(_) => "workspace",
        };
        let detail = if commands.is_empty() {
            format!(
                "{} ({scope_label}) provides agent skills on {machine}. Review its files before allowing agents to load them.",
                plugin.manifest.id,
            )
        } else {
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
            format!(
                "{} ({scope_label}) runs code as you on {machine}. It can read, change and send anything your account can.\n\n{commands}{hooks}\n\nPrograms on PATH can change independently of these files.",
                plugin.manifest.id,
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

    fn git_form(&self, form: &GitForm, cx: &Context<Self>) -> AnyElement {
        let field = |label: &str, id: &'static str, input: &Entity<InputState>| {
            item(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .child(heading(label, cx))
                    .child(ui::input(input, cx).id(id)),
                None,
                cx,
            )
            .into_any_element()
        };
        let mut rows = vec![
            field("Repository URL", "plugins.git.url", &form.url),
            field("Ref", "plugins.git.rev", &form.rev),
            field("Subfolder (optional)", "plugins.git.subdir", &form.subdir),
        ];
        if let Some(ws) = self.ws.clone() {
            let is_ws = matches!(form.scope, Scope::Workspace(_));
            let page = cx.entity();
            rows.push(
                item(
                    "Scope",
                    Some("Install for all workspaces or only this one.".into()),
                    cx,
                )
                .child(ui::segmented(
                    "plugins.git.scope",
                    &[(false, "Global"), (true, "Workspace")],
                    is_ws,
                    move |use_ws, _, cx| {
                        let next = if use_ws {
                            Scope::Workspace(ws.clone())
                        } else {
                            Scope::Global
                        };
                        page.update(cx, |p, cx| {
                            if let Some(form) = &mut p.git {
                                form.scope = next;
                                cx.notify();
                            }
                        });
                    },
                    cx,
                ))
                .into_any_element(),
            );
        }
        rows.push(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(space::SM)
                .px(space::LG)
                .py(space::MD)
                .child(button(
                    "plugins.git.cancel",
                    "Cancel",
                    !self.busy,
                    cx,
                    |p, _, cx| {
                        p.git = None;
                        p.error = None;
                        cx.notify();
                    },
                ))
                .child(primary(
                    "plugins.git.submit",
                    "Install",
                    !self.busy,
                    cx,
                    |p, w, cx| p.install_git(w, cx),
                ))
                .into_any_element(),
        );
        card(Some("Add from Git"), None, rows, cx).into_any_element()
    }

    fn update_panel(
        &self,
        id: &impl Fn(&str) -> SharedString,
        view: &UpdateView,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        match view {
            UpdateView::UpToDate => div()
                .px(space::LG)
                .pb(space::MD)
                .text_size(text::small())
                .text_color(t.muted)
                .child(labeled(id("upToDate"), "Up to date"))
                .into_any_element(),
            UpdateView::Available(boxed) => {
                let (target, upd) = boxed.as_ref();
                fn ver(s: &str) -> &str {
                    if s.is_empty() { "none" } else { s }
                }
                let mut summary = format!(
                    "Update available: {} ({}) → {} ({})",
                    upd.current_rev,
                    short(&upd.current_commit),
                    upd.next_rev,
                    short(&upd.next_commit),
                );
                if upd.diff.old_version != upd.diff.new_version {
                    summary.push_str(&format!(
                        " · version {} → {}",
                        ver(&upd.diff.old_version),
                        ver(&upd.diff.new_version),
                    ));
                }
                let sections: [(&str, &SectionDiff); 5] = [
                    ("Commands", &upd.diff.commands),
                    ("Secrets", &upd.diff.secrets),
                    ("Hooks", &upd.diff.hooks),
                    ("MCP", &upd.diff.mcp),
                    ("Skills", &upd.diff.skills),
                ];
                let mut body = div()
                    .mx(space::LG)
                    .mb(space::MD)
                    .p(space::MD)
                    .rounded(radius::ITEM)
                    .border_1()
                    .border_color(t.line)
                    .bg(t.card_inset)
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        labeled(id("updateSummary"), summary)
                            .text_size(text::small())
                            .font_weight(FontWeight::MEDIUM),
                    );
                for (title, sec) in sections {
                    if sec.is_empty() {
                        continue;
                    }
                    let mut group = div()
                        .flex()
                        .flex_col()
                        .gap(space::XXS)
                        .child(heading(title, cx));
                    for (sign, color, lines) in [
                        ('-', t.error, &sec.removed),
                        ('+', t.success, &sec.added),
                        ('~', t.warning, &sec.changed),
                    ] {
                        for line in lines {
                            group = group.child(
                                div()
                                    .text_size(text::small())
                                    .font_family(theme::mono(cx))
                                    .text_color(color)
                                    .child(format!("{sign} {line}")),
                            );
                        }
                    }
                    body = body.child(group);
                }
                if upd.diff.is_empty() {
                    let note = if upd.files_changed {
                        "Plugin files changed; review is required after updating."
                    } else {
                        "No plugin files changed; only the Git commit changed."
                    };
                    body = body.child(muted(note, cx).text_size(text::small()));
                }
                let target = target.clone();
                let next_rev = upd.next_rev.clone();
                let next_commit = upd.next_commit.clone();
                body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .gap(space::SM)
                        .child(button(
                            "plugins.git.dismissUpdate",
                            "Cancel",
                            !self.busy,
                            cx,
                            |p, _, cx| {
                                p.update = None;
                                cx.notify();
                            },
                        ))
                        .child(primary(
                            "plugins.git.applyUpdate",
                            "Update",
                            !self.busy,
                            cx,
                            move |p, w, cx| {
                                p.apply_git_update(
                                    target.clone(),
                                    next_rev.clone(),
                                    next_commit.clone(),
                                    w,
                                    cx,
                                )
                            },
                        )),
                )
                .into_any_element()
            }
        }
    }

    fn section(&self, title: &str, scope: Scope, cx: &Context<Self>) -> AnyElement {
        let t = theme(cx);
        let list = self.list.read(cx);
        let mut rows = Vec::new();
        for p in list.value.iter().flatten().filter(|p| p.scope == scope) {
            let id = |what: &str| SharedString::from(format!("plugins.{what}.{}", p.manifest.id));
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
            );
            let mut actions: Vec<AnyElement> = Vec::new();
            let toggle: (_, _, fn(Plugin) -> Change) = match p.state {
                State::Off => ("enable", "Turn on", Change::Enable),
                State::Consent => ("review", "Review", Change::Review),
                _ => ("disable", "Turn off", Change::Disable),
            };
            if !(toggle.0 == "disable" && matches!(p.state, State::Broken(_))) {
                let p_act = p.clone();
                actions.push(
                    button(
                        id(toggle.0),
                        toggle.1,
                        !self.busy,
                        cx,
                        move |page, window, cx| {
                            page.change(toggle.2(p_act.clone()), window, cx);
                        },
                    )
                    .into_any_element(),
                );
            }
            if p.git.is_some() {
                let p_check = p.clone();
                actions.push(
                    button(
                        id("check"),
                        "Check for update",
                        !self.busy,
                        cx,
                        move |page, window, cx| {
                            page.check_update(p_check.clone(), window, cx);
                        },
                    )
                    .into_any_element(),
                );
            } else {
                let p_upd = p.clone();
                actions.push(
                    button(
                        id("update"),
                        "Update from folder",
                        !self.busy,
                        cx,
                        move |page, window, cx| {
                            page.change(Change::Update(p_upd.clone()), window, cx);
                        },
                    )
                    .into_any_element(),
                );
            }
            {
                let p_rm = p.clone();
                actions.push(
                    button(
                        id("remove"),
                        "Remove",
                        !self.busy,
                        cx,
                        move |page, window, cx| {
                            page.change(Change::Remove(p_rm.clone()), window, cx);
                        },
                    )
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
            let mut block = div().flex().flex_col().min_w_0().child(row);
            if let Some(git) = &p.git {
                let mut src = format!("{} · {} ({})", git.url, git.rev, short(&git.commit));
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
                entry = entry.child(hooks);
            }
            if let Some(log) = self.logs.get(&log_key) {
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
                    .font_family(theme::mono(cx))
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
                entry = entry.child(box_);
            }
            if let Some((u_scope, u_id, view)) = &self.update
                && u_scope == &p.scope
                && u_id == &p.manifest.id
            {
                entry = entry.child(self.update_panel(&id, view, cx));
            }
            rows.push(entry.into_any_element());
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
        let (id, git_id) = match scope {
            Scope::Global => ("plugins.add.global", "plugins.addGit.global"),
            Scope::Workspace(_) => ("plugins.add.workspace", "plugins.addGit.workspace"),
        };
        let add_scope = scope.clone();
        rows.push(
            item(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(space::SM)
                    .child(button(
                        id,
                        "Add a plugin…",
                        !self.busy,
                        cx,
                        move |p, w, cx| p.change(Change::Add(add_scope.clone()), w, cx),
                    ))
                    .child(button(
                        git_id,
                        "Add from Git…",
                        !self.busy,
                        cx,
                        move |p, w, cx| p.open_git(scope.clone(), w, cx),
                    )),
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
        let mut page = layout(
            "settings.plugins",
            "Plugins",
            "Install plugins from a folder or a Git repository.",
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
        .children(self.secrets.as_ref().map(|f| self.secrets_card(f, cx)))
        .children(self.tested.as_ref().map(|r| self.tested_card(r, cx)))
        .children(self.git.as_ref().map(|form| self.git_form(form, cx)))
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

#[cfg(test)]
mod tests {
    use super::short;

    #[test]
    fn short_slices_on_char_boundaries() {
        assert_eq!(short("abcdef0123456789"), "abcdef0");
        assert_eq!(short("abc"), "abc");
        assert_eq!(short("abcdefé0"), "abcdefé");
        assert_eq!(short("éééééééé"), "ééééééé");
    }
}
