//! Who takes part: one line for everyone and one for each participant.

use std::rc::Rc;

use detached_core::backend::AgentChoice;
use detached_core::chat_settings::Preset;
use detached_core::council::mode::{Seat, provider};
use detached_core::council::seats::Choice;
use gpui_kit::{
    App, Context, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div,
};
use kernel::settings::Settings;
use kernel::ui_state;
use kit::basis::{column, row, small};
use kit::controls::{Button, button, field};
use kit::patterns::{Pick, agent};
use kit::tokens::space;
use kit::{TestSupportExt, Tone};

use super::super::super::mode_name;
use super::Form;
use super::steps::step;
use crate::who::{Chosen, OnPick, Picked, Who};

const AT: &str = "council.form.who";

fn name(of: &str) -> String {
    match of {
        "verifier" => "Verifies".into(),
        "merge" => "Merges repeats".into(),
        "judge" => "Decides".into(),
        "synthesizer" => "Sums up".into(),
        "cluster" => "Groups ideas".into(),
        "ranker" => "Ranks ideas".into(),
        role => mode_name(role),
    }
}

fn line(
    id: &str,
    title: String,
    beside: Option<Button>,
    picks: [Option<Pick>; 2],
) -> impl IntoElement + use<> {
    // A long name of a model gives way to who it is.
    let title = div().flex_none().max_w_1_2().truncate().child(small(title));
    row()
        .id(SharedString::from(format!("{AT}.{id}")))
        .test_support()
        .min_w_0()
        .child(title)
        .child(div().flex_1())
        .children(beside)
        .children(picks.into_iter().flatten())
}

impl Form {
    fn preset(&self, cx: &App) -> Preset {
        Settings::in_scope(cx, self.scope.id())
            .map(Preset::read)
            .unwrap_or_default()
    }

    fn who_key(&self) -> String {
        self.scope.id().ui_key("council.who", &[self.mode])
    }

    /// What was chosen for the mode the last time.
    pub(super) fn recall(&mut self, cx: &App) {
        self.who = ui_state::get(&self.who_key(), cx).unwrap_or_default();
    }

    /// The choice without the agents that were turned off since.
    pub(super) fn chosen(&self, cx: &App) -> Choice {
        let config = kernel::chat::provider_config_in(self.scope.id(), cx);
        self.who.clone().on(&config)
    }

    fn choose(&mut self, who: Choice, cx: &mut Context<Self>) {
        match who.is_empty() {
            true => ui_state::remove(&self.who_key(), cx),
            false => ui_state::set(&self.who_key(), &who, cx),
        }
        self.who = who;
        self.look(cx);
    }

    /// `picked` over an agent `of`, for the participant `name` or for everyone.
    fn pick(&mut self, name: Option<&str>, of: &str, picked: Picked, cx: &mut Context<Self>) {
        let (mut who, preset) = (self.who.clone(), self.preset(cx));
        let effort = matches!(picked, Picked::Effort(_));
        let put = |own: &mut AgentChoice| match &picked {
            Picked::Effort(effort) => own.effort = Some(effort.clone()),
            Picked::Model(model) => {
                let takes = |e: &String| preset.takes_effort(of, Some(model), e);
                own.effort = own.effort.take().filter(takes);
                (own.provider, own.model) = (Some(of.into()), Some(model.clone()));
            }
            // An effort was chosen for the agent that goes.
            Picked::Agent(p) => {
                *own = AgentChoice {
                    provider: Some(p.id.into()),
                    model: Chosen::usual(p, None, &preset).model,
                    effort: None,
                }
            }
        };
        match name {
            Some(name) => put(who.each.entry(name.into()).or_default()),
            None => {
                put(&mut who.all);
                for own in who.each.values_mut() {
                    put(own);
                    match effort {
                        true => own.effort = None,
                        false => (own.provider, own.model) = (None, None),
                    }
                }
                who.each.retain(|_, own| !own.is_empty());
            }
        }
        self.choose(who, cx);
    }

    /// The menus over `chosen`, for the participant `name` or for everyone.
    fn menus(
        &self,
        name: Option<&str>,
        chosen: Chosen,
        preset: &Preset,
        cx: &Context<Self>,
    ) -> Rc<Who> {
        let limits = self.quota.read(cx).value.as_ref();
        let limits = limits.map_or_else(Vec::new, |all| all.current(chosen.provider.id).to_vec());
        let (form, of) = (cx.weak_entity(), chosen.provider.id);
        let own = name.map(String::from);
        let on_pick: OnPick = Rc::new(move |picked, _, cx| {
            let pick =
                |f: &mut Self, cx: &mut Context<Self>| f.pick(own.as_deref(), of, picked, cx);
            form.update(cx, pick).ok();
        });
        let at = format!("{AT}.{}", name.unwrap_or("all"));
        Who::listed(at, self.scope.id(), chosen, preset, limits, on_pick)
    }

    fn everyone(
        &self,
        seats: &[Seat],
        who: &Choice,
        preset: &Preset,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let all = who.all.clone();
        let first = all
            .provider
            .as_deref()
            .or(Some(&*seats.first()?.provider))?;
        let own = all.provider.is_some();
        let chosen = Chosen {
            provider: provider(first).0,
            // An empty name is no model of the list.
            model: all.model.or((!own).then(String::new)),
            effort: all.effort,
        };
        let usual = (!who.is_empty()).then(|| {
            let usual = button("council.form.who.usual", "Back to usual").quiet();
            usual.on_click(cx.listener(|f, _, _, cx| f.choose(Choice::default(), cx)))
        });
        let who = self.menus(None, chosen, preset, cx);
        let model = match own {
            true => who.model_button(cx),
            false => {
                let who = who.clone();
                agent(format!("{AT}.all.agent"), "As usual", "")
                    .tip("One agent and model for everyone")
                    .menu(move |cx| who.menu(cx))
            }
        };
        let mut efforts: Vec<String> = vec![];
        for seat in seats {
            let model = Some(&*seat.model).filter(|m| !m.is_empty());
            for e in preset.efforts_of(&seat.provider, model).unwrap_or_default() {
                if !efforts.contains(e) {
                    efforts.push(e.clone());
                }
            }
        }
        let picks = [Some(model), who.efforts_button(efforts)];
        Some(line("all", "Everyone".into(), usual, picks))
    }

    pub(super) fn people(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (preset, who) = (self.preset(cx), self.chosen(cx));
        let step = step("council.form.step.3", "Who works");
        let lines = column().min_w_0().gap(space::XS / 2.);
        let seats = self.seats.as_ref().filter(|(of, _)| *of == self.mode);
        let lines = match seats.or(self.seats.as_ref().filter(|_| !self.checked)) {
            None if self.checked => lines,
            None => lines.child(small("Checking…").faint()),
            Some((_, seats)) if seats.is_empty() => {
                let words = "The Detached on this machine is older and picks who takes part itself";
                let words = small(words).dim().wraps();
                lines.child(
                    div()
                        .id("council.form.who.older")
                        .test_support()
                        .child(words),
                )
            }
            Some((_, seats)) => {
                let mut seats = seats.clone();
                // The preview has put them already, and may have seated others for those that cannot
                // run here.
                for seat in seats.iter_mut().filter(|_| !self.checked) {
                    who.put(&seat.role.clone(), seat, &preset);
                }
                let everyone = self.everyone(&seats, &who, &preset, cx);
                let each = seats.into_iter().map(|seat| {
                    let role = seat.role;
                    let chosen = Chosen {
                        provider: provider(&seat.provider).0,
                        model: Some(seat.model).filter(|m| !m.is_empty()),
                        effort: Some(seat.effort),
                    };
                    let who = self.menus(Some(&role), chosen, &preset, cx);
                    let picks = [Some(who.model_button(cx)), who.effort_button()];
                    line(&role, name(&role), None, picks)
                });
                lines.children(everyone).children(each)
            }
        };
        let looked = self.preview.as_ref().and_then(|p| p.as_ref().ok());
        let limits = looked.into_iter().flat_map(|p| &p.limits);
        let limits = limits.map(|l| small(l.clone()).tone(Tone::Waits).wraps());
        let fault = looked.and_then(|p| p.fault.clone()).map(|why| {
            div()
                .id("council.form.who.fault")
                .test_support()
                .aria_label(why.clone())
                .child(small(why).tone(Tone::Bad).wraps())
        });
        step.child(lines)
            .children(fault)
            .children(limits)
            .child(self.budget_field(cx))
    }

    fn budget_field(&self, cx: &App) -> impl IntoElement + use<> {
        let fault = self.budget_of(cx).err().map(|e| {
            div()
                .id("council.form.budget.error")
                .test_support()
                .aria_label(e.clone())
                .child(small(e).tone(Tone::Bad).wraps())
        });
        let budget = field("council.form.budget.text", &self.budget, "Budget");
        column()
            .gap(space::XS)
            .child(div().id("council.form.budget").test_support().child(budget))
            .children(fault)
    }
}
