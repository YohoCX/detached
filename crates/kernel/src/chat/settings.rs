use std::path::Path;

use detached_core::adapters::{self, Config, PROVIDERS, Provider, default_provider};
use detached_core::backend::{Mode, Setting, SlashCommand};
use detached_core::chat_settings::{Choices, Preset};
use detached_core::error::{Error, Result};
use detached_core::plugins::PluginFilter;
use detached_core::trust::{self, Project};
use gpui::{App, Context, Entity, Task};
use serde::Deserialize;
use serde_json::Value;

use super::Chat;
use crate::blocking;
use crate::calls::ScopeId;
use crate::session::{End, Session, State};
use crate::settings::Settings;
use crate::ui_state;
use crate::workspace::Workspace;

pub(super) const COMMANDS: &str = "chat.commands";

/// A trust check's number, what it read, and whether that is trusted.
type Check = (u64, Project, bool);

pub(super) fn init(cx: &mut App) {
    cx.observe(&Settings::global(cx), |_, cx| {
        let untouched = |chat: &&Entity<Chat>| chat.read(cx).untouched(cx);
        let chats: Vec<_> = super::locals(cx).filter(untouched).cloned().collect();
        for chat in chats {
            chat.update(cx, |chat, cx| chat.refresh_defaults(cx));
        }
    })
    .detach();
}

impl Chat {
    pub(super) fn command_key(&self) -> String {
        format!("{}\0{}", self.provider.id, self.repo)
    }

    pub fn commands(&self, cx: &App) -> Option<Vec<SlashCommand>> {
        let session = self.session_of_agent(cx);
        if let Some(commands) = session.and_then(|s| s.commands.as_ref()) {
            return Some(commands.clone());
        }
        let agent = self.agent().id;
        let preset = |settings| {
            let choices = Preset::read(settings).providers.remove(agent)?;
            choices.commands.or_else(|| choices.cli.map(|_| Vec::new()))
        };
        if self.is_mirror() {
            return preset(Settings::in_scope(cx, &self.scope)?);
        }
        let cached = ui_state::value(COMMANDS, cx);
        let project = |key: &str| Vec::deserialize(cached?.get(key)?).ok();
        project(&format!("{agent}\0{}", self.repo))
            .or_else(|| {
                if agent == default_provider().id {
                    project(&self.repo)
                } else {
                    None
                }
            })
            .or_else(|| preset(Settings::get(cx)))
    }

    /// Whether the agent of the next message is known to take no images; before it opens, it is not.
    pub fn takes_no_images(&self, cx: &App) -> bool {
        let session = self.session_of_agent(cx);
        session.is_some_and(|s| s.version.is_some() && !s.images)
    }

    pub fn set_provider(&mut self, p: &'static Provider, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        if self.provider.id == p.id || !self.is_new(cx) || !provider_config(cx).shows(p) {
            return;
        }
        self.end(cx);
        self.apply(p, choices(&Preset::read(Settings::get(cx)), p));
        self.configured = true;
        self.check_trust(cx);
    }

    pub(super) fn apply(&mut self, p: &'static Provider, choices: Choices) {
        (self.provider, self.mode, self.model, self.effort) =
            (p, choices.mode, choices.model, choices.effort);
    }

    pub fn mode(&self) -> &str {
        self.mode.as_deref().unwrap_or(Mode::Auto.as_str())
    }

    /// The agent that takes the next message.
    pub fn agent(&self) -> &'static Provider {
        self.next.as_ref().map_or(self.provider, |n| n.provider)
    }

    /// The session `agent` has: none while it is to take over from another.
    fn session_of_agent<'a>(&'a self, cx: &'a App) -> Option<&'a Session> {
        self.current()
            .filter(|_| self.next.is_none())
            .map(|s| s.read(cx))
    }

    /// How `agent` works: as its session says while it runs, as a refused switch leaves it.
    pub fn way(&self, cx: &App) -> Mode {
        let session = self.current().map(|s| s.read(cx));
        let runs = session.filter(|s| self.mode.is_none() || !matches!(s.state, State::Ended(_)));
        let mode = match &self.next {
            Some(next) => next.choices.mode.as_deref(),
            None => runs.and_then(|s| s.option("mode")).or(self.mode.as_deref()),
        };
        (self.agent()).works_in(mode.unwrap_or(Mode::Auto.as_str()), true)
    }

    /// The ways `agent` can be told to work: those it offers, and the one the chat came with.
    pub fn ways(&self, cx: &App) -> Vec<Mode> {
        let mut ways: Vec<_> = self.agent().modes.iter().map(|m| m.mode).collect();
        let now = self.way(cx);
        if !ways.contains(&now) {
            ways.push(now);
        }
        ways
    }

    pub fn refresh_defaults(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        let Some((p, choices)) = defaults(cx) else {
            return;
        };
        if p.id == self.provider.id
            && choices.mode == self.mode
            && choices.model == self.model
            && choices.effort == self.effort
        {
            return;
        }
        self.end(cx);
        self.apply(p, choices);
    }

    pub fn set(&mut self, setting: Setting, cx: &mut Context<Self>) -> Result<()> {
        if self.is_mirror() {
            return Err(Error::Other("The chat belongs to a remote host".into()));
        }
        if let Some(next) = &mut self.next {
            let choices = &mut next.choices;
            match &setting {
                Setting::Model(m) => {
                    let preset = Preset::read(Settings::get(cx));
                    choices.effort = preset.usual_effort(next.provider.id, Some(m));
                    choices.model = Some(m.clone());
                }
                Setting::Effort(e) => choices.effort = Some(e.clone()),
                Setting::Mode(m) => choices.mode = Some(m.clone()),
            }
            cx.notify();
            return Ok(());
        }
        if let Some(s) = self.live(cx) {
            s.update(cx, |s, cx| {
                let result = s.set(setting.clone());
                if result.is_err() {
                    cx.notify();
                }
                result
            })?;
        }
        if let Some(s) = self.current().cloned() {
            s.update(cx, |s, cx| match &setting {
                Setting::Mode(_) => s.way_changed(cx),
                Setting::Model(m) => s.model_picked(m, cx),
                Setting::Effort(_) => {}
            });
        }
        self.configured = true;
        match setting {
            Setting::Mode(m) => self.mode = Some(m),
            Setting::Model(m) => {
                if self.live(cx).is_none() {
                    let preset = Preset::read(Settings::get(cx));
                    self.effort = preset.usual_effort(self.provider.id, Some(&m));
                }
                self.model = Some(m);
            }
            Setting::Effort(e) => self.effort = Some(e),
        }
        self.place(cx);
        cx.notify();
        Ok(())
    }

    pub fn plugin_enabled(&self, id: &str) -> bool {
        !self.disabled_plugins.contains(id)
    }

    pub fn toggle_plugin(&mut self, id: String, cx: &mut Context<Self>) -> Result<()> {
        if self.is_mirror() {
            return Err(Error::Other("The chat belongs to a remote host".into()));
        }
        if self.live(cx).is_some_and(|s| s.read(cx).is_worker()) {
            return Err(Error::Other(
                "A worker's plugins are fixed by its conductor.".into(),
            ));
        }
        if !self.disabled_plugins.remove(&id) {
            self.disabled_plugins.insert(id);
        }
        self.configured = true;
        if let Some(s) = self.live(cx) {
            let filter = PluginFilter::Exclude(self.disabled_plugins.clone());
            s.update(cx, |s, _| s.set_plugin_filter(filter));
        }
        self.place(cx);
        cx.notify();
        Ok(())
    }

    pub(crate) fn save_defaults(&self, cx: &App) -> Task<Result<()>> {
        let p = self.agent().id;
        let (model, effort, mode) = match &self.next {
            Some(next) => (
                &next.choices.model,
                &next.choices.effort,
                &next.choices.mode,
            ),
            None => (&self.model, &self.effort, &self.mode),
        };
        let session = self.session_of_agent(cx);
        let opened = session.filter(|s| s.version.is_some());
        let choice = |key, fallback: &Option<String>| {
            match opened {
                Some(s) => s.option(key).map(String::from),
                _ => fallback.clone(),
            }
            .filter(|v| !v.is_empty())
        };
        let mode = session
            .and_then(Session::configured_mode)
            .or(mode.as_deref())
            .unwrap_or(Mode::Auto.as_str())
            .to_owned();
        let model = choice("model", model).filter(|m| m != "default");
        let effort = choice("effort", effort);
        let opened = opened.is_some();
        let core = crate::core(cx).clone();
        blocking::run(cx, move || {
            Preset::save(&core, move |preset| {
                let effort =
                    effort.filter(|e| opened || preset.takes_effort(p, model.as_deref(), e));
                preset.provider = p.into();
                let choices = preset.choices(p);
                (choices.model, choices.effort, choices.mode) = (model, effort, Some(mode));
            })
            .map(drop)
        })
    }

    /// Reads the repo's own settings and whether the user trusts them.
    fn check(&mut self, cx: &mut Context<Self>) -> Task<Option<Check>> {
        self.checks += 1;
        let n = self.checks;
        let core = crate::core(cx).clone();
        let repo = self.repo.clone();
        blocking::run(cx, move || {
            let p = trust::project(&core.env(), Path::new(&repo)).ok()?;
            let trusted = trust::trusted(&core.config_dir, &repo, &p);
            Some((n, p, trusted))
        })
    }

    /// Shows the repo's settings for review until they are trusted or put off.
    fn saw(&mut self, (n, p, trusted): Check) {
        if n < self.seen {
            return;
        }
        self.seen = n;
        let trusted = trusted || self.accepted.as_ref() == Some(&p.key);
        self.untrusted = !trusted;
        let asked_before = self.dismissed.as_ref() == Some(&p.key);
        self.review = (!trusted && !asked_before).then_some(p);
    }

    pub fn check_trust(&mut self, cx: &mut Context<Self>) {
        if self.is_mirror() {
            return;
        }
        let check = self.check(cx);
        self.work(cx, async move |this, cx| {
            if let Some(c) = check.await {
                this.update(cx, |s, cx| {
                    s.saw(c);
                    cx.notify();
                })
                .ok();
            }
        });
    }

    pub(crate) fn review_settings(
        &mut self,
        fingerprint: String,
        accept: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let stale = || Error::Other("The agent settings changed. Review them again.".into());
        let Some(p) = self
            .review
            .as_ref()
            .filter(|p| p.fingerprint == fingerprint)
        else {
            return Task::ready(Err(stale()));
        };
        if self.is_mirror() {
            return Task::ready(Err(stale()));
        }
        if !accept {
            self.dismissed = Some(p.key.clone());
            self.review = None;
            cx.notify();
            return Task::ready(Ok(()));
        }
        let core = crate::core(cx).clone();
        let repo = self.repo.clone();
        let p = p.clone();
        self.accepted = Some(p.key.clone());
        (self.review, self.untrusted) = (None, false);
        let saved = blocking::run(cx, move || {
            let current = trust::project(&core.env(), Path::new(&repo))?;
            if current.key != p.key {
                return Err(stale());
            }
            trust::trust(&core.config_dir, &repo, &current)
                .map_err(|e| Error::Other(format!("Cannot save the trust: {e}")))
        });
        cx.notify();
        crate::spawn_entity_or(
            cx,
            || Err(crate::app_closed()),
            async move |this, cx| {
                let saved = saved.await;
                this.update(cx, |c, cx| {
                    if saved.is_ok() {
                        if let Some(s) = c.live(cx).filter(|s| !s.read(cx).spec.trusted) {
                            s.update(cx, |s, cx| {
                                s.note(
                                    "Trusted: the repo's settings load from the next message."
                                        .into(),
                                );
                                s.wind_up(End::Closed, cx);
                            });
                        }
                    } else {
                        c.accepted = None;
                        c.check_trust(cx);
                    }
                    cx.notify();
                })
                .ok();
                saved
            },
        )
    }
}

fn command_cwd(key: &str) -> &str {
    key.split_once('\0').map_or(key, |(_, cwd)| cwd)
}

pub(super) fn stale_command_keys(keys: Vec<String>) -> Vec<String> {
    keys.into_iter()
        .filter(|key| {
            let p = Path::new(command_cwd(key));
            p.is_absolute() && !p.is_dir()
        })
        .collect()
}

pub(super) fn prune_commands(keys: Vec<String>, cx: &App) {
    let check = blocking::run(cx, move || stale_command_keys(keys));
    crate::spawn(cx, async move |cx| {
        let gone = check.await;
        if gone.is_empty() {
            return;
        }
        cx.update(|cx| {
            let Some(mut all) = ui_state::value(COMMANDS, cx)
                .and_then(Value::as_object)
                .cloned()
            else {
                return;
            };
            let before = all.len();
            for key in gone {
                all.remove(&key);
            }
            if all.len() != before {
                ui_state::set(COMMANDS, all, cx);
            }
        });
    })
    .detach();
}

pub fn can_start(cx: &mut App) -> bool {
    if Settings::ready(cx) && !providers(cx).is_empty() {
        return true;
    }
    let message = if Settings::ready(cx) {
        "Enable a provider in Settings › Installed agents to start a chat"
    } else {
        "Agent settings are loading"
    };
    crate::activity::say(message, false, cx);
    false
}

pub fn provider_config(cx: &App) -> Config {
    provider_config_in(Workspace::get(cx).local_id(), cx)
}

pub fn provider_config_in(scope: &ScopeId, cx: &App) -> Config {
    Settings::in_scope(cx, scope)
        .and_then(|settings| settings.block(adapters::BLOCK))
        .unwrap_or_default()
}

pub fn providers(cx: &App) -> Vec<&'static Provider> {
    providers_in(Workspace::get(cx).local_id(), cx)
}

pub fn providers_in(scope: &ScopeId, cx: &App) -> Vec<&'static Provider> {
    let config = provider_config_in(scope, cx);
    PROVIDERS.into_iter().filter(|p| config.shows(p)).collect()
}

pub fn provider(id: &str) -> &'static Provider {
    PROVIDERS
        .into_iter()
        .find(|p| p.id == id)
        .unwrap_or_else(default_provider)
}

fn preferred_provider(preset: &Preset, config: &Config) -> Option<&'static Provider> {
    let mut providers = PROVIDERS.into_iter().filter(|p| config.shows(p));
    providers
        .clone()
        .find(|p| p.id == preset.provider)
        .or_else(|| providers.next())
}

pub fn default_provider_in(scope: &ScopeId, cx: &App) -> Option<&'static Provider> {
    let settings = Settings::in_scope(cx, scope)?;
    if scope.is_local() && !Settings::ready(cx) {
        return None;
    }
    preferred_provider(&Preset::read(settings), &provider_config_in(scope, cx))
}

pub(super) fn defaults(cx: &App) -> Option<(&'static Provider, Choices)> {
    let preset = Preset::read(Settings::get(cx));
    let p = preferred_provider(&preset, &provider_config(cx))?;
    Some((p, choices(&preset, p)))
}

pub(super) fn choices(preset: &Preset, p: &Provider) -> Choices {
    let mut choices = preset.providers.get(p.id).cloned().unwrap_or_default();
    choices.mode = choices.mode.map(|m| p.works_in(&m, false).as_str().into());
    choices
}
