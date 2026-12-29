//! New missions: the agent they start with, each agent's own model and effort, how they work.

use detached_core::adapters::Provider;
use detached_core::backend::{Mode, effort_label};
use detached_core::chat_settings::{Preset, PresetEdit, SecondOpinion, Works};
use detached_core::settings::WorkLimit;
use gpui_kit::{AnyView, App, Context, IntoElement, ParentElement, Render, SharedString, Window};
use kernel::calls::{Scope, SettingsEdit};
use kernel::chat::providers_in;
use kernel::settings::Settings;
use kit::controls::{segmented, select};
use kit::patterns::{empty, setting, settings, settings_page};

use crate::settings::{locked, whose};
use crate::who::models_by_use;

pub(super) const WORKS: [(Works, &str, &str); 2] = [
    (
        Works::OnItsOwn,
        Works::OnItsOwn.mode().name(),
        "asks only before what is dangerous",
    ),
    (
        Works::StepByStep,
        Works::StepByStep.mode().name(),
        "asks before each change and command",
    ),
];

pub(super) fn about(mode: Mode) -> &'static str {
    match mode {
        Mode::Auto => WORKS[0].2,
        Mode::Ask => WORKS[1].2,
        Mode::Full => "runs everything without asking",
        Mode::Edits => "asks before commands",
        Mode::Plan => "shows a plan, changes nothing until you agree",
    }
}

const OPINIONS: [(SecondOpinion, &str, &str); 3] = [
    (
        SecondOpinion::BigChanges,
        "Big changes",
        "A Council reviews large work, data, access and money",
    ),
    (
        SecondOpinion::Always,
        "Always",
        "A Council reviews all work before it is called ready",
    ),
    (
        SecondOpinion::Off,
        "Off",
        "No Council reviews the work by itself",
    ),
];

struct Page(Scope);

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    crate::settings::shows_settings(Page, cx)
}

fn save(scope: &Scope, edit: PresetEdit, cx: &mut App) {
    crate::settings::save(scope, SettingsEdit::NewMissions(edit), cx);
}

/// "Default", then `listed`, then `saved` when the list does not have it; and where `saved` is.
fn options(
    listed: impl IntoIterator<Item = (String, String)>,
    saved: Option<&str>,
) -> (Vec<(Option<String>, SharedString)>, usize) {
    let mut options = vec![(None, "Default".into())];
    options.extend((listed.into_iter()).map(|(value, label)| (Some(value), label.into())));
    let at = (options.iter().position(|o| o.0.as_deref() == saved)).unwrap_or_else(|| {
        let saved = saved.unwrap_or_default().to_string();
        options.push((Some(saved.clone()), saved.into()));
        options.len() - 1
    });
    (options, at)
}

fn agent(
    p: &'static Provider,
    preset: &Preset,
    scope: &Scope,
    cx: &App,
) -> impl IntoElement + use<> {
    let locked = locked(scope).is_some();
    let id = |key: &str| SharedString::from(format!("chat.defaults.{}.{key}", p.id));
    let saved = preset.providers.get(p.id);
    let model = saved.and_then(|c| c.model.as_deref());
    let effort = saved.and_then(|c| c.effort.as_deref());
    let (near, older) = models_by_use(p.id, preset.models(p.id), cx);
    let listed = near
        .into_iter()
        .chain(older)
        .filter(|m| m.value != "default");
    let (models, model_at) = options(listed.map(|m| (m.value.clone(), m.label.clone())), model);
    let listed = preset.efforts_of(p.id, model).unwrap_or_default();
    let (levels, level_at) = options(listed.iter().map(|e| (e.clone(), effort_label(e))), effort);
    let names =
        |of: &[(Option<String>, SharedString)]| of.iter().map(|o| o.1.clone()).collect::<Vec<_>>();
    let on = scope.clone();
    let pick_model = select(id("model"), "Model", names(&models))
        .picked(model_at)
        .disabled(locked)
        .on_pick(move |n, _, cx| {
            let (provider, model) = (p.id.into(), models[n].0.clone());
            save(&on, PresetEdit::Model { provider, model }, cx);
        });
    let on = scope.clone();
    let pick_effort = select(id("effort"), "Effort", names(&levels))
        .picked(level_at)
        .disabled(locked)
        .on_pick(move |n, _, cx| {
            let (provider, effort) = (p.id.into(), levels[n].0.clone());
            save(&on, PresetEdit::Effort { provider, effort }, cx);
        });
    let row = setting(id("model.row"), "Model").control(pick_model);
    let row = match preset.models(p.id).is_empty() {
        true => row.about("Its models are listed after its first mission"),
        false => row,
    };
    settings()
        .title(p.name)
        .child(row)
        .child(setting(id("effort.row"), "Effort").control(pick_effort))
}

fn second_opinion(preset: &Preset, limit: WorkLimit, scope: &Scope) -> impl IntoElement + use<> {
    let at = (OPINIONS.iter().position(|o| o.0 == preset.second_opinion)).unwrap_or(0);
    let off = limit == WorkLimit::None;
    let on = scope.clone();
    let about = match off {
        true => "Councils are set to None in Limits and prices",
        false => OPINIONS[at].2,
    };
    let pick = segmented(
        "chat.defaults.opinion",
        "Second opinion",
        OPINIONS.map(|o| o.1),
    )
    .picked(at)
    .disabled(off || locked(scope).is_some())
    .on_pick(move |n, _, cx| save(&on, PresetEdit::SecondOpinion(OPINIONS[n].0), cx));
    setting("chat.defaults.opinion.row", "Second opinion")
        .about(about)
        .control(pick)
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scope = &self.0;
        let page = settings_page("settings.chat", "New missions", []).children(whose(
            "settings.chat.host",
            scope,
            cx,
        ));
        let shown = providers_in(scope.id(), cx);
        if shown.is_empty() {
            return page.child(empty("Turn an agent on in Installed agents"));
        }
        let saved = Settings::in_scope(cx, scope.id());
        let preset = saved.map_or_else(Preset::default, Preset::read);
        let limit = saved.map_or(WorkLimit::NoLimit, WorkLimit::read);
        let locked = locked(scope).is_some();
        let at = (shown.iter().position(|p| p.id == preset.provider)).unwrap_or(0);
        let works = preset.works(shown[at].id);
        let ids: Vec<_> = shown.iter().map(|p| p.id).collect();
        let on = scope.clone();
        let first = select(
            "chat.defaults.provider",
            "Agent",
            shown.iter().map(|p| p.name),
        )
        .picked(at)
        .disabled(locked)
        .on_pick(move |n, _, cx| save(&on, PresetEdit::Provider(ids[n].into()), cx));
        let works_at = WORKS.iter().position(|w| w.0 == works).unwrap_or(0);
        let on = scope.clone();
        let how = segmented("chat.defaults.works", "Works", WORKS.map(|w| w.1))
            .picked(works_at)
            .disabled(locked)
            .on_pick(move |n, _, cx| save(&on, PresetEdit::Works(WORKS[n].0), cx));
        // A finer mode kept from earlier is neither of the two: it is called by its name.
        let mode = (preset.providers.get(shown[at].id))
            .and_then(|c| Mode::parse(c.mode.as_deref()?))
            .unwrap_or(works.mode());
        let about = match mode == works.mode() {
            true => kit::fmt::capitalize(about(mode)),
            false => format!("{}: {}", mode.name(), about(mode)),
        };
        page.child(
            settings()
                .child(
                    setting("chat.defaults.provider.row", "Agent")
                        .about("A new mission starts with it")
                        .control(first),
                )
                .child(
                    setting("chat.defaults.works.row", "Works")
                        .about(about)
                        .control(how),
                )
                .child(second_opinion(&preset, limit, scope)),
        )
        .children(shown.into_iter().map(|p| agent(p, &preset, scope, cx)))
    }
}
