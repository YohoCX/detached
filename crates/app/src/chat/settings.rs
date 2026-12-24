//! New missions: the agent they start with, each agent's own model and effort, how they work.

use detached_core::adapters::Provider;
use detached_core::backend::{Model, effort_label};
use detached_core::chat_settings::{Preset, SecondOpinion, Works};
use detached_core::settings::WorkLimit;
use gpui_kit::{AnyView, App, Context, IntoElement, ParentElement, Render, SharedString, Window};
use kernel::settings::Settings;
use kit::controls::{segmented, select};
use kit::patterns::{empty, setting, settings, settings_page};

pub(super) const WORKS: [(Works, &str, &str); 2] = [
    (
        Works::OnItsOwn,
        "On its own",
        "asks only before what is dangerous",
    ),
    (
        Works::StepByStep,
        "Step by step",
        "asks before each change and command",
    ),
];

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

struct Page;

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    crate::settings::shows_settings(Page, cx)
}

fn save(cx: &mut App, edit: impl FnOnce(&mut Preset) + Send + 'static) {
    crate::settings::save(cx, |core| Preset::save(core, edit).map(drop));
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

/// The efforts of `model`, or the agent's when its models name none.
fn efforts<'a>(preset: &'a Preset, id: &str, model: Option<&str>) -> &'a [String] {
    let models = preset.models(id);
    if models.iter().all(|m| m.efforts.is_empty()) {
        return preset.efforts(id);
    }
    Model::find(models, model.unwrap_or("default")).map_or(&[], |m| &m.efforts)
}

fn agent(p: &'static Provider, preset: &Preset) -> impl IntoElement + use<> {
    let id = |key: &str| SharedString::from(format!("chat.defaults.{}.{key}", p.id));
    let saved = preset.providers.get(p.id);
    let model = saved.and_then(|c| c.model.as_deref());
    let effort = saved.and_then(|c| c.effort.as_deref());
    let listed = preset.models(p.id).iter().filter(|m| m.value != "default");
    let (models, model_at) = options(listed.map(|m| (m.value.clone(), m.label.clone())), model);
    let listed = efforts(preset, p.id, model);
    let (levels, level_at) = options(listed.iter().map(|e| (e.clone(), effort_label(e))), effort);
    let names =
        |of: &[(Option<String>, SharedString)]| of.iter().map(|o| o.1.clone()).collect::<Vec<_>>();
    let pick_model = select(id("model"), "Model", names(&models))
        .picked(model_at)
        .on_pick(move |n, _, cx| {
            let model = models[n].0.clone();
            save(cx, move |preset| {
                let known = efforts(preset, p.id, model.as_deref()).to_vec();
                let choices = preset.choices(p.id);
                choices
                    .effort
                    .take_if(|e| !known.is_empty() && !known.contains(e));
                choices.model = model;
            });
        });
    let pick_effort = select(id("effort"), "Effort", names(&levels))
        .picked(level_at)
        .on_pick(move |n, _, cx| {
            let effort = levels[n].0.clone();
            save(cx, move |preset| preset.choices(p.id).effort = effort);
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

fn second_opinion(preset: &Preset, cx: &App) -> impl IntoElement + use<> {
    let at = (OPINIONS.iter().position(|o| o.0 == preset.second_opinion)).unwrap_or(0);
    let off = WorkLimit::read(Settings::get(cx)) == WorkLimit::None;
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
    .disabled(off)
    .on_pick(|n, _, cx| save(cx, move |preset| preset.second_opinion = OPINIONS[n].0));
    setting("chat.defaults.opinion.row", "Second opinion")
        .about(about)
        .control(pick)
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = settings_page("settings.chat", "New missions", []);
        let shown = super::providers(cx);
        if shown.is_empty() {
            return page.child(empty("Turn an agent on in Installed agents"));
        }
        let preset = Preset::read(Settings::get(cx));
        let at = (shown.iter().position(|p| p.id == preset.provider)).unwrap_or(0);
        let works = preset.works(shown[at].id);
        let ids: Vec<_> = shown.iter().map(|p| p.id).collect();
        let first = select(
            "chat.defaults.provider",
            "Agent",
            shown.iter().map(|p| p.name),
        )
        .picked(at)
        .on_pick(move |n, _, cx| {
            let id = ids[n];
            save(cx, move |preset| preset.provider = id.into());
        });
        let works_at = WORKS.iter().position(|w| w.0 == works).unwrap_or(0);
        let how = segmented("chat.defaults.works", "Works", WORKS.map(|w| w.1))
            .picked(works_at)
            .on_pick(|n, _, cx| save(cx, move |preset| preset.set_works(WORKS[n].0)));
        let about = kit::fmt::capitalize(WORKS[works_at].2);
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
                .child(second_opinion(&preset, cx)),
        )
        .children(shown.into_iter().map(|p| agent(p, &preset)))
    }
}
