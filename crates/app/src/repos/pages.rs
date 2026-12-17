use std::collections::HashMap;
use std::iter::once;

use detached_core::git::pull::auto_fetch_seconds;
use detached_core::jira::{self, JiraAccount, JiraAccountInput, JiraFlavor};
use detached_core::types::{Account, AccountInput, HostAccount, Provider, VerifyResult};
use gpui_kit::base::{ObservedElement, TestSupportExt, TestTextExt};
use gpui_kit::component::IndexPath;
use gpui_kit::component::input::{Enter, InputState};
use gpui_kit::component::select::{SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, FontWeight,
    Global, InteractiveElement, IntoElement, ParentElement, Render, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Subscription, Task, WeakEntity, Window, WindowId, div,
    prelude::FluentBuilder, px,
};

use super::{say, workspace_then};
use crate::settings::{Group, register_page};
use kernel::calls::{JiraEdit, Machine, Scope, ScopeId, SettingsEdit, SettingsPage, WorkspaceEdit};
use kernel::settings::Settings as Snapshot;
use kernel::workspace::Workspace;
use ui::page::{
    Opt, Pick, Tone, button, card, danger, error, item, item_actions, labeled, layout, path,
    primary, select, tag,
};
use ui::{self, Icon, radius, text, theme, theme::mono};

#[derive(Clone, Copy)]
enum Kind {
    Accounts,
    Repository,
    Git,
}

pub(super) fn register(cx: &mut App) {
    register_page(cx, "accounts", "Accounts", Group::App, |w, cx| {
        page(Kind::Accounts, w, cx)
    });
    register_page(cx, "repository", "Repository", Group::Repo, |w, cx| {
        page(Kind::Repository, w, cx)
    });
    register_page(cx, "git", "Git", Group::App, |w, cx| page(Kind::Git, w, cx));
}

#[derive(Default)]
struct Open(HashMap<(WindowId, ScopeId, Option<String>), WeakEntity<Model>>);

impl Global for Open {}

fn page(kind: Kind, window: &mut Window, cx: &mut App) -> AnyView {
    let workspace = Workspace::get(cx);
    let id = (
        window.window_handle().window_id(),
        workspace.scope().id().clone(),
        crate::settings::target_repo(cx),
    );
    cx.default_global::<Open>()
        .0
        .retain(|_, model| model.upgrade().is_some());
    let model = match cx
        .default_global::<Open>()
        .0
        .get(&id)
        .and_then(WeakEntity::upgrade)
        .filter(|m| m.read(cx).repo == id.2)
    {
        Some(m) => m,
        None => {
            let m = cx.new(|cx| Model::new(window, cx));
            cx.global_mut::<Open>().0.insert(id, m.downgrade());
            m
        }
    };
    cx.new(|cx| Page {
        kind,
        _model: cx.observe(&model, |_, _, cx| cx.notify()),
        _repo: matches!(kind, Kind::Repository).then(|| {
            let model = model.clone();
            crate::settings::observe_repo_in(window, cx, move |_, window, cx| {
                model.update(cx, |m, cx| m.follow_repo(window, cx));
            })
        }),
        model,
    })
    .into()
}

struct Page {
    kind: Kind,
    model: Entity<Model>,
    _model: Subscription,
    _repo: Option<Subscription>,
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        self.model.update(cx, |m, cx| {
            let mut page = div().track_focus(&m.focus).flex().flex_col();
            if let Machine::Host(host) = &m.scope.id().machine {
                page = page.child(div().pb(ui::space::SM).child(tag(
                    "settings.repos.host",
                    host.clone(),
                    cx,
                )));
            }
            match kind {
                Kind::Accounts => page.child(m.accounts_view(cx)),
                Kind::Repository => {
                    let repo = m.repo.clone();
                    let mrs = repo.clone().filter(|_| m.data.forge.is_some());
                    let title = match &repo {
                        Some(r) => format!(
                            "Repository · {}",
                            Workspace::get(cx).name_of_in(m.scope.id(), r)
                        ),
                        None => "Repository".into(),
                    };
                    let about = "The accounts and remote this repository uses, and the \
                                 repositories taken off the sidebar.";
                    page.child(
                        layout("settings.repository", &title, about, None, cx)
                            .aria_label(title)
                            .child(m.knowledge_view(repo.as_deref(), cx))
                            .children(repo.map(|r| m.repo_view(&r, cx)))
                            .children(mrs.map(|r| m.mrs_view(&r, cx)))
                            .child(m.removed_view(cx)),
                    )
                }
                Kind::Git => page.child(m.git_view(cx)),
            }
        })
    }
}

const PROVIDERS: [Provider; 4] = [
    Provider::Github,
    Provider::GithubEnterprise,
    Provider::Gitlab,
    Provider::GitlabSelfHosted,
];

/// The provider's name and its fixed base URL, empty when it has none.
fn provider(p: &Provider) -> (&'static str, &'static str) {
    match p {
        Provider::Github => ("GitHub", "https://github.com"),
        Provider::GithubEnterprise => ("GitHub Enterprise", ""),
        Provider::Gitlab => ("GitLab.com", "https://gitlab.com"),
        Provider::GitlabSelfHosted => ("GitLab self-hosted", ""),
    }
}

/// The username's placeholder.
fn login(p: &Provider) -> &'static str {
    match p {
        Provider::Github | Provider::GithubEnterprise => "Your login",
        _ => "oauth2",
    }
}

fn name(a: &Account) -> String {
    match a.label.is_empty() {
        true => a.username.clone(),
        false => a.label.clone(),
    }
}

/// The selects of the repo sections, made anew from each reload.
#[derive(Default)]
struct Picks {
    hosts: Vec<Pick>,
    /// The remote's, then one per forge host.
    forge: Option<(Pick, Vec<Pick>)>,
    _subs: Vec<Subscription>,
}

impl Picks {
    fn all(&self) -> impl Iterator<Item = &Pick> {
        let forge = self
            .forge
            .iter()
            .flat_map(|(r, hosts)| once(r).chain(hosts));
        self.hosts.iter().chain(forge)
    }
}

fn picks(d: &SettingsPage, repo: &str, window: &mut Window, cx: &mut Context<Model>) -> Picks {
    let mut subs = vec![];
    let opt = |v: &str, title: String| Opt(v.to_string(), title.into());
    let hosts = d.hosts.iter().map(|h| {
        let first = match h.ambiguous {
            true => "Choose an account",
            false => "Automatic",
        };
        let fits = d.accounts.iter().filter(|a| a.base_url.contains(&h.host));
        let opts = once(opt("", first.into()))
            .chain(fits.map(|a| opt(&a.id, name(a))))
            .collect();
        let r = repo.to_string();
        let value = h.account_id.as_deref().unwrap_or_default();
        let set = move |account| SettingsEdit::RepoAccount {
            repo: r.clone(),
            account,
        };
        pick(opts, value, set, &mut subs, window, cx)
    });
    let hosts = hosts.collect();
    let forge = d.forge.as_ref().filter(|f| !f.hosts.is_empty()).map(|f| {
        let first = f
            .mr_remote
            .as_ref()
            .map_or("Choose a remote".into(), |r| format!("Automatic ({r})"));
        let remotes = f.hosts.iter().flat_map(|h| &h.remotes);
        let opts = once(opt("", first))
            .chain(remotes.map(|r| opt(r, r.clone())))
            .collect();
        let value = d.settings.mr_remotes.get(repo).map_or("", String::as_str);
        let r = repo.to_string();
        let set = move |remote| SettingsEdit::MrRemote {
            repo: r.clone(),
            remote,
        };
        let remote = pick(opts, value, set, &mut subs, window, cx);
        let chosen = d.settings.forge_accounts.get(repo);
        let hosts = f.hosts.iter().map(|h| {
            let auto = d
                .accounts
                .iter()
                .find(|a| h.account_id.as_ref() == Some(&a.id));
            let first = match auto {
                _ if h.ambiguous => "Choose an account".into(),
                Some(a) => format!("Automatic ({})", name(a)),
                None => "No account fits".into(),
            };
            let all = d.accounts.iter().map(|a| opt(&a.id, name(a)));
            let opts = once(opt("", first)).chain(all).collect();
            let value = chosen
                .and_then(|c| c.get(&h.host))
                .map_or("", String::as_str);
            let (r, host) = (repo.to_string(), h.host.clone());
            let set = move |account| SettingsEdit::ForgeAccount {
                repo: r.clone(),
                host: host.clone(),
                account,
            };
            pick(opts, value, set, &mut subs, window, cx)
        });
        (remote, hosts.collect())
    });
    Picks {
        hosts,
        forge,
        _subs: subs,
    }
}

/// A select over `opts` at `value`; picking an option saves it through `set` (None for the empty
/// one) and reloads.
fn pick(
    opts: Vec<Opt<String>>,
    value: &str,
    edit: impl Fn(Option<String>) -> SettingsEdit + 'static,
    subs: &mut Vec<Subscription>,
    window: &mut Window,
    cx: &mut Context<Model>,
) -> Pick {
    let ix = opts.iter().position(|o| o.0 == value).map(IndexPath::new);
    let pick = cx.new(|cx| SelectState::new(opts, ix, window, cx));
    subs.push(cx.subscribe_in(
        &pick,
        window,
        move |this, _, e: &SelectEvent<Vec<Opt<String>>>, window, cx| {
            if let SelectEvent::Confirm(Some(v)) = e {
                let value = Some(v.clone()).filter(|v| !v.is_empty());
                this.write(edit(value), false, |_, _, _, _| {}, window, cx);
            }
        },
    ));
    pick
}

struct Form {
    id: Option<String>,
    provider: Pick<Provider>,
    base: Entity<InputState>,
    user: Entity<InputState>,
    label: Entity<InputState>,
    token: Entity<InputState>,
    _provider: Subscription,
}

fn field(
    value: String,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    })
}

impl Form {
    /// Edits `a`, or a new GitHub account.
    fn new(a: Option<&Account>, window: &mut Window, cx: &mut Context<Model>) -> Form {
        let p = a.map_or(Provider::Github, |a| a.provider.clone());
        let text = |f: fn(&Account) -> &String| a.map(f).cloned().unwrap_or_default();
        let base = a.map_or(provider(&p).1.into(), |a| a.base_url.clone());
        let keep = match a {
            Some(_) => "Leave empty to keep the stored token",
            None => "Personal access token",
        };
        let opts = PROVIDERS.map(|p| Opt(p.clone(), provider(&p).0.into()));
        let ix = PROVIDERS.iter().position(|q| *q == p).map(IndexPath::new);
        let select = cx.new(|cx| SelectState::new(opts.to_vec(), ix, window, cx));
        let _provider = cx.subscribe_in(
            &select,
            window,
            |this: &mut Model, _, e: &SelectEvent<Vec<Opt<Provider>>>, window, cx| {
                let (SelectEvent::Confirm(Some(p)), Some(f)) = (e, &this.form) else {
                    return;
                };
                this.required[0] = None;
                f.base
                    .update(cx, |s, cx| s.set_value(provider(p).1, window, cx));
                f.user
                    .update(cx, |s, cx| s.set_placeholder(login(p), window, cx));
                cx.notify();
            },
        );
        Form {
            id: a.map(|a| a.id.clone()),
            provider: select,
            base: field(base, "https://git.example.com/gitlab", window, cx),
            user: field(text(|a| &a.username), login(&p), window, cx),
            label: field(text(|a| &a.label), "Work GitLab", window, cx),
            token: cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(keep)),
            _provider,
        }
    }
}

struct JiraForm {
    id: Option<String>,
    flavor: Pick<JiraFlavor>,
    base: Entity<InputState>,
    email: Entity<InputState>,
    label: Entity<InputState>,
    token: Entity<InputState>,
    _flavor: Subscription,
}

const JIRA_FLAVORS: [JiraFlavor; 2] = [JiraFlavor::Cloud, JiraFlavor::DataCenter];

fn jira_flavor_name(f: JiraFlavor) -> &'static str {
    match f {
        JiraFlavor::Cloud => "Jira Cloud",
        JiraFlavor::DataCenter => "Jira Data Center",
    }
}

fn jira_base_placeholder(f: JiraFlavor) -> &'static str {
    match f {
        JiraFlavor::Cloud => "https://your-org.atlassian.net",
        JiraFlavor::DataCenter => "https://jira.example.com",
    }
}

fn jira_token_placeholder(f: JiraFlavor, editing: bool) -> &'static str {
    if editing {
        "Leave empty to keep the stored token"
    } else {
        match f {
            JiraFlavor::Cloud => "API token",
            JiraFlavor::DataCenter => "Personal access token",
        }
    }
}

impl JiraForm {
    fn new(a: Option<&JiraAccount>, window: &mut Window, cx: &mut Context<Model>) -> Self {
        let flavor = a.map_or(JiraFlavor::Cloud, |a| a.flavor);
        let editing = a.is_some();
        let opts = JIRA_FLAVORS.map(|f| Opt(f, jira_flavor_name(f).into()));
        let ix = JIRA_FLAVORS
            .iter()
            .position(|&q| q == flavor)
            .map(IndexPath::new);
        let select = cx.new(|cx| SelectState::new(opts.to_vec(), ix, window, cx));
        let _flavor = cx.subscribe_in(
            &select,
            window,
            move |this: &mut Model, _, e: &SelectEvent<Vec<Opt<JiraFlavor>>>, window, cx| {
                let (SelectEvent::Confirm(Some(f)), Some(form)) = (e, &this.jira_form) else {
                    return;
                };
                this.jira_required = [None; 2];
                form.base.update(cx, |s, cx| {
                    s.set_placeholder(jira_base_placeholder(*f), window, cx)
                });
                form.token.update(cx, |s, cx| {
                    s.set_placeholder(jira_token_placeholder(*f, editing), window, cx)
                });
                cx.notify();
            },
        );
        JiraForm {
            id: a.map(|a| a.id.clone()),
            flavor: select,
            base: field(
                a.map(|a| a.base_url.clone()).unwrap_or_default(),
                jira_base_placeholder(flavor),
                window,
                cx,
            ),
            email: field(
                a.map(|a| a.email.clone()).unwrap_or_default(),
                "you@example.com",
                window,
                cx,
            ),
            label: field(
                a.map(|a| a.label.clone()).unwrap_or_default(),
                "Work Jira",
                window,
                cx,
            ),
            token: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(jira_token_placeholder(flavor, editing))
            }),
            _flavor,
        }
    }
}

struct Model {
    scope: Scope,
    repo: Option<String>,
    /// The shown page's, where focus goes back to.
    focus: FocusHandle,
    /// The Accounts page's: focus coming into it reloads.
    accounts: FocusHandle,
    data: SettingsPage,
    _load: Task<()>,
    writing: bool,
    picks: Picks,
    git: Entity<InputState>,
    auto_fetch: Entity<InputState>,
    /// Per account; None while checking.
    checks: HashMap<String, Option<VerifyResult>>,
    removing: Option<String>,
    /// The Accounts section's write error and the two required fields.
    error: Option<String>,
    required: [Option<&'static str>; 2],
    jira_checks: HashMap<String, Option<VerifyResult>>,
    jira_removing: Option<String>,
    jira_error: Option<String>,
    jira_required: [Option<&'static str>; 2],
    jira_form: Option<JiraForm>,
    git_errors: [Option<String>; 2],
    form: Option<Form>,
    _focus_in: Subscription,
    _settings: Option<Subscription>,
}

impl Model {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (focus, accounts) = (cx.focus_handle(), cx.focus_handle());
        let git = "git binary (empty: from your shell PATH)";
        let scope = Workspace::get(cx).scope().clone();
        let _settings = Snapshot::entity_in(cx, scope.id()).map(|settings| {
            cx.observe_in(&settings, window, |this, _, window, cx| {
                this.reload(window, cx);
            })
        });
        let mut this = Model {
            scope,
            repo: crate::settings::target_repo(cx),
            _focus_in: cx.on_focus_in(&accounts, window, Self::reload),
            _settings,
            focus,
            accounts,
            data: SettingsPage::default(),
            _load: Task::ready(()),
            writing: false,
            picks: Picks::default(),
            git: field(String::new(), git, window, cx),
            auto_fetch: field(String::new(), "Seconds", window, cx),
            checks: HashMap::new(),
            removing: None,
            error: None,
            required: [None; 2],
            jira_checks: HashMap::new(),
            jira_removing: None,
            jira_error: None,
            jira_required: [None; 2],
            jira_form: None,
            git_errors: [None, None],
            form: None,
        };
        this.reload(window, cx);
        this
    }

    fn write(
        &mut self,
        edit: SettingsEdit,
        inline: bool,
        then: impl FnOnce(&mut Self, Option<Account>, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.writing {
            return;
        }
        self.writing = true;
        let git_field = match &edit {
            SettingsEdit::GitPath(_) => Some(0),
            SettingsEdit::AutoFetchSeconds(_) => Some(1),
            _ => None,
        };
        if let Some(field) = git_field {
            self.git_errors[field] = None;
        }
        if inline {
            self.error = None;
        }
        let done = self.scope.edit_settings(cx, edit);
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match done {
                    Ok(saved) => {
                        then(this, saved, window, cx);
                        this.reload(window, cx);
                    }
                    Err(e) if let Some(field) = git_field => {
                        this.git_errors[field] = Some(e.to_string());
                    }
                    Err(e) if inline => this.error = Some(e.to_string()),
                    Err(e) => {
                        this.update_picks(window, cx);
                        say(e.to_string(), true, cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn follow_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if Workspace::get(cx).scope().id() != self.scope.id() {
            return;
        }
        let repo = crate::settings::target_repo(cx);
        if self.repo != repo {
            let win = window.window_handle().window_id();
            let scope = self.scope.id().clone();
            let old = (win, scope.clone(), self.repo.clone());
            let new = (win, scope, repo.clone());
            let weak = cx.weak_entity();
            let open = &mut cx.default_global::<Open>().0;
            if open
                .get(&old)
                .is_some_and(|w| w.entity_id() == weak.entity_id())
            {
                open.remove(&old);
            }
            open.insert(new, weak);
            self.repo = repo;
            self.picks = Picks::default();
            self.data.hosts.clear();
            self.data.forge = None;
            self.reload(window, cx);
            cx.notify();
        }
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let done = self.scope.read_settings(cx, self.repo.clone());
        self._load = cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(data) => {
                        if let Some(error) =
                            data.accounts_error.as_ref().or(data.repo_error.as_ref())
                        {
                            say(error.clone(), true, cx);
                        }
                        this.apply(data, window, cx);
                    }
                    Err(error) => say(error.to_string(), true, cx),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn apply(&mut self, data: SettingsPage, window: &mut Window, cx: &mut Context<Self>) {
        if self.data.env.is_none() || data.settings.git_path != self.data.settings.git_path {
            let git = data.settings.git_path.clone().unwrap_or_default();
            self.git.update(cx, |s, cx| s.set_value(git, window, cx));
        }
        let seconds = auto_fetch_seconds(&data.settings);
        if self.data.env.is_none() || seconds != auto_fetch_seconds(&self.data.settings) {
            self.auto_fetch
                .update(cx, |s, cx| s.set_value(seconds.to_string(), window, cx));
        }
        self.data = data;
        self.update_picks(window, cx);
    }

    fn update_picks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was = self
            .picks
            .all()
            .position(|p| p.focus_handle(cx).contains_focused(window, cx));
        self.picks = match &self.repo {
            Some(r) => picks(&self.data, r, window, cx),
            None => Picks::default(),
        };
        if let Some(i) = was {
            let focus = self
                .picks
                .all()
                .nth(i)
                .map_or(self.focus.clone(), |p| p.focus_handle(cx));
            window.focus(&focus, cx);
        }
    }

    fn check(&mut self, id: String, cx: &mut Context<Self>) {
        self.checks.insert(id.clone(), None);
        let done = self.scope.verify_account(cx, id.clone());
        cx.spawn(async move |this, cx| {
            let r = done.await.unwrap_or_else(|e| VerifyResult::Failed {
                status: None,
                error: e.to_string(),
            });
            this.update(cx, |this, cx| {
                this.checks.insert(id, Some(r));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn edit(&mut self, a: Option<&Account>, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.removing = None;
        self.required = [None; 2];
        self.form = Some(Form::new(a, window, cx));
        cx.notify();
    }

    fn close_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.form = None;
        self.required = [None; 2];
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        if self.writing {
            return;
        }
        let value = |i: &Entity<InputState>| i.read(cx).value().to_string();
        let base = value(&f.base);
        let user = value(&f.user);
        self.required = [
            if base.trim().is_empty() {
                Some("Enter a base URL.")
            } else if !detached_core::accounts::valid_base_url(&base) {
                Some("Enter a base URL starting with https://.")
            } else {
                None
            },
            user.trim().is_empty().then_some("Enter a username."),
        ];
        if let Some(index) = self.required.iter().position(Option::is_some) {
            [&f.base, &f.user][index].update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        let token = Some(value(&f.token).trim().to_string()).filter(|t| !t.is_empty());
        let check = token.is_some();
        let input = AccountInput {
            id: f.id.clone(),
            provider: f
                .provider
                .read(cx)
                .selected_value()
                .cloned()
                .unwrap_or(Provider::Github),
            base_url: base,
            username: user,
            label: value(&f.label),
            token,
        };
        self.write(
            SettingsEdit::SaveAccount(input),
            true,
            move |this, saved, window, cx| {
                if let Some(saved) = saved {
                    this.close_form(window, cx);
                    this.checks.remove(&saved.id);
                    if check {
                        this.check(saved.id, cx);
                    }
                }
            },
            window,
            cx,
        );
    }

    fn remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.write(
            SettingsEdit::RemoveAccount(id.clone()),
            true,
            move |this, _, _, _| {
                this.removing = None;
                this.checks.remove(&id);
            },
            window,
            cx,
        );
    }

    fn jira_check(&mut self, id: String, cx: &mut Context<Self>) {
        self.jira_checks.insert(id.clone(), None);
        let done = self.scope.verify_jira_account(cx, id.clone());
        cx.spawn(async move |this, cx| {
            let r = done.await.unwrap_or_else(|e| VerifyResult::Failed {
                status: None,
                error: e.to_string(),
            });
            this.update(cx, |this, cx| {
                this.jira_checks.insert(id, Some(r));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn jira_edit(&mut self, a: Option<&JiraAccount>, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.jira_removing = None;
        self.jira_required = [None; 2];
        self.jira_error = None;
        self.jira_form = Some(JiraForm::new(a, window, cx));
        cx.notify();
    }

    fn close_jira_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.jira_form = None;
        self.jira_required = [None; 2];
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn jira_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.jira_form else { return };
        if self.writing {
            return;
        }
        let value = |i: &Entity<InputState>| i.read(cx).value().to_string();
        let flavor = f
            .flavor
            .read(cx)
            .selected_value()
            .copied()
            .unwrap_or(JiraFlavor::Cloud);
        let base = value(&f.base);
        let email = value(&f.email);
        self.jira_required = [
            if base.trim().is_empty() {
                Some("Enter a base URL.")
            } else if !detached_core::accounts::valid_base_url(&base) {
                Some("Enter a base URL starting with https://.")
            } else {
                None
            },
            (flavor == JiraFlavor::Cloud && email.trim().is_empty())
                .then_some("Enter an email address for Jira Cloud."),
        ];
        if let Some(index) = self.jira_required.iter().position(Option::is_some) {
            [&f.base, &f.email][index].update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
            return;
        }
        let token = Some(value(&f.token).trim().to_string()).filter(|t| !t.is_empty());
        let check = token.is_some();
        let input = JiraAccountInput {
            id: f.id.clone(),
            flavor,
            base_url: base,
            email: if flavor == JiraFlavor::Cloud {
                email
            } else {
                String::new()
            },
            label: value(&f.label),
            token,
        };
        self.writing = true;
        self.jira_error = None;
        let done = self.scope.save_jira_account(cx, input);
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match done {
                    Ok(saved) => {
                        this.close_jira_form(window, cx);
                        this.jira_checks.remove(&saved.id);
                        if check {
                            this.jira_check(saved.id, cx);
                        }
                        this.reload(window, cx);
                    }
                    Err(e) => this.jira_error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn jira_remove(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing {
            return;
        }
        self.writing = true;
        self.jira_error = None;
        let done = self
            .scope
            .edit_jira(cx, JiraEdit::RemoveAccount(id.clone()));
        cx.spawn_in(window, async move |this, cx| {
            let done = done.await;
            this.update_in(cx, |this, window, cx| {
                this.writing = false;
                match done {
                    Ok(()) => {
                        this.jira_removing = None;
                        this.jira_checks.remove(&id);
                        this.reload(window, cx);
                    }
                    Err(e) => this.jira_error = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn accounts_view(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let editing = self.form.is_some();
        let rows = self.data.accounts.iter().enumerate().map(|(i, a)| {
            let check = self.checks.get(&a.id);
            let state = match check {
                Some(None) => Some(("Checking…".to_string(), "Checking…", Tone::Muted)),
                Some(Some(VerifyResult::Ok { user })) => {
                    Some((format!("Token ok: {user}"), "Token ok", Tone::Good))
                }
                Some(Some(VerifyResult::Failed { status, error })) => {
                    let status = status.map_or(String::new(), |s| format!(" ({s})"));
                    Some((
                        format!("Check failed{status}: {error}"),
                        "Check failed",
                        Tone::Bad,
                    ))
                }
                None => None,
            };
            let title = match a.label.is_empty() {
                true => a.base_url.clone(),
                false => a.label.clone(),
            };
            let about = format!(
                "{} · {} · {}",
                provider(&a.provider).0,
                a.base_url,
                a.username
            );
            let (id, edit, rm) = (a.id.clone(), a.clone(), a.id.clone());
            let label = div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(title.clone());
            let head = item(label, Some(about.clone().into()), cx).children(state.map(
                |(full, word, tone)| {
                    let tip = SharedString::from(full.clone());
                    ui::page::state(word, tone, cx)
                        .id("state")
                        .test_support()
                        .aria_label(full)
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                },
            ));
            let verify = button(
                "verify",
                "Check token",
                check != Some(&None),
                cx,
                move |this, _, cx| this.check(id.clone(), cx),
            )
            .into_any_element();
            let edit_btn = button(
                "edit",
                "Edit",
                !editing && !self.writing,
                cx,
                move |this, window, cx| this.edit(Some(&edit), window, cx),
            )
            .into_any_element();
            let row = if self.removing.as_ref() == Some(&a.id) {
                item_actions(
                    item_actions(head, [verify, edit_btn]),
                    [
                        button("cancel", "Cancel", true, cx, |this, _, cx| {
                            this.removing = None;
                            cx.notify();
                        })
                        .into_any_element(),
                        danger("confirm", "Remove", cx, move |this, window, cx| {
                            this.remove(rm.clone(), window, cx)
                        })
                        .into_any_element(),
                    ],
                )
            } else {
                item_actions(
                    head,
                    [
                        verify,
                        edit_btn,
                        button("remove", "Remove", true, cx, move |this, _, cx| {
                            this.removing = Some(rm.clone());
                            cx.notify();
                        })
                        .into_any_element(),
                    ],
                )
            };
            row.id(("accounts.row", i))
                .test_support()
                .aria_label(title)
                .aria_description(about)
        });
        let rows: Vec<_> = rows.collect();
        let empty = "No accounts. Add one to fetch and pull over https with a token.";
        let add = button(
            "accounts.add",
            "Add account",
            !editing && !self.writing,
            cx,
            |this, window, cx| this.edit(None, window, cx),
        );
        let about = "Tokens for fetching and pulling over https, and for merge requests.";
        layout(
            "settings.accounts",
            "Accounts",
            about,
            Some(add.into_any_element()),
            cx,
        )
        .track_focus(&self.accounts)
        .when(!rows.is_empty(), |d| d.child(card(None, None, rows, cx)))
        .when(self.data.accounts.is_empty() && !editing, |d| {
            d.child(labeled("accounts.empty", empty).text_color(t.muted))
        })
        .children(
            self.form
                .as_ref()
                .map(|f| form_view(f, self.required, !self.writing, cx)),
        )
        .children(
            self.error
                .as_ref()
                .or(self.data.accounts_error.as_ref())
                .map(|e| error("accounts.error", e.clone(), cx)),
        )
        .child(self.jira_accounts_view(cx))
    }

    fn jira_accounts_view(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let editing = self.jira_form.is_some();
        let accounts = jira::config_from(&self.data.settings).accounts;
        let rows: Vec<_> = accounts
            .iter()
            .enumerate()
            .map(|(i, a)| {
                let check = self.jira_checks.get(&a.id);
                let state = match check {
                    Some(None) => Some(("Checking…".to_string(), "Checking…", Tone::Muted)),
                    Some(Some(VerifyResult::Ok { user })) => {
                        Some((format!("Token ok: {user}"), "Token ok", Tone::Good))
                    }
                    Some(Some(VerifyResult::Failed { status, error })) => {
                        let status = status.map_or(String::new(), |s| format!(" ({s})"));
                        Some((
                            format!("Check failed{status}: {error}"),
                            "Check failed",
                            Tone::Bad,
                        ))
                    }
                    None => None,
                };
                let title = if a.label.is_empty() {
                    a.base_url.clone()
                } else {
                    a.label.clone()
                };
                let about = if a.email.is_empty() {
                    format!("{} · {}", jira_flavor_name(a.flavor), a.base_url)
                } else {
                    format!(
                        "{} · {} · {}",
                        jira_flavor_name(a.flavor),
                        a.base_url,
                        a.email
                    )
                };
                let (id, edit, rm) = (a.id.clone(), a.clone(), a.id.clone());
                let label = div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(title.clone());
                let head = item(label, Some(about.clone().into()), cx).children(state.map(
                    |(full, word, tone)| {
                        let tip = SharedString::from(full.clone());
                        ui::page::state(word, tone, cx)
                            .id("state")
                            .test_support()
                            .aria_label(full)
                            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    },
                ));
                let verify = button(
                    "verify",
                    "Check token",
                    check != Some(&None),
                    cx,
                    move |this, _, cx| this.jira_check(id.clone(), cx),
                )
                .into_any_element();
                let edit_btn = button(
                    "edit",
                    "Edit",
                    !editing && !self.writing,
                    cx,
                    move |this, window, cx| this.jira_edit(Some(&edit), window, cx),
                )
                .into_any_element();
                let row = if self.jira_removing.as_ref() == Some(&a.id) {
                    item_actions(
                        item_actions(head, [verify, edit_btn]),
                        [
                            button("cancel", "Cancel", true, cx, |this, _, cx| {
                                this.jira_removing = None;
                                cx.notify();
                            })
                            .into_any_element(),
                            danger("confirm", "Remove", cx, move |this, window, cx| {
                                this.jira_remove(rm.clone(), window, cx)
                            })
                            .into_any_element(),
                        ],
                    )
                } else {
                    item_actions(
                        head,
                        [
                            verify,
                            edit_btn,
                            button("remove", "Remove", true, cx, move |this, _, cx| {
                                this.jira_removing = Some(rm.clone());
                                cx.notify();
                            })
                            .into_any_element(),
                        ],
                    )
                };
                row.id(("jira.accounts.row", i))
                    .test_support()
                    .aria_label(title)
                    .aria_description(about)
            })
            .collect();
        let add = button(
            "jira.accounts.add",
            "Add Jira account",
            !editing && !self.writing,
            cx,
            |this, window, cx| this.jira_edit(None, window, cx),
        );
        div()
            .id("settings.jira")
            .test_support()
            .flex()
            .flex_col()
            .gap(ui::space::MD)
            .pt(ui::space::LG)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(ui::space::MD)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(ui::space::XXS)
                            .child(
                                div()
                                    .text_size(text::heading())
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child("Jira"),
                            )
                            .child(div().text_size(text::small()).text_color(t.muted).child(
                                "Cloud (email + API token) or Data Center (personal access token).",
                            )),
                    )
                    .child(
                        div()
                            .relative()
                            .child(add)
                            .child(ui::anchor("jira.accounts.add")),
                    ),
            )
            .when(!rows.is_empty(), |d| d.child(card(None, None, rows, cx)))
            .when(accounts.is_empty() && !editing, |d| {
                d.child(
                    labeled(
                        "jira.accounts.empty",
                        "No Jira accounts. Add one to browse issues and link keys.",
                    )
                    .text_color(t.muted),
                )
            })
            .children(
                self.jira_form
                    .as_ref()
                    .map(|f| jira_form_view(f, self.jira_required, !self.writing, cx)),
            )
            .children(
                self.jira_error
                    .as_ref()
                    .map(|e| error("jira.accounts.error", e.clone(), cx)),
            )
    }

    fn knowledge_view(&self, repo: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let scope = &self.scope;
        let mut rows = Vec::new();
        if let Some(repo) = repo {
            let w = Workspace::get(cx);
            let name = w.name_of_in(scope.id(), repo).to_owned();
            let read_only = w.is_read_only_in(scope.id(), repo);
            let label = div()
                .flex()
                .items_center()
                .gap(ui::space::SM)
                .child(
                    div()
                        .text_color(t.muted)
                        .child(Icon::Book.size(ui::theme::control::ICON)),
                )
                .child(name)
                .children(read_only.then(|| ui::badge("Read only", t.muted, cx)));
            let about = if read_only {
                "Read-only knowledge base: agents can read it; Detached and agents never write to it."
            } else {
                "Writable repository: mark as knowledge base to keep it read-only for agents."
            };
            let p = repo.to_string();
            let scope = scope.clone();
            let btn = button(
                "settings.repo.knowledge",
                if read_only {
                    "Make writable"
                } else {
                    "Use as knowledge base"
                },
                true,
                cx,
                move |_, _, cx| {
                    let edit = WorkspaceEdit::SetReadOnly {
                        path: p.clone(),
                        read_only: !read_only,
                    };
                    workspace_then(&scope, edit, cx, |_, _| {}).detach();
                },
            );
            rows.push(
                item(label, Some(about.into()), cx)
                    .id("settings.knowledge.current")
                    .test_support()
                    .child(btn)
                    .into_any_element(),
            );
        }
        let ws_id = scope.id().workspace.as_str();
        let entries = Snapshot::in_scope(cx, scope.id())
            .map(|s| detached_core::knowledge::paths(s, ws_id))
            .unwrap_or_default();
        for (i, entry) in entries.into_iter().enumerate() {
            let p = entry.clone();
            let scope = scope.clone();
            rows.push(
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
                            workspace_then(&scope, edit, cx, |_, _| {}).detach();
                        },
                    ))
                    .into_any_element(),
            );
        }
        let about = "Agents read knowledge base repositories for context; nothing writes to them.";
        if rows.is_empty() {
            return empty_section(
                "settings.knowledge",
                "Knowledge base",
                "No read-only knowledge base repositories in this workspace.",
                Some(about),
                cx,
            )
            .relative()
            .child(ui::anchor("settings.knowledge"))
            .into_any_element();
        }
        card(Some("Knowledge base"), Some(about.into()), rows, cx)
            .id("settings.knowledge")
            .test_support()
            .relative()
            .child(ui::anchor("settings.knowledge"))
            .into_any_element()
    }

    fn repo_view(&self, repo: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = Workspace::get(cx).name_of_in(self.scope.id(), repo);
        let rows = self.data.hosts.iter().zip(&self.picks.hosts).enumerate();
        let rows: Vec<_> = rows
            .map(|(i, (h, p))| host(h, select(p, ("settings.account", i), cx), cx))
            .collect();
        let none = "No https remotes; git uses your own credentials (ssh agent, keychain).";
        let title = format!("Account for {name}");
        if rows.is_empty() {
            empty_section("settings.repo", &title, none, None, cx).into_any_element()
        } else {
            card(Some(&title), None, rows, cx)
                .id("settings.repo")
                .test_support()
                .into_any_element()
        }
    }

    fn mrs_view(&self, repo: &str, cx: &mut Context<Self>) -> AnyElement {
        let name = Workspace::get(cx).name_of_in(self.scope.id(), repo);
        let title = format!("Merge requests for {name}");
        let (Some(f), Some((remote, picks))) = (&self.data.forge, &self.picks.forge) else {
            return empty_section(
                "settings.mrs",
                &title,
                "No remote is on GitLab or GitHub.",
                None,
                cx,
            )
            .into_any_element();
        };
        let remote = item("Remote", Some("Where merge requests are read".into()), cx).child(
            div()
                .w(px(240.))
                .child(select(remote, "settings.mrRemote", cx)),
        );
        let rows = f.hosts.iter().zip(picks).enumerate();
        let rows = rows.map(|(i, (h, p))| host(h, select(p, ("settings.forgeAccount", i), cx), cx));
        card(Some(&title), None, std::iter::once(remote).chain(rows), cx)
            .id("settings.mrs")
            .test_support()
            .into_any_element()
    }

    fn removed_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let scope = &self.scope;
        let workspaces =
            Snapshot::in_scope(cx, scope.id()).map_or(&[][..], |s| s.workspaces.as_slice());
        let several = workspaces.len() > 1;
        let excluded = workspaces.iter().flat_map(|w| {
            w.excluded_repos
                .iter()
                .map(move |p| (w.name.clone(), w.id.clone(), p.clone()))
        });
        let rows: Vec<_> = excluded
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
                        workspace_then(&scope, edit, cx, |_, _| {}).detach();
                    }))
                    .into_any_element()
            })
            .collect();
        let about = "Taken off the sidebar; Restore lists one again.";
        if rows.is_empty() {
            return empty_section(
                "settings.removed",
                "Removed repositories",
                "None.",
                Some(about),
                cx,
            )
            .into_any_element();
        }
        card(Some("Removed repositories"), Some(about.into()), rows, cx)
            .id("settings.removed")
            .test_support()
            .into_any_element()
    }

    fn git_view(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let env = self.data.env.as_ref().map(|e| {
            let version = Some(e.git_version.clone()).filter(|v| !v.is_empty());
            let label = div()
                .id("settings.env")
                .test_support()
                .aria_label(format!("{} · {}", e.git_version, e.git_path))
                .child(version.unwrap_or("Not found".into()));
            item(label, None, cx).child(path("settings.gitBinary", e.git_path.clone(), cx))
        });
        let custom = item(
            "Binary",
            Some("Empty: the one on your shell's PATH".into()),
            cx,
        )
        .child(
            div().w(ui::theme::settings::git_binary_input()).child(
                ui::input(&self.git, cx)
                    .id("settings.gitPath")
                    .aria_label(field_label("Git binary", self.git_errors[0].as_deref())),
            ),
        )
        .child(primary(
            "settings.apply",
            "Apply",
            !self.writing,
            cx,
            |this, window, cx| {
                let path = this.git.read(cx).value().trim().to_string();
                let path = Some(path).filter(|p| !p.is_empty());
                this.write(
                    SettingsEdit::GitPath(path),
                    false,
                    |_, _, _, _| {},
                    window,
                    cx,
                );
            },
        ));
        let fetch = item(
            "Auto-fetch interval",
            Some("Seconds between fetches. Set to 0 to turn off.".into()),
            cx,
        )
        .child(
            div().w(ui::theme::settings::auto_fetch_input()).child(
                ui::input(&self.auto_fetch, cx)
                    .id("settings.autoFetchSeconds")
                    .aria_label(field_label(
                        "Auto-fetch interval. Seconds between fetches. Set to 0 to turn off.",
                        self.git_errors[1].as_deref(),
                    )),
            ),
        )
        .child(button(
            "settings.applyAutoFetch",
            "Apply",
            !self.writing,
            cx,
            |this, window, cx| {
                let Ok(seconds) = this.auto_fetch.read(cx).value().trim().parse::<u32>() else {
                    this.git_errors[1] =
                        Some("Enter a whole number of seconds (0 or more).".into());
                    this.auto_fetch.update(cx, |s, cx| s.focus(window, cx));
                    cx.notify();
                    return;
                };
                this.write(
                    SettingsEdit::AutoFetchSeconds(seconds),
                    false,
                    |_, _, _, _| {},
                    window,
                    cx,
                );
            },
        ));
        let git_error = self.git_errors[0]
            .clone()
            .map(|error_| error("settings.git.error", error_, cx));
        let fetch_error = self.git_errors[1]
            .clone()
            .map(|error_| error("settings.autoFetch.error", error_, cx));
        let rows = env
            .into_iter()
            .map(IntoElement::into_any_element)
            .chain([custom.into_any_element()])
            .chain(git_error)
            .chain([fetch.into_any_element()])
            .chain(fetch_error);
        layout(
            "settings.git",
            "Git",
            "The git that Detached runs.",
            None,
            cx,
        )
        .child(card(None, None, rows, cx))
    }
}

fn field_label(label: &str, error: Option<&str>) -> String {
    error.map_or_else(|| label.to_owned(), |error| format!("{label}. {error}"))
}

fn form_view(
    f: &Form,
    required: [Option<&'static str>; 2],
    enabled: bool,
    cx: &mut Context<Model>,
) -> impl IntoElement + use<> {
    let t = theme(cx);
    let p = f.provider.read(cx).selected_value().cloned();
    let fixed = p.is_some_and(|p| !provider(&p).1.is_empty());
    let named = |label: &'static str, field: Div| {
        div()
            .flex()
            .flex_col()
            .gap(ui::space::XS)
            .text_color(t.muted)
            .child(label)
            .child(field)
    };
    let input =
        |state: &Entity<InputState>, id: &'static str| div().child(ui::input(state, cx).id(id));
    div()
        .id("accounts.form")
        .test_support()
        .flex()
        .flex_col()
        .gap(ui::space::MD)
        .py(ui::space::MD)
        .px(ui::space::LG)
        .bg(t.header_bg)
        .rounded(radius::FIELD)
        .capture_action(cx.listener(|this, _: &Enter, window, cx| {
            this.save(window, cx);
            cx.stop_propagation();
        }))
        .child(named(
            "Provider",
            div().child(select(&f.provider, "accounts.provider", cx)),
        ))
        .child(named(
            "Base URL (required)",
            div()
                .child(
                    ui::input(&f.base, cx)
                        .disabled(fixed)
                        .id("accounts.base")
                        .aria_label(field_label("Base URL (required)", required[0])),
                )
                .children(required[0].map(|e| error("accounts.base.error", e, cx))),
        ))
        .child(named(
            "Username (required)",
            div()
                .child(
                    ui::input(&f.user, cx)
                        .id("accounts.user")
                        .aria_label(field_label("Username (required)", required[1])),
                )
                .children(required[1].map(|e| error("accounts.user.error", e, cx))),
        ))
        .child(named("Label", input(&f.label, "accounts.label")))
        .child(named("Token", input(&f.token, "accounts.token")))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(ui::space::SM)
                .child(primary("accounts.save", "Save", enabled, cx, Model::save))
                .child(button(
                    "accounts.cancel",
                    "Cancel",
                    true,
                    cx,
                    |this, window, cx| this.close_form(window, cx),
                )),
        )
}

fn jira_form_view(
    f: &JiraForm,
    required: [Option<&'static str>; 2],
    enabled: bool,
    cx: &mut Context<Model>,
) -> impl IntoElement + use<> {
    let t = theme(cx);
    let flavor = f
        .flavor
        .read(cx)
        .selected_value()
        .copied()
        .unwrap_or(JiraFlavor::Cloud);
    let named = |label: &'static str, field: Div| {
        div()
            .flex()
            .flex_col()
            .gap(ui::space::XS)
            .text_color(t.muted)
            .child(label)
            .child(field)
    };
    let input =
        |state: &Entity<InputState>, id: &'static str| div().child(ui::input(state, cx).id(id));
    div()
        .id("jira.accounts.form")
        .test_support()
        .flex()
        .flex_col()
        .gap(ui::space::MD)
        .py(ui::space::MD)
        .px(ui::space::LG)
        .bg(t.header_bg)
        .rounded(radius::FIELD)
        .capture_action(cx.listener(|this, _: &Enter, window, cx| {
            this.jira_save(window, cx);
            cx.stop_propagation();
        }))
        .child(named(
            "Flavor",
            div().child(select(&f.flavor, "jira.accounts.flavor", cx)),
        ))
        .child(named(
            "Base URL (required)",
            div()
                .child(
                    ui::input(&f.base, cx)
                        .id("jira.accounts.base")
                        .aria_label(field_label("Base URL (required)", required[0])),
                )
                .children(required[0].map(|e| error("jira.accounts.base.error", e, cx))),
        ))
        .when(flavor == JiraFlavor::Cloud, |d| {
            d.child(named(
                "Email (required)",
                div()
                    .child(
                        ui::input(&f.email, cx)
                            .id("jira.accounts.email")
                            .aria_label(field_label("Email (required)", required[1])),
                    )
                    .children(required[1].map(|e| error("jira.accounts.email.error", e, cx))),
            ))
        })
        .child(named("Label", input(&f.label, "jira.accounts.label")))
        .child(named("Token", input(&f.token, "jira.accounts.token")))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(ui::space::SM)
                .child(primary(
                    "jira.accounts.save",
                    "Save",
                    enabled,
                    cx,
                    Model::jira_save,
                ))
                .child(button(
                    "jira.accounts.cancel",
                    "Cancel",
                    true,
                    cx,
                    |this, window, cx| this.close_jira_form(window, cx),
                )),
        )
}

fn empty_section(
    id: &'static str,
    title: &str,
    note: &str,
    tip: Option<&'static str>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let t = theme(cx);
    div()
        .id(id)
        .test_support()
        .aria_label(format!("{title} · {note}"))
        .when_some(tip, |d, tip| {
            let tip = SharedString::from(tip);
            d.aria_description(tip.clone()).tooltip(move |window, cx| {
                let tip = tip.clone();
                Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
            })
        })
        .flex()
        .flex_wrap()
        .items_baseline()
        .gap(ui::space::SM)
        .px(ui::space::XXS)
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(text::small())
                .text_color(t.muted)
                .child(note.to_string()),
        )
}

fn host(h: &HostAccount, select: impl IntoElement, cx: &App) -> Div {
    let host = div()
        .truncate()
        .font_family(mono(cx))
        .text_size(text::small())
        .child(h.host.clone());
    item(host, Some(h.remotes.join(", ").into()), cx).child(div().w(px(240.)).child(select))
}
