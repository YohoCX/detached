//! Who answers: the agent, its model and its effort, as a person picks them for a chat or for new
//! work.

use std::rc::Rc;

use detached_core::adapters::Provider;
use detached_core::backend::{Account, Limit, Model, effort_label, model_label};
use detached_core::chat_settings::Preset;
use gpui_kit::{App, SharedString, Window};
use kernel::agents::Agents;
use kernel::calls::ScopeId;
use kernel::ui_state;
use kit::controls::{Item, Menu, item, menu};
use kit::patterns::{Pick, agent, pick};

use crate::util::now;
use crate::{settings, usage};

/// Models shown directly without an Older models submenu.
const SHORT_MODELS: usize = 6;
/// Recently picked models kept in the model menu per provider.
const RECENT_MODELS: usize = 3;

pub(crate) enum Picked {
    Agent(&'static Provider),
    Model(String),
    Effort(String),
}

pub(crate) type OnPick = Rc<dyn Fn(Picked, &mut Window, &mut App)>;

/// An agent with its model and effort; none is the agent's own.
#[derive(Clone)]
pub(crate) struct Chosen {
    pub provider: &'static Provider,
    pub model: Option<String>,
    pub effort: Option<String>,
}

impl Chosen {
    /// `provider` with `model`, or its usual one, at the usual effort.
    pub fn usual(provider: &'static Provider, model: Option<String>, preset: &Preset) -> Self {
        let own = || preset.providers.get(provider.id)?.model.clone();
        let model = model.or_else(own);
        let effort = preset.usual_effort(provider.id, model.as_deref());
        Self {
            provider,
            model,
            effort,
        }
    }
}

/// Whether another agent can answer instead.
pub(crate) enum Others {
    Never,
    /// Not until it is done.
    Later,
    /// With what the change means, if anything.
    Now(Option<&'static str>),
}

pub(crate) struct Who {
    /// What the ids of its controls begin with.
    pub at: SharedString,
    pub scope: ScopeId,
    pub provider: &'static Provider,
    pub models: Vec<Model>,
    pub model: Option<String>,
    pub efforts: Vec<String>,
    pub effort: Option<String>,
    pub account: Option<Account>,
    pub limits: Vec<Limit>,
    pub others: Others,
    pub on_pick: OnPick,
}

/// What a picker calls the model an agent would answer with.
pub(crate) fn model_name(model: Option<&str>, models: &[Model]) -> String {
    model
        .filter(|m| *m != "default")
        .map_or("Default model".into(), |m| model_label(m, models))
}

fn recent(provider: &str) -> String {
    format!("chat.models.{provider}")
}

fn remember(provider: &str, model: &str, cx: &mut App) {
    let key = recent(provider);
    let mut all: Vec<String> = ui_state::get(&key, cx).unwrap_or_default();
    all.retain(|m| m != model);
    all.insert(0, model.to_owned());
    all.truncate(RECENT_MODELS);
    ui_state::set(&key, all, cx);
}

/// The newest and the recently picked of `models`, and the others when they are many.
pub(crate) fn models_by_use<'a>(
    provider: &str,
    models: &'a [Model],
    cx: &App,
) -> (Vec<&'a Model>, Vec<&'a Model>) {
    if models.len() <= SHORT_MODELS {
        return (models.iter().collect(), vec![]);
    }
    let newest = Model::newest(models);
    let recent: Vec<String> = ui_state::get(&recent(provider), cx).unwrap_or_default();
    models
        .iter()
        .partition(|m| newest.contains(m) || recent.iter().any(|r| m.matches(r)))
}

impl Who {
    /// `chosen` among what the settings last heard of its agent.
    pub fn listed(
        at: impl Into<SharedString>,
        scope: &ScopeId,
        chosen: Chosen,
        preset: &Preset,
        limits: Vec<Limit>,
        on_pick: OnPick,
    ) -> Rc<Self> {
        let Chosen {
            provider,
            model,
            effort,
        } = chosen;
        let efforts = preset.efforts_of(provider.id, model.as_deref());
        let saved = preset.providers.get(provider.id);
        Rc::new(Self {
            at: at.into(),
            scope: scope.clone(),
            provider,
            models: preset.models(provider.id).to_vec(),
            efforts: efforts.unwrap_or_default().to_vec(),
            model,
            effort,
            account: saved.and_then(|c| c.account.clone()),
            limits,
            others: Others::Now(None),
            on_pick,
        })
    }

    fn id(&self, kind: &str, value: &str) -> SharedString {
        format!("{}.{kind}.{value}", self.at).into()
    }

    fn known(&self) -> Option<&Model> {
        Model::find(&self.models, self.model.as_deref().unwrap_or("default"))
    }

    /// The agent, its plan and whose it is.
    fn whose(&self) -> String {
        let account = self.account.as_ref();
        let mut parts = vec![self.provider.name.to_owned()];
        parts.extend(account.map(|a| a.plan.clone()));
        parts.extend(account.and_then(|a| a.email.clone()));
        parts.join(", ")
    }

    fn left(&self, cx: &App) -> Option<String> {
        if !kernel::session::limits::supported(self.provider, &self.scope, cx) {
            return None;
        }
        let model = self.known().and_then(|m| m.resolved.as_deref());
        let model = model.or(self.model.as_deref());
        let left = usage::left(self.provider.short_name, &self.limits, &[model], now())?;
        Some(left.line)
    }

    pub fn model_button(self: &Rc<Self>, cx: &App) -> Pick {
        let name = model_name(self.model.as_deref(), &self.models);
        let mut tip = format!("{name}\n{}", self.whose());
        if let Some(left) = self.left(cx) {
            tip += &format!("\n{left}");
        }
        let who = self.clone();
        agent(format!("{}.agent", self.at), name, "")
            .tip(tip)
            .menu(move |cx| who.menu(cx))
    }

    pub fn effort_button(self: &Rc<Self>) -> Option<Pick> {
        self.efforts_button(self.efforts.clone())
    }

    /// The same over `efforts`, where the model alone does not say them.
    pub fn efforts_button(self: &Rc<Self>, efforts: Vec<String>) -> Option<Pick> {
        if efforts.is_empty() {
            return None;
        }
        let effort = self.effort.as_deref().map(effort_label);
        let tip = match &effort {
            Some(effort) => format!("Effort: {effort}"),
            None => "Effort".into(),
        };
        let who = self.clone();
        let face = pick(
            format!("{}.effort", self.at),
            effort.unwrap_or_else(|| "Effort".into()),
        );
        Some(face.firm().tip(tip).menu(move |_| {
            efforts.iter().fold(menu(), |menu, e| {
                let (who, value) = (who.clone(), e.clone());
                menu.item(
                    item(who.id("effort", e), effort_label(e))
                        .checked(who.effort.as_ref() == Some(e))
                        .on_click(move |window, cx| {
                            (who.on_pick)(Picked::Effort(value.clone()), window, cx)
                        }),
                )
            })
        }))
    }

    fn model_item(self: &Rc<Self>, kind: &str, m: &Model) -> Item {
        let (who, value) = (self.clone(), m.value.clone());
        let row = item(self.id(kind, &m.value), m.label.clone())
            .checked(self.known() == Some(m))
            .on_click(move |window, cx| {
                remember(who.provider.id, &value, cx);
                (who.on_pick)(Picked::Model(value.clone()), window, cx);
            });
        // Only a provider that reports auto for some models is told apart by it.
        match !m.auto && self.models.iter().any(|m| m.auto) {
            true => row.about("not on its own"),
            false => row,
        }
    }

    pub fn menu(self: &Rc<Self>, cx: &mut App) -> Menu {
        let (near, older) = models_by_use(self.provider.id, &self.models, cx);
        let mut out =
            (near.into_iter()).fold(menu(), |out, m| out.item(self.model_item("model", m)));
        if !older.is_empty() {
            let all = self.models.iter();
            let all = all.fold(menu().search_over(SHORT_MODELS), |all, m| {
                all.item(self.model_item("older", m))
            });
            let older = item(format!("{}.models.older", self.at), "Older models");
            out = out.line().item(older.inside(all));
        }
        let agent = item(format!("{}.provider", self.at), "Agent").place(self.provider.name);
        let agent = match self.others {
            Others::Never => None,
            Others::Later => Some(agent.off(Some("Can be changed once it is done"))),
            Others::Now(means) => Some(agent.inside(self.agents(means, cx))),
        };
        if let Some(agent) = agent {
            if !self.models.is_empty() {
                out = out.line();
            }
            out = out.item(agent);
        }
        match self.left(cx) {
            Some(left) => out.group(left),
            None => out,
        }
    }

    fn agents(self: &Rc<Self>, means: Option<&'static str>, cx: &mut App) -> Menu {
        let agents = Agents::in_scope(cx, &self.scope);
        let agents = agents.read(cx);
        let config = kernel::chat::provider_config_in(&self.scope, cx);
        let rows = agents.rows.iter().map(|r| {
            let p = r.provider;
            if !config.shows(p) && r.cli.is_some() {
                let scope = self.scope.clone();
                return item(self.id("provider", p.id), format!("Turn on {}", p.name))
                    .on_click(move |_, cx| settings::turn_on(&scope, p, cx));
            }
            let row = item(self.id("provider", p.id), p.name).checked(p.id == self.provider.id);
            let off = agents.hindrance(p, &config).map(|h| h.short());
            let who = self.clone();
            row.grey(off)
                .on_click(move |window, cx| (who.on_pick)(Picked::Agent(p), window, cx))
        });
        let manage = item(format!("{}.agents", self.at), "Manage agents")
            .on_click(|_, cx| settings::open(cx, "agents"));
        let head = means.map_or_else(menu, |means| menu().group(means));
        rows.fold(head, Menu::item).line().item(manage)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::adapters::{Config, PROVIDERS};
    use detached_core::git::testutil::Sandbox;
    use gpui_kit::TestAppContext;
    use kernel::calls::{Machine, ScopeId};

    use super::*;

    #[gpui_kit::test]
    fn remote_unloaded_agents_are_marked_checking(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let Sandbox { dir: _dir, state } = Sandbox::new();
        cx.update(|cx| {
            kernel::init(Arc::new(state), cx);
            let remote = ScopeId {
                machine: Machine::Host("studio".into()),
                workspace: "w1".into(),
            };
            let agents = Agents::in_scope(cx, &remote);
            let agents = agents.read(cx);
            assert!(!agents.loaded());
            let mut config = Config::default();
            for p in PROVIDERS {
                config.set_enabled(p, true);
            }
            for p in PROVIDERS {
                assert_eq!(
                    agents.hindrance(p, &config).map(|h| h.short()),
                    Some("checking"),
                    "{}",
                    p.id
                );
            }
        });
    }
}
