//! Accounts: where repositories, merge requests and issues come from, each checked as the page
//! opens.

use std::collections::HashMap;

use detached_core::accounts::valid_base_url;
use detached_core::jira::{self, JiraAccountInput, JiraFlavor};
use detached_core::types::{AccountInput, Provider, VerifyResult};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, Global, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Styled, Task, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{JiraEdit, Machine, Scope, ScopeId, SettingsEdit, SettingsPage};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::row;
use kit::controls::{Button, Field, FieldEvent, FieldState, button, field, select};
use kit::patterns::{Setting, empty, said, setting, settings, settings_page};
use kit::tokens::{space, width};

const WAITS: &str = "A token no longer works";
const HTTPS: &str = "The address starts with https://";

#[derive(Clone, Copy, PartialEq)]
enum Service {
    GitHub,
    GitHubEnterprise,
    GitLab,
    GitLabOwn,
    Jira,
}

use Service::*;

const SERVICES: [Service; 5] = [GitHub, GitHubEnterprise, GitLab, GitLabOwn, Jira];

impl Service {
    fn of(provider: &Provider) -> Self {
        match provider {
            Provider::Github => GitHub,
            Provider::GithubEnterprise => GitHubEnterprise,
            Provider::Gitlab => GitLab,
            Provider::GitlabSelfHosted => GitLabOwn,
        }
    }

    /// None for Jira, which holds no repositories.
    fn provider(self) -> Option<Provider> {
        Some(match self {
            GitHub => Provider::Github,
            GitHubEnterprise => Provider::GithubEnterprise,
            GitLab => Provider::Gitlab,
            GitLabOwn => Provider::GitlabSelfHosted,
            Jira => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            GitHub => "GitHub",
            GitHubEnterprise => "GitHub Enterprise",
            GitLab => "GitLab.com",
            GitLabOwn => "GitLab self-hosted",
            Jira => "Jira",
        }
    }

    /// The one address it has.
    fn address(self) -> Option<&'static str> {
        match self {
            GitHub => Some("https://github.com"),
            GitLab => Some("https://gitlab.com"),
            _ => None,
        }
    }

    fn example(self) -> &'static str {
        match self {
            Jira => "https://your-team.atlassian.net",
            GitHubEnterprise => "https://github.example.com",
            _ => "https://gitlab.example.com",
        }
    }

    /// Where a token with the right scopes is made.
    fn token_page(self, base: &str) -> String {
        let base = base.trim().trim_end_matches('/');
        match self {
            GitHub | GitHubEnterprise => format!(
                "{base}/settings/tokens/new?description=Detached&scopes=repo,workflow,read:org"
            ),
            GitLab | GitLabOwn => format!(
                "{base}/-/user_settings/personal_access_tokens?name=Detached&scopes=api,write_repository"
            ),
            Jira if base.ends_with(".atlassian.net") => {
                "https://id.atlassian.com/manage-profile/security/api-tokens".into()
            }
            Jira => format!("{base}/secure/ViewProfile.jspa"),
        }
    }
}

#[derive(Clone)]
pub(super) struct Entry {
    id: String,
    service: Service,
    label: String,
    address: String,
    /// The name for git, or the email of Jira in the cloud.
    user: String,
}

impl Entry {
    fn name(&self) -> String {
        match self.label.is_empty() {
            true => self.address.clone(),
            false => self.label.clone(),
        }
    }
}

pub(super) fn entries(data: &SettingsPage) -> Vec<Entry> {
    let forges = data.accounts.iter().map(|a| Entry {
        id: a.id.clone(),
        service: Service::of(&a.provider),
        label: a.label.clone(),
        address: a.base_url.clone(),
        user: a.username.clone(),
    });
    let jiras = jira::config_from(&data.settings).accounts.into_iter();
    let jiras = jiras.map(|a| Entry {
        id: a.id,
        service: Jira,
        label: a.label,
        address: a.base_url,
        user: a.email,
    });
    forges.chain(jiras).collect()
}

/// The accounts whose token was refused, for the menu's mark.
#[derive(Default)]
struct Refused(HashMap<ScopeId, usize>);

impl Global for Refused {}

pub(super) fn register(cx: &mut App) {
    use super::{Group, mark_page, register_page};
    register_page(cx, "accounts", "Accounts", Group::Connections, page);
    mark_page(cx, "accounts", |cx| {
        let scope = Workspace::get(cx).scope().id();
        let refused = cx.try_global::<Refused>()?.0.get(scope)?;
        (*refused > 0).then_some(WAITS)
    });
}

fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let scope = Workspace::get(cx).scope().clone();
        if let Some(settings) = Settings::entity_in(cx, scope.id()) {
            cx.observe(&settings, |page: &mut Page, _, cx| page.reload(cx))
                .detach();
        }
        let focus = cx.focus_handle();
        cx.on_focus_in(&focus, window, |page: &mut Page, _, cx| page.reload(cx))
            .detach();
        let mut page = Page {
            scope,
            focus,
            entries: None,
            fault: None,
            checks: HashMap::new(),
            form: None,
            removing: None,
            _load: Task::ready(()),
        };
        page.reload(cx);
        page
    })
    .into()
}

struct Form {
    id: Option<String>,
    service: Service,
    address: Entity<FieldState>,
    email: Entity<FieldState>,
    label: Entity<FieldState>,
    token: Entity<FieldState>,
    /// Kept while the token stays.
    user: String,
    fault: Option<SharedString>,
    busy: bool,
}

struct Page {
    scope: Scope,
    focus: FocusHandle,
    entries: Option<Vec<Entry>>,
    fault: Option<String>,
    /// Per account; none while it is checked.
    checks: HashMap<String, Option<VerifyResult>>,
    form: Option<Form>,
    removing: Option<String>,
    _load: Task<()>,
}

fn said_of(check: &VerifyResult) -> (String, Tone) {
    match check {
        VerifyResult::Ok { user } => (format!("Signed in as {user}"), Tone::Dim),
        VerifyResult::Failed {
            status: Some(401 | 403),
            ..
        } => ("The token no longer works".into(), Tone::Waits),
        VerifyResult::Failed { error, .. } if error == "no token stored" => {
            ("No token".into(), Tone::Waits)
        }
        VerifyResult::Failed { error, .. } => (format!("Could not check it: {error}"), Tone::Dim),
    }
}

impl Page {
    fn reload(&mut self, cx: &mut Context<Self>) {
        let read = self.scope.read_settings(cx, None);
        self._load = kernel::spawn_entity(cx, async move |this, cx| {
            let read = read.await;
            _ = this.update(cx, |page, cx| {
                match read {
                    Ok(data) => {
                        if let Some(e) = &data.accounts_error {
                            kernel::activity::say(e.clone(), true, cx);
                        }
                        let entries = entries(&data);
                        for e in &entries {
                            if !page.checks.contains_key(&e.id) {
                                page.check(e, cx);
                            }
                        }
                        page.checks
                            .retain(|id, _| entries.iter().any(|e| e.id == *id));
                        page.entries = Some(entries);
                        page.fault = data.accounts_error;
                        page.count(cx);
                    }
                    Err(e) => page.fault = Some(e.to_string()),
                }
                cx.notify();
            });
        });
    }

    fn check(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let id = entry.id.clone();
        self.checks.insert(id.clone(), None);
        let done = match entry.service {
            Jira => self.scope.verify_jira_account(cx, id.clone()),
            _ => self.scope.verify_account(cx, id.clone()),
        };
        kernel::spawn_entity(cx, async move |this, cx| {
            let check = done.await.unwrap_or_else(|e| VerifyResult::Failed {
                status: None,
                error: e.to_string(),
            });
            _ = this.update(cx, |page, cx| {
                page.checks.insert(id, Some(check));
                page.count(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn count(&self, cx: &mut App) {
        let waits =
            |c: &&Option<VerifyResult>| (c.as_ref()).is_some_and(|c| said_of(c).1 == Tone::Waits);
        let refused = self.checks.values().filter(waits).count();
        let of = &mut cx.default_global::<Refused>().0;
        if of.insert(self.scope.id().clone(), refused) != Some(refused) {
            cx.refresh_windows();
        }
    }

    fn open(&mut self, entry: Option<&Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let service = entry.map_or(GitHub, |e| e.service);
        let mut typed = |placeholder: &str, value: &str, masked: bool| {
            let state = cx.new(|cx| {
                FieldState::new(window, cx)
                    .masked(masked)
                    .placeholder(placeholder.to_owned())
                    .default_value(value.to_owned())
            });
            cx.subscribe_in(
                &state,
                window,
                |page, _, e: &FieldEvent, window, cx| match e {
                    FieldEvent::PressEnter { .. } => page.save(window, cx),
                    FieldEvent::Change => cx.notify(),
                    _ => {}
                },
            )
            .detach();
            state
        };
        let user = entry.map_or("", |e| e.user.as_str());
        let keep = match entry {
            Some(_) => "Empty keeps the one it has",
            None => "",
        };
        let form = Form {
            id: entry.map(|e| e.id.clone()),
            service,
            address: typed(service.example(), entry.map_or("", |e| &e.address), false),
            email: typed(
                "you@example.com",
                if service == Jira { user } else { "" },
                false,
            ),
            label: typed("Work", entry.map_or("", |e| &e.label), false),
            token: typed(keep, "", true),
            user: user.into(),
            fault: None,
            busy: false,
        };
        if entry.is_some() {
            form.token.update(cx, |f, cx| f.focus(window, cx));
        }
        self.removing = None;
        self.form = Some(form);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.form.as_mut().filter(|f| !f.busy) else {
            return;
        };
        let value = |f: &Entity<FieldState>| f.read(cx).value().trim().to_string();
        let base_url = (form.service.address()).map_or_else(|| value(&form.address), str::to_owned);
        let (email, label) = (value(&form.email), value(&form.label));
        let token = Some(value(&form.token)).filter(|t| !t.is_empty());
        let flavor = jira::flavor_of(&base_url, &email);
        let fault = if !valid_base_url(&base_url) {
            Some(HTTPS)
        } else if token.is_none() && form.id.is_none() {
            Some("It needs a token")
        } else if form.service == Jira && flavor == JiraFlavor::Cloud && email.is_empty() {
            Some("Jira in the cloud needs the email of the account")
        } else {
            None
        };
        form.fault = fault.map(Into::into);
        if fault.is_some() {
            return cx.notify();
        }
        form.busy = true;
        let id = form.id.clone();
        let saved: Task<detached_core::error::Result<String>> = match form.service.provider() {
            Some(provider) => {
                let input = AccountInput {
                    id,
                    provider,
                    base_url,
                    username: form.user.clone(),
                    label,
                    token,
                };
                let saved = (self.scope).edit_settings(cx, SettingsEdit::SaveAccount(input));
                cx.background_spawn(async move {
                    saved.await.map(|a| a.map(|a| a.id).unwrap_or_default())
                })
            }
            None => {
                let input = JiraAccountInput {
                    id,
                    flavor,
                    base_url,
                    email,
                    label,
                    token,
                };
                let saved = self.scope.save_jira_account(cx, input);
                cx.background_spawn(async move { saved.await.map(|a| a.id) })
            }
        };
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let saved = saved.await;
            _ = this.update_in(cx, |page, window, cx| match saved {
                Ok(id) => {
                    page.checks.remove(&id);
                    page.close(window, cx);
                    page.reload(cx);
                }
                Err(e) => {
                    if let Some(form) = &mut page.form {
                        (form.busy, form.fault) = (false, Some(e.to_string().into()));
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn remove(&mut self, entry: &Entry, cx: &mut Context<Self>) {
        let id = entry.id.clone();
        let done = match entry.service {
            Jira => self.scope.edit_jira(cx, JiraEdit::RemoveAccount(id)),
            _ => {
                let done = (self.scope).edit_settings(cx, SettingsEdit::RemoveAccount(id));
                cx.background_spawn(async move { done.await.map(drop) })
            }
        };
        self.removing = None;
        kernel::spawn_entity(cx, async move |this, cx| {
            let done = done.await;
            _ = this.update(cx, |page, cx| {
                if let Err(e) = done {
                    page.fault = Some(e.to_string());
                }
                page.reload(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn row(&self, n: usize, entry: &Entry, cx: &Context<Self>) -> Setting {
        let check = self.checks.get(&entry.id).and_then(Option::as_ref);
        let (line, tone) = check.map_or(("Checking…".into(), Tone::Dim), said_of);
        let act = |id: &'static str, label: &'static str| {
            let entry = entry.clone();
            button(id, label).on_click(cx.listener(move |page, _, window, cx| match id {
                "edit" | "newToken" => page.open(Some(&entry), window, cx),
                "verify" => {
                    page.check(&entry, cx);
                    cx.notify();
                }
                "confirm" => page.remove(&entry, cx),
                _ => {
                    page.removing = (id == "remove").then(|| entry.id.clone());
                    cx.notify();
                }
            }))
        };
        let row = setting(("accounts.row", n), entry.name())
            .says("state", format!("{} · {line}", entry.service.name()))
            .tone(tone);
        if self.removing.as_ref() == Some(&entry.id) {
            return row
                .control(act("cancel", "Keep it"))
                .control(act("confirm", "Remove").bad());
        }
        let again = matches!(check, Some(VerifyResult::Failed { .. })) && tone == Tone::Dim;
        row.when(tone == Tone::Waits, |row| {
            row.control(act("newToken", "New token").main())
        })
        .when(again, |row| row.control(act("verify", "Check again")))
        .control(act("edit", "Edit").quiet())
        .control(act("remove", "Remove").quiet())
    }

    fn form(&self, form: &Form, cx: &Context<Self>) -> impl IntoElement + use<> {
        let wide = |f: Field<_>| div().w(width::letters(40)).child(f);
        let line = |id: &'static str, name: &'static str, state: &Entity<FieldState>| {
            setting(format!("{id}.row"), name).control(wide(field(id, state, name)))
        };
        let services = select("accounts.service", "Service", SERVICES.map(Service::name))
            .picked(SERVICES.iter().position(|s| *s == form.service))
            .disabled(form.id.is_some())
            .on_pick(cx.processor(|page, n: usize, window, cx| {
                if let Some(form) = &mut page.form {
                    form.service = SERVICES[n];
                    form.fault = None;
                    let example = form.service.example();
                    form.address
                        .update(cx, |f, cx| f.set_placeholder(example, window, cx));
                }
                cx.notify();
            }));
        let own = form.service.address().is_none();
        let typed = form.address.read(cx).value();
        let base = form.service.address().unwrap_or(&typed);
        let (service, page) = (form.service, form.service.token_page(base));
        let get = button("accounts.getToken", "Get a token")
            .opens()
            .disabled(!valid_base_url(base))
            .on_click(move |_, _, cx| crate::util::open_link(&page, cx));
        let token = setting("accounts.token.row", "Token")
            .about(match service {
                Jira => "An API token of the cloud, or a personal one of a server",
                _ => "Its page opens with what Detached needs already ticked",
            })
            .control(get)
            .control(wide(field("accounts.token", &form.token, "Token")));
        let buttons = row()
            .py(space::SM)
            .justify_end()
            .child(
                button("accounts.cancel", "Cancel")
                    .quiet()
                    .on_click(cx.listener(|page, _, window, cx| page.close(window, cx))),
            )
            .child(
                button(
                    "accounts.save",
                    if form.busy { "Checking…" } else { "Connect" },
                )
                .main()
                .busy(form.busy)
                .on_click(cx.listener(|page, _, window, cx| page.save(window, cx))),
            );
        let fault = form.fault.clone();
        let group = settings()
            .title(if form.id.is_some() {
                "Edit the account"
            } else {
                "New account"
            })
            .child(setting("accounts.service.row", "Service").control(services))
            .when(own, |g| {
                g.child(line("accounts.address", "Address", &form.address))
            })
            .when(service == Jira, |g| {
                let email = line("accounts.email", "Email", &form.email);
                g.child(email.about("Only for Jira in the cloud"))
            })
            .child(token)
            .child(line("accounts.label", "Name", &form.label).about("How it is shown here"))
            .children(fault.map(|f| said("accounts.fault", f, Tone::Bad)))
            .child(buttons);
        div().id("accounts.form").child(group)
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = self.entries.as_deref().unwrap_or_default();
        let add: Button = button("accounts.add", "Add account")
            .disabled(self.form.is_some())
            .on_click(cx.listener(|page, _, window, cx| page.open(None, window, cx)));
        let host = match &self.scope.id().machine {
            Machine::Host(host) => Some(said(
                "accounts.host",
                format!("On {}", crate::remote::host_name(host, cx)),
                Tone::Dim,
            )),
            Machine::Local => None,
        };
        let rows = entries.iter().enumerate();
        let rows: Vec<_> = rows.map(|(n, e)| self.row(n, e, cx)).collect();
        let none = self.entries.is_some() && rows.is_empty() && self.form.is_none();
        settings_page("settings.accounts", "Accounts", [add])
            .track_focus(&self.focus)
            .relative()
            .child(ui::anchor("settings.accounts"))
            .children(host)
            .children((self.fault.clone()).map(|e| said("accounts.error", e, Tone::Bad)))
            .children(self.form.as_ref().map(|f| self.form(f, cx)))
            .when(none, |page| {
                page.child(empty(
                    "GitHub, GitLab or Jira: Detached reads merge requests and issues with it, and \
                     git takes its token over https",
                ))
            })
            .child(settings().children(rows))
    }
}
