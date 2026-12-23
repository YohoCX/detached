//! Who answers and how it works: two buttons under the text with their menus.

use detached_core::adapters::{LoginStatus, ModeSpec, PROVIDERS, Provider};
use detached_core::backend::{Limit, Mode, Model, Setting, effort_label};
use detached_core::chat_settings::Preset;
use detached_core::plugins::{Plugin, State as PluginState};
use gpui_kit::{App, IntoElement, SharedString, Window};
use kernel::agents::Agents;
use kernel::calls::ChatAction;
use kernel::chat::cached_efforts;
use kernel::inbox::{MessageAction, Messages};
use kernel::session::{Session, State};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::small;
use kit::controls::{Item, Menu, icon_button, item, menu};
use kit::patterns::agent;

use super::super::ChatView;
use super::super::format::model_label;
use crate::chat::settings::WORKS;

/// Under this the context is not worth a word.
const CONTEXT_SHOWN: u64 = 70;
const CONTEXT_FULL: u64 = 85;

struct Chosen {
    provider: &'static Provider,
    mode: &'static ModeSpec,
    models: Vec<Model>,
    model: Option<String>,
    efforts: Vec<String>,
    effort: Option<String>,
}

impl Chosen {
    fn model(&self) -> String {
        self.model
            .as_deref()
            .filter(|m| *m != "default")
            .map_or("Default model".into(), |m| model_label(m, &self.models))
    }
}

/// Whether it is one of the two ways to work every agent has.
fn plain(mode: Mode) -> bool {
    WORKS.iter().any(|(works, _)| works.mode() == mode)
}

fn how(mode: Mode) -> &'static str {
    match mode {
        Mode::Auto => WORKS[0].1,
        Mode::Ask => WORKS[1].1,
        Mode::Full => "Never asks",
        Mode::Edits => "Edits by itself",
        Mode::Plan => "Plans first",
    }
}

fn id(kind: &str, value: &str) -> SharedString {
    format!("chat.{kind}.{value}").into()
}

impl ChatView {
    fn preset(&self, cx: &App) -> Preset {
        Settings::in_scope(cx, self.session.read(cx).scope())
            .map(Preset::read)
            .unwrap_or_default()
    }

    fn chosen(&self, cx: &App) -> Chosen {
        let preset = self.preset(cx);
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx));
        let provider = chat.provider;
        // The session's own mode once it says one: a refused switch leaves it as it was.
        let mode = s
            .and_then(|s| s.option("mode"))
            .and_then(|m| provider.mode(m))
            .or_else(|| provider.mode(chat.mode()))
            .unwrap_or(&provider.modes[0]);
        // Before the session lists its models, the ones it listed last time.
        let models = match s.map(|s| &s.models[..]) {
            Some(m) if !m.is_empty() => m,
            _ => preset.models(provider.id),
        };
        let opened = s.filter(|s| s.version.is_some());
        let model = opened.map_or(chat.model.as_deref(), |s| s.option("model"));
        let efforts = match opened {
            Some(s) => s
                .config
                .iter()
                .find(|c| c.id == "effort")
                .map_or(&[][..], |c| c.values.as_slice()),
            None => cached_efforts(&preset, provider.id, model).unwrap_or_default(),
        };
        let effort = opened.map_or(chat.effort.as_deref(), |s| {
            s.option("effort").filter(|e| !e.is_empty())
        });
        Chosen {
            provider,
            mode,
            model: model.map(Into::into),
            efforts: efforts.to_vec(),
            effort: effort.map(Into::into),
            models: models.to_vec(),
        }
    }

    /// `act` on the chat, then back to the text.
    fn picks(
        &self,
        act: impl Fn(&ChatView, &mut Window, &mut App) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let me = self.me.clone();
        move |window, cx| {
            let Some(view) = me.upgrade() else { return };
            view.update(cx, |this, cx| {
                act(this, window, cx);
                this.focus(window, cx);
            });
        }
    }

    fn commands(
        &self,
        action: impl Fn() -> ChatAction + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        self.picks(move |this, _, cx| crate::chat::command(&this.session, action(), cx))
    }

    pub(super) fn attach_button(&self, cx: &gpui_kit::Context<Self>) -> impl IntoElement + use<> {
        icon_button("chat.attach", kit::basis::Icon::Plus, "Add files").on_click(cx.listener(
            |_, _, window, cx| {
                let paths = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: true,
                    prompt: None,
                });
                cx.spawn_in(window, async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = paths.await {
                        this.update_in(cx, |this, window, cx| {
                            this.attach(paths, false, cx);
                            this.focus(window, cx);
                        })
                        .ok();
                    }
                })
                .detach();
            },
        ))
    }

    pub(super) fn agent_button(&self, cx: &App) -> impl IntoElement + use<> {
        let chosen = self.chosen(cx);
        // A model without efforts leaves the chosen one unused.
        let effort = chosen
            .effort
            .as_deref()
            .filter(|_| !chosen.efforts.is_empty())
            .map(effort_label);
        let me = self.me.clone();
        agent("chat.agent", chosen.model(), effort.unwrap_or_default())
            .tip(self.account(chosen.provider, cx))
            .menu(move |cx| {
                me.upgrade()
                    .map_or_else(Menu::default, |view| view.read(cx).agent_menu(cx))
            })
    }

    pub(super) fn how_button(&self, cx: &App) -> impl IntoElement + use<> {
        let mode = self.chosen(cx).mode;
        let me = self.me.clone();
        agent("chat.mode", how(mode.mode), "")
            .tip(mode.about)
            .menu(move |cx| {
                me.upgrade()
                    .map_or_else(Menu::default, |view| view.read(cx).how_menu(cx))
            })
    }

    fn how_menu(&self, cx: &App) -> Menu {
        let Chosen { provider, mode, .. } = self.chosen(cx);
        let row = |m: &ModeSpec| {
            let value = m.mode.as_str();
            let act = self.commands(move || ChatAction::Setting(Setting::Mode(value.into())));
            item(id("mode", value), how(m.mode))
                .tip(m.about)
                .checked(m.mode == mode.mode)
                .on_click(act)
        };
        let (two, finer): (Vec<_>, Vec<_>) = provider.modes.iter().partition(|m| plain(m.mode));
        let menu = two.into_iter().map(row).fold(menu(), Menu::item);
        match finer.is_empty() {
            true => menu,
            false => finer
                .into_iter()
                .map(row)
                .fold(menu.group("More"), Menu::item),
        }
    }

    /// The agent, its plan and whose it is.
    fn account(&self, provider: &'static Provider, cx: &App) -> String {
        let preset = self.preset(cx);
        let chat = self.session.read(cx);
        let account = chat
            .current()
            .map(|s| s.read(cx))
            .filter(|s| !matches!(s.state, State::Ended(_)))
            .and_then(|s| s.account.as_ref())
            .or_else(|| preset.providers.get(provider.id)?.account.as_ref());
        let mut parts = vec![provider.name.to_owned()];
        parts.extend(account.map(|a| a.plan.clone()));
        parts.extend(account.and_then(|a| a.email.clone()));
        parts.join(", ")
    }

    fn agent_menu(&self, cx: &App) -> Menu {
        let chosen = self.chosen(cx);
        let chat = self.session.read(cx);
        let mut menu = menu();
        if chat.is_new(cx) {
            menu = menu
                .item(
                    item("chat.provider", "Agent")
                        .place(chosen.provider.name)
                        .inside(self.providers(cx)),
                )
                .line();
        }
        // Only a provider that reports auto for some models is told apart by it.
        let tracks_auto = chosen.models.iter().any(|m| m.auto);
        let current = Model::find(&chosen.models, chosen.model.as_deref().unwrap_or("default"));
        if !chosen.models.is_empty() {
            menu = menu.group("Model");
        }
        for m in &chosen.models {
            let value = m.value.clone();
            let act = self.commands(move || ChatAction::Setting(Setting::Model(value.clone())));
            let row = item(id("model", &m.value), m.label.clone())
                .checked(current == Some(m))
                .on_click(act);
            menu = menu.item(match tracks_auto && !m.auto {
                true => row.place("not on its own"),
                false => row,
            });
        }
        if !chosen.efforts.is_empty() {
            menu = menu.group("Effort");
        }
        for e in &chosen.efforts {
            let value = e.clone();
            let act = self.commands(move || ChatAction::Setting(Setting::Effort(value.clone())));
            menu = menu.item(
                item(id("effort", e), effort_label(e))
                    .checked(chosen.effort.as_ref() == Some(e))
                    .on_click(act),
            );
        }
        self.agent_menu_rest(menu.line(), &chosen, cx)
    }

    fn agent_menu_rest(&self, mut menu: Menu, chosen: &Chosen, cx: &App) -> Menu {
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx));
        let plugins = self.plugins_with_tools(s, cx);
        if !plugins.is_empty() {
            let on = |p: &&&Plugin| chat.plugin_enabled(&p.manifest.id);
            let count = plugins.iter().filter(on).count();
            let inside = plugins.iter().fold(kit::controls::menu(), |menu, p| {
                let plugin = p.manifest.id.clone();
                let name = match p.manifest.name.is_empty() {
                    true => plugin.clone(),
                    false => p.manifest.name.clone(),
                };
                let act = {
                    let plugin = plugin.clone();
                    self.commands(move || ChatAction::TogglePlugin(plugin.clone()))
                };
                menu.item(
                    item(id("plugin", &plugin), name)
                        .checked(chat.plugin_enabled(&plugin))
                        .on_click(act),
                )
            });
            menu = menu.item(
                item("chat.plugins", "Plugins")
                    .place(format!("{count} of {}", plugins.len()))
                    .inside(inside),
            );
        }
        if let Some(workers) = workers(chat, cx) {
            let row = item("chat.workers", "Workers")
                .on_click(self.picks(|_, window, cx| crate::panel::open_tool("team", window, cx)));
            menu = menu.item(match workers {
                0 => row,
                n => row.place(n.to_string()),
            });
        }
        menu = menu.item(self.wake(cx));
        if let Some(context) = s.and_then(context) {
            menu = menu.item(context);
        }
        let limits = self.limits(chosen.provider, cx);
        if !limits.is_empty() {
            let inside = limits.iter().fold(kit::controls::menu(), |menu, l| {
                let left = match l.resets {
                    Some(at) => {
                        let at = crate::util::at(at as i64 / 1000, crate::util::now());
                        format!("{:.0}%, new {at}", l.used)
                    }
                    None => format!("{:.0}%", l.used),
                };
                menu.item(item(id("limit", &l.name), l.name.clone()).place(left))
            });
            menu = menu.item(item("chat.limits", "Limits").inside(inside));
        }
        crate::chat::chat_items(&self.session, cx)
            .into_iter()
            .fold(menu.line(), Menu::item)
    }

    fn plugins_with_tools<'a>(&self, s: Option<&Session>, cx: &'a App) -> Vec<&'a Plugin> {
        if s.is_some_and(Session::is_worker) {
            return vec![];
        }
        let all = self
            .plugins
            .as_ref()
            .and_then(|r| r.read(cx).value.as_ref());
        all.into_iter()
            .flatten()
            .filter(|p| !p.shadowed && p.state == PluginState::On && p.manifest.mcp.is_some())
            .collect()
    }

    fn limits<'a>(&self, p: &'static Provider, cx: &'a App) -> &'a [Limit] {
        let chat = self.session.read(cx);
        let Some(read) = self.quota.as_ref().and_then(|q| q.read(cx).value.as_ref()) else {
            return &[];
        };
        match chat.current().map(|s| s.read(cx)) {
            Some(s) if s.version.is_some() => match s.supports_limits() {
                true => read.windows(p.id, s.account.as_ref()),
                false => &[],
            },
            _ if kernel::session::limits::supported(p, chat.scope(), cx) => read.current(p.id),
            _ => &[],
        }
    }

    /// Whether new messages wake this chat's agent.
    fn wake(&self, cx: &App) -> Item {
        let chat = self.session.read(cx);
        let run = chat.current().map(|s| s.read(cx));
        let id = run.and_then(|s| s.id.as_deref());
        let wake = id.is_some_and(|id| {
            Messages::in_scope(chat.scope(), cx).is_some_and(|m| m.saved.wake.contains(id))
        });
        let on = id.is_some() && crate::chat::connected(chat, cx) && chat.live(cx).is_some();
        let entry = run.map(|s| s.entry_id().to_owned()).unwrap_or_default();
        item("chat.wake", "Wake on messages")
            .checked(wake)
            .disabled(!on)
            .on_click(self.commands(move || ChatAction::Messages {
                entry: entry.clone(),
                action: MessageAction::Wake(!wake),
            }))
    }

    fn providers(&self, cx: &App) -> Menu {
        let chat = self.session.read(cx);
        let current = chat.provider;
        let row = |p: &'static Provider| {
            item(id("provider", p.id), p.name)
                .checked(p.id == current.id)
                .on_click(self.commands(move || ChatAction::Provider(p.id.into())))
        };
        if chat.is_mirror() {
            let config = kernel::chat::provider_config_in(chat.scope(), cx);
            return PROVIDERS
                .into_iter()
                .filter(|p| config.shows(p))
                .fold(menu(), |menu, p| menu.item(row(p)));
        }
        let agents = Agents::global(cx).read(cx);
        let config = crate::chat::provider_config(cx);
        agents
            .rows
            .iter()
            .fold(menu(), |menu, r| {
                let p = r.provider;
                let off = match r.cli.as_ref().map(|c| c.login) {
                    _ if !config.shows(p) => Some("off"),
                    _ if !agents.loaded() => Some("checking"),
                    None => Some("not installed"),
                    _ if config.adapter(p).is_some() && r.installed.current.is_none() => {
                        Some("no adapter")
                    }
                    Some(LoginStatus::LoggedOut) => Some("not logged in"),
                    _ => None,
                };
                menu.item(match off {
                    Some(why) => row(p).place(why).disabled(true),
                    None => row(p),
                })
            })
            .line()
            .item(
                item("chat.agents", "Manage agents")
                    .on_click(|_, cx| crate::settings::open(cx, "agents")),
            )
    }

    /// How full the context is, once that matters.
    pub(super) fn context_left(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let s = self.session.read(cx).current()?.read(cx);
        let part = part(s).filter(|p| *p >= CONTEXT_SHOWN)?;
        Some(
            small(format!("Context {part}%")).tone(match part >= CONTEXT_FULL {
                true => Tone::Waits,
                false => Tone::Dim,
            }),
        )
    }
}

/// How much of the context is used, in percent.
fn part(s: &Session) -> Option<u64> {
    let (used, max) = s.usage.filter(|(_, max)| *max > 0)?;
    Some(used * 100 / max)
}

fn context(s: &Session) -> Option<Item> {
    let (used, max) = s.usage?;
    let count = ui::fmt::tokens;
    let row = item("chat.context", "Context").place(format!("{}% of {}", part(s)?, count(max)));
    let all = item("chat.context.all", "All").place(count(used));
    let inside = s
        .parts
        .iter()
        .enumerate()
        .fold(menu().item(all), |menu, (i, p)| {
            let id = SharedString::from(format!("chat.context.{i}"));
            menu.item(item(id, p.name.clone()).place(count(p.tokens)))
        });
    Some(row.inside(inside))
}

/// How many work beside this chat, when its mission can have workers.
fn workers(chat: &kernel::chat::Chat, cx: &App) -> Option<usize> {
    let ws = Workspace::get(cx);
    let target = chat.owner().map_or_else(|| ws.session_id(), |(_, id)| id);
    let tab_only = ws
        .sessions_in(chat.scope())
        .iter()
        .any(|s| s.id == target && s.tab_only());
    (target != detached_core::sessions::MAIN && !tab_only)
        .then(|| crate::chat::board::cards(chat.scope(), target, cx).len())
}
