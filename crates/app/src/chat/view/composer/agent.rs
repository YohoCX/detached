//! Who answers and how it works: the model, its effort and the way to work under the text.

use detached_core::adapters::{LoginStatus, ModeSpec, PROVIDERS, Provider};
use detached_core::backend::{Mode, Model, Setting, effort_label};
use detached_core::chat_settings::Preset;
use gpui_kit::{App, IntoElement, SharedString, Window};
use kernel::agents::Agents;
use kernel::calls::ChatAction;
use kernel::chat::cached_efforts;
use kernel::session::State;
use kernel::settings::Settings;
use kernel::ui_state;
use kit::Tone;
use kit::basis::small;
use kit::controls::{Item, Menu, icon_button, item, menu};
use kit::patterns::{agent, pick};

use super::super::ChatView;
use super::super::format::model_name;
use crate::chat::menu::context_percent;
use crate::chat::settings::WORKS;

/// Under this the context is not worth a word.
const CONTEXT_SHOWN: u64 = 70;
const CONTEXT_FULL: u64 = 85;
/// Models shown directly without an Older models submenu.
const SHORT_MODELS: usize = 6;
/// Recently picked models kept in the model menu per provider.
const RECENT_MODELS: usize = 3;

struct Chosen {
    provider: &'static Provider,
    mode: &'static ModeSpec,
    models: Vec<Model>,
    model: Option<String>,
    efforts: Vec<String>,
    effort: Option<String>,
}

/// Whether it is one of the two ways to work every agent has.
fn plain(mode: Mode) -> bool {
    WORKS.iter().any(|(works, ..)| works.mode() == mode)
}

fn how(mode: Mode) -> (&'static str, &'static str) {
    match mode {
        Mode::Auto => (WORKS[0].1, WORKS[0].2),
        Mode::Ask => (WORKS[1].1, WORKS[1].2),
        Mode::Full => ("Never asks", "runs everything without asking"),
        Mode::Edits => ("Edits by itself", "asks before commands"),
        Mode::Plan => (
            "Plans first",
            "shows a plan, changes nothing until you agree",
        ),
    }
}

fn id(kind: &str, value: &str) -> SharedString {
    format!("chat.{kind}.{value}").into()
}

fn recent_key(provider: &str) -> String {
    format!("chat.models.{provider}")
}

fn remember_model(provider: &str, value: &str, cx: &mut App) {
    let key = recent_key(provider);
    let mut recent: Vec<String> = ui_state::get(&key, cx).unwrap_or_default();
    recent.retain(|m| m != value);
    recent.insert(0, value.to_owned());
    recent.truncate(RECENT_MODELS);
    ui_state::set(&key, recent, cx);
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

    pub(super) fn model_button(&self, cx: &App) -> impl IntoElement + use<> {
        let chosen = self.chosen(cx);
        let model = model_name(chosen.model.as_deref(), &chosen.models);
        let tip = format!("{model}\n{}", self.account(chosen.provider, cx));
        let me = self.me.clone();
        agent("chat.agent", model, "").tip(tip).menu(move |cx| {
            me.upgrade()
                .map_or_else(Menu::default, |view| view.read(cx).model_menu(cx))
        })
    }

    pub(super) fn effort_button(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let chosen = self.chosen(cx);
        if chosen.efforts.is_empty() {
            return None;
        }
        let label = chosen
            .effort
            .as_deref()
            .map_or_else(|| "Effort".into(), effort_label);
        let tip = chosen.effort.as_deref().map_or_else(
            || "Effort".into(),
            |e| format!("Effort: {}", effort_label(e)),
        );
        let me = self.me.clone();
        Some(pick("chat.effort", label).tip(tip).menu(move |cx| {
            me.upgrade()
                .map_or_else(Menu::default, |view| view.read(cx).effort_menu(cx))
        }))
    }

    pub(super) fn how_button(&self, cx: &App) -> impl IntoElement + use<> {
        let mode = self.chosen(cx).mode;
        let (name, about) = how(mode.mode);
        let me = self.me.clone();
        pick("chat.mode", name)
            .tip(format!("{name} — {about}"))
            .menu(move |cx| {
                me.upgrade()
                    .map_or_else(Menu::default, |view| view.read(cx).how_menu(cx))
            })
    }

    fn how_menu(&self, cx: &App) -> Menu {
        let Chosen { provider, mode, .. } = self.chosen(cx);
        let row = |m: &ModeSpec| {
            let value = m.mode.as_str();
            let (name, about) = how(m.mode);
            let act = self.commands(move || ChatAction::Setting(Setting::Mode(value.into())));
            item(id("mode", value), name)
                .about(about)
                .checked(m.mode == mode.mode)
                .on_click(act)
        };
        let (two, finer): (Vec<_>, Vec<_>) = provider.modes.iter().partition(|m| plain(m.mode));
        let menu = two.into_iter().map(row).fold(menu(), Menu::item);
        match finer.is_empty() {
            true => menu,
            false => finer.into_iter().map(row).fold(menu.line(), Menu::item),
        }
    }

    fn effort_menu(&self, cx: &App) -> Menu {
        let chosen = self.chosen(cx);
        chosen.efforts.iter().fold(menu(), |menu, e| {
            let value = e.clone();
            let act = self.commands(move || ChatAction::Setting(Setting::Effort(value.clone())));
            menu.item(
                item(id("effort", e), effort_label(e))
                    .checked(chosen.effort.as_ref() == Some(e))
                    .on_click(act),
            )
        })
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

    fn model_item(
        &self,
        prefix: &str,
        m: &Model,
        current: Option<&Model>,
        tracks_auto: bool,
        provider: &'static str,
    ) -> Item {
        let value = m.value.clone();
        let act = self.picks(move |this, _, cx| {
            remember_model(provider, &value, cx);
            crate::chat::command(
                &this.session,
                ChatAction::Setting(Setting::Model(value.clone())),
                cx,
            );
        });
        let row = item(id(prefix, &m.value), m.label.clone())
            .checked(current == Some(m))
            .on_click(act);
        match tracks_auto && !m.auto {
            true => row.about("not on its own"),
            false => row,
        }
    }

    fn model_menu(&self, cx: &App) -> Menu {
        let chosen = self.chosen(cx);
        let chat = self.session.read(cx);
        // Only a provider that reports auto for some models is told apart by it.
        let tracks_auto = chosen.models.iter().any(|m| m.auto);
        let current = Model::find(&chosen.models, chosen.model.as_deref().unwrap_or("default"));
        let provider = chosen.provider.id;
        let mut out = menu();
        if chosen.models.len() <= SHORT_MODELS {
            for m in &chosen.models {
                out = out.item(self.model_item("model", m, current, tracks_auto, provider));
            }
        } else {
            let newest = Model::newest(&chosen.models);
            let recent: Vec<String> = ui_state::get(&recent_key(provider), cx).unwrap_or_default();
            for m in &chosen.models {
                let picked = recent.iter().take(RECENT_MODELS).any(|r| m.matches(r));
                if newest.contains(&m) || picked {
                    out = out.item(self.model_item("model", m, current, tracks_auto, provider));
                }
            }
            let older = chosen
                .models
                .iter()
                .fold(menu().search_over(SHORT_MODELS), |all, m| {
                    all.item(self.model_item("older", m, current, tracks_auto, provider))
                });
            out = out
                .line()
                .item(item("chat.models.older", "Older models").inside(older));
        }
        if chat.is_new(cx) {
            if !chosen.models.is_empty() {
                out = out.line();
            }
            out = out.item(
                item("chat.provider", "Agent")
                    .place(chosen.provider.name)
                    .inside(self.providers(cx)),
            );
        }
        out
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
        let part = context_percent(s).filter(|p| *p >= CONTEXT_SHOWN)?;
        Some(
            small(format!("Context {part}%")).tone(match part >= CONTEXT_FULL {
                true => Tone::Waits,
                false => Tone::Dim,
            }),
        )
    }
}
