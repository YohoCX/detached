//! Who sits in a run: the mode's people, what was chosen over them, and who stands in for an agent
//! that is off.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::debate;
use super::mode::{self, Depth, Mode, Seat, Stage, family, provider};
use super::run::{self, Preview, Start, unique};
use crate::adapters::{self, CLAUDE, CODEX, Config as AdapterConfig, PROVIDERS};
use crate::backend::{AgentChoice, Model};
use crate::chat_settings::Preset;
use crate::error::{Error, Result};
use crate::state::{AppState, Cancel};

/// Who takes part where the mode does not decide it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    #[serde(
        default,
        rename = "agent",
        skip_serializing_if = "AgentChoice::is_empty"
    )]
    pub all: AgentChoice,
    /// By a participant's name: `bugs`, `verifier`, `merge`.
    #[serde(default, rename = "agents", skip_serializing_if = "BTreeMap::is_empty")]
    pub each: BTreeMap<String, AgentChoice>,
}

impl Choice {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// What was chosen for `name`, then for all; a model goes only with its own agent.
    pub fn of(&self, name: &str) -> AgentChoice {
        let own = self.each.get(name).cloned().unwrap_or_default();
        let same = own.provider.is_none() || own.provider == self.all.provider;
        AgentChoice {
            model: (own.model).or_else(|| self.all.model.clone().filter(|_| same)),
            provider: own.provider.or_else(|| self.all.provider.clone()),
            effort: own.effort.or_else(|| self.all.effort.clone()),
        }
    }

    /// Without what was chosen for the agents that are off.
    pub fn on(mut self, cfg: &AdapterConfig) -> Self {
        for one in self.each.values_mut().chain([&mut self.all]) {
            if one.provider.as_ref().is_some_and(|p| cfg.on(p).is_err()) {
                *one = AgentChoice::default();
            }
        }
        self.each.retain(|_, one| !one.is_empty());
        self
    }

    /// What was chosen for `name`, over `seat`; an effort only where the model takes it.
    pub fn put(&self, name: &str, seat: &mut Seat, preset: &Preset) {
        let own = self.of(name);
        if let Some(p) = own.provider.filter(|p| *p != seat.provider) {
            seat.model = if p == CLAUDE.id { "default" } else { "" }.into();
            seat.provider = p;
        }
        if let Some(model) = own.model {
            seat.model = model;
        }
        if let Some(effort) = own.effort.filter(|e| takes(seat, e, preset)) {
            seat.effort = effort;
        }
        if !takes(seat, &seat.effort, preset) {
            seat.effort.clear();
        }
    }

    /// The same with the agent beside each model, as `m` seats them.
    pub(super) fn pinned(&self, m: &Mode) -> Self {
        let own = |(name, seat): (String, &Seat)| {
            let mut own = self.of(&name);
            if own.model.is_some() {
                own.provider = Some(seat.provider.clone());
            }
            (name, own)
        };
        Self {
            all: AgentChoice::default(),
            each: m.people().into_iter().map(own).collect(),
        }
    }

    /// Refuses an agent that is off or not installed, and a model or an effort it does not have.
    pub(super) fn check(&self, core: &AppState, m: &Mode, preset: &Preset) -> Result<()> {
        for (name, seat) in m.people() {
            let own = self.of(&name);
            if let Some(id) = &own.provider {
                adapters::installed_cli(core, debate::adapter_config(core).on(id)?)?;
            }
            let model = seat.model();
            let (p, on) = provider(&model);
            let no = |what: &str, asked: &str, all: Vec<&str>| {
                let (p, all) = (p.short_name, all.join(", "));
                let no = format!("{name}: {p} has no {what} {asked}: use {all}");
                Err(Error::Other(no))
            };
            let models = preset.models(p.id);
            if let Some(model) = &own.model
                && !models.is_empty()
                && Model::find(models, model).is_none()
            {
                return no("model", model, models.iter().map(|m| &*m.value).collect());
            }
            let efforts = preset.efforts_of(p.id, on);
            if let Some(effort) = self.each.get(&name).and_then(|c| c.effort.as_ref())
                && let Some(efforts) = efforts.filter(|all| !all.contains(effort))
            {
                if efforts.is_empty() {
                    let no = format!("{name}: {model} takes no effort");
                    return Err(Error::Other(no));
                }
                return no("effort", effort, efforts.iter().map(|e| &**e).collect());
            }
        }
        let nobody = |e: &&String| !m.people().iter().any(|(_, seat)| takes(seat, e, preset));
        match self.all.effort.as_ref().filter(nobody) {
            Some(e) => Err(Error::Other(format!("No participant takes effort {e}"))),
            None => Ok(()),
        }
    }
}

fn takes(seat: &Seat, effort: &str, preset: &Preset) -> bool {
    let model = seat.model();
    let (p, model) = provider(&model);
    preset.takes_effort(p.id, model, effort)
}

pub fn names(roster: &[Seat]) -> Vec<String> {
    let mut names = vec![];
    for seat in roster {
        names.push(unique(&names, &seat.role));
    }
    names
}

/// `m`'s finders at the depth and with the lenses `s` asks for.
fn roster(m: &mut Mode, s: &Start) {
    let sides = m.sides();
    let beside = |m: &Mode, role: &String| Seat {
        role: role.clone(),
        ..m.roster[0].clone()
    };
    if !sides && !s.lenses.is_empty() {
        let seat = |r: &String| m.roster.iter().find(|s| &s.role == r).cloned();
        m.roster = (s.lenses.iter())
            .map(|r| seat(r).unwrap_or_else(|| beside(m, r)))
            .collect();
    } else if !sides {
        m.roster.truncate(match s.depth {
            Depth::Quick => 1,
            Depth::Standard => 2,
            Depth::Deep => m.roster.len(),
        });
    }
    for role in &s.roles {
        if !m.roster.iter().any(|x| &x.role == role) {
            m.roster.push(beside(m, role));
        }
    }
    if s.depth == Depth::Deep {
        return;
    }
    for seat in &mut m.roster {
        seat.effort = s.depth.effort().into();
        if s.depth == Depth::Quick && !sides && seat.provider == CLAUDE.id {
            seat.model = "sonnet".into();
        }
    }
}

/// Seats `m` for `s`: its finders, its verifiers and one for each later stage. Sides of an argument
/// all sit at any depth; a depth below deep keeps one verifier, on another model than the finders'
/// when there is one. An agent that `cfg` has off leaves its place to Claude, or to the first that
/// is on.
pub(super) fn seat(m: &mut Mode, s: &Start, cfg: &AdapterConfig, preset: &Preset) {
    let who = s.who.clone().on(cfg);
    let first = PROVIDERS.into_iter().find(|p| cfg.shows(p));
    let first = first.unwrap_or(&CLAUDE);
    let on = |model: &str| provider(model).0.id == first.id || cfg.shows(provider(model).0);
    let usual = |model: &str| match first.id == CLAUDE.id {
        true => model.to_string(),
        false => first.id.to_string(),
    };

    debate::seat_mode(m, cfg);
    roster(m, s);
    for (name, seat) in names(&m.roster).iter().zip(&mut m.roster) {
        if !on(&seat.model()) {
            *seat = Seat::on(&seat.role, &usual("opus"), &seat.effort);
        }
        who.put(name, seat, preset);
    }

    m.verifiers.retain(|v| on(v));
    if s.codex && cfg.shows(&CODEX) {
        m.verifiers.insert(0, CODEX.id.into());
    }
    if m.verifiers.is_empty() && first.id != CLAUDE.id {
        m.verifiers.push(first.id.into());
    }
    let found: Vec<String> = m.roster.iter().map(|s| family(&s.model())).collect();
    let other = m.verifiers.iter().find(|v| !found.contains(&family(v)));
    let verifier = other.or(m.verifiers.first()).cloned();
    if let Some(v) = other.filter(|_| s.depth != Depth::Deep) {
        m.verifiers = vec![v.clone()];
    }

    let debate = m.debate();
    let later = m.graph.iter().filter_map(|stage| {
        let (role, model, or) = match stage {
            Stage::Merge => ("merge", &m.merge, "sonnet"),
            Stage::Verify => ("verifier", &verifier, "default"),
            Stage::Synthesize if debate => ("judge", &m.synthesizer, "opus"),
            Stage::Synthesize => ("synthesizer", &m.synthesizer, "opus"),
            Stage::Cluster => ("cluster", &m.cluster, "sonnet"),
            Stage::Rank => ("ranker", &m.rank, "opus"),
            Stage::Find | Stage::Rebut | Stage::Gate => return None,
        };
        let model = model.clone().filter(|m| on(m));
        let model = model.unwrap_or_else(|| usual(or));
        let mut seat = Seat::on(role, &model, s.depth.effort());
        who.put(role, &mut seat, preset);
        Some(seat)
    });
    m.later = later.collect();
    let own = who.of("verifier");
    if let Some(seat) = m.later.iter().find(|s| s.role == "verifier")
        && own.provider.or(own.model).is_some()
    {
        m.verifiers = vec![seat.model()];
    }
}

/// The mode of `s` with its people, whatever the subject's trust.
pub fn seated(core: &AppState, s: &Start) -> Result<Mode> {
    let mut m = mode::mode(core, Path::new(&s.repo), &s.mode)?;
    let preset = Preset::read(&core.get_settings());
    seat(&mut m, s, &debate::adapter_config(core), &preset);
    Ok(m)
}

impl Preview {
    /// The names of its finders.
    pub fn finders(&self) -> Vec<String> {
        let all = self.seats.iter().map(|s| s.role.clone());
        all.filter(|role| !mode::is_stage(role)).collect()
    }

    /// Itself, unless nothing starts with who was chosen.
    pub fn sound(self) -> std::result::Result<Self, String> {
        match self.fault {
            Some(why) => Err(why),
            None => Ok(self),
        }
    }
}

/// The preview of `s`, with who would take part.
pub fn preview(core: &AppState, s: &Start, cancel: &Cancel) -> Result<Preview> {
    let mut pv = run::look(core, s, cancel)?;
    let mut mode = mode::mode(core, Path::new(&s.repo), &s.mode)?;
    let mut limits = vec![];
    let made = debate::configure_mode(core, &mut mode, s, &pv, &mut limits);
    pv.fault = made.err().map(|e| e.to_string());
    let seat = |(role, seat): (_, &Seat)| Seat {
        role,
        ..seat.clone()
    };
    pv.seats = mode.people().into_iter().map(seat).collect();
    pv.limits = limits;
    Ok(pv)
}

#[cfg(test)]
mod tests;
