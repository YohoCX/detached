use detached_core::adapters::Provider;
use detached_core::backend::{Model, effort_label};
use detached_core::chat_settings::Preset;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::IndexPath;
use gpui_kit::component::select::{Select, SelectEvent, SelectItem, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, Div, ElementId, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::{blocking, settings::Settings};

use ui::page::{Opt, Pick, card, error, item, layout, muted, primary, select};
use ui::{TAB_TITLE, radius, space, theme};

const DEFAULT_MODE_ABOUT: &str = "Uses the provider's default permission mode";

fn tip_element(tip: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
}

#[derive(Clone)]
struct ModeOpt {
    value: String,
    label: SharedString,
    about: SharedString,
}

impl SelectItem for ModeOpt {
    type Value = String;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &String {
        &self.value
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let id = SharedString::from(format!("option:{}", self.label));
        let about = self.about.clone();
        div()
            .id(id)
            .w_full()
            .test_support()
            .aria_description(about.clone())
            .tooltip(move |window, cx| tip_element(about.clone(), window, cx))
            .child(self.label.clone())
    }
}

type ModePick = Entity<SelectState<Vec<ModeOpt>>>;

pub(super) fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Page::new(window, cx)).into()
}

struct Page {
    provider: Pick<&'static str>,
    saved_provider: Option<&'static str>,
    fields: Vec<Fields>,
    saving: bool,
    error: Option<String>,
    _subs: [Subscription; 2],
}

/// A provider's model, effort and mode; an empty value is the provider's default.
struct Fields {
    p: &'static Provider,
    picks: [Pick; 2],
    mode: ModePick,
    saved: [String; 3],
    _picks: Vec<Subscription>,
}

/// "Provider default", then `listed`, then `saved` when the list does not have it; and where
/// `saved` is.
fn options(
    listed: impl IntoIterator<Item = (String, String)>,
    saved: &str,
) -> (Vec<Opt<String>>, usize) {
    let mut opts = vec![Opt(String::new(), "Provider default".into())];
    opts.extend(listed.into_iter().map(|(v, l)| Opt(v, l.into())));
    let at = opts.iter().position(|o| o.0 == saved).unwrap_or_else(|| {
        opts.push(Opt(saved.into(), saved.to_string().into()));
        opts.len() - 1
    });
    (opts, at)
}

fn mode_options(p: &Provider, saved: &str) -> (Vec<ModeOpt>, usize) {
    let mut opts = vec![ModeOpt {
        value: String::new(),
        label: "Provider default".into(),
        about: DEFAULT_MODE_ABOUT.into(),
    }];
    opts.extend(p.modes.iter().map(|m| ModeOpt {
        value: m.mode.as_str().to_string(),
        label: m.mode.label().into(),
        about: m.about.into(),
    }));
    let at = opts
        .iter()
        .position(|o| o.value == saved)
        .unwrap_or_else(|| {
            opts.push(ModeOpt {
                value: saved.into(),
                label: saved.to_string().into(),
                about: DEFAULT_MODE_ABOUT.into(),
            });
            opts.len() - 1
        });
    (opts, at)
}

fn mode_select(pick: &ModePick, id: impl Into<ElementId>, cx: &App) -> Stateful<Div> {
    let select = Select::new(pick)
        .id(id)
        .h(theme::chat::option())
        .px(space::MD)
        .bg(theme(cx).input)
        .rounded(radius::ITEM);
    ui::key_hints::hint_select(select, pick)
}

fn value(pick: &Pick, cx: &App) -> String {
    pick.read(cx).selected_value().cloned().unwrap_or_default()
}

impl Fields {
    fn new(
        p: &'static Provider,
        preset: &Preset,
        window: &mut Window,
        cx: &mut Context<Page>,
    ) -> Self {
        let choices = preset.providers.get(p.id).cloned().unwrap_or_default();
        let saved = [choices.model, choices.effort, choices.mode].map(Option::unwrap_or_default);
        let models = preset.models(p.id);
        let opts = [
            model_options(models, &saved[0]),
            efforts(models, preset.efforts(p.id), &saved[0], &saved[1]),
        ];
        let picks = opts.map(|(opts, at)| {
            cx.new(|cx| SelectState::new(opts, Some(IndexPath::new(at)), window, cx))
        });
        let (modes, mode_at) = mode_options(p, &saved[2]);
        let mode = cx.new(|cx| SelectState::new(modes, Some(IndexPath::new(mode_at)), window, cx));
        let id = p.id;
        let changed =
            move |page: &mut Page, model: bool, window: &mut Window, cx: &mut Context<Page>| {
                if let Some(f) = page.fields.iter().find(|f| f.p.id == id).filter(|_| model) {
                    let preset = Preset::read(Settings::get(cx));
                    let (opts, _) = efforts(
                        preset.models(id),
                        preset.efforts(id),
                        &value(&f.picks[0], cx),
                        &f.saved[1],
                    );
                    f.picks[1].update(cx, |s, cx| {
                        s.set_items(opts, window, cx);
                        if s.selected_value().is_none() {
                            s.set_selected_index(Some(IndexPath::new(0)), window, cx);
                        }
                    });
                }
                cx.notify();
            };
        let mut _picks: Vec<Subscription> = picks
            .iter()
            .enumerate()
            .map(|(k, pick)| {
                cx.subscribe_in(
                    pick,
                    window,
                    move |page, _, _: &SelectEvent<Vec<Opt<String>>>, window, cx| {
                        changed(page, k == 0, window, cx)
                    },
                )
            })
            .collect();
        _picks.push(cx.subscribe_in(
            &mode,
            window,
            move |page, _, _: &SelectEvent<Vec<ModeOpt>>, window, cx| {
                changed(page, false, window, cx)
            },
        ));
        Self {
            p,
            picks,
            mode,
            saved,
            _picks,
        }
    }

    fn values(&self, cx: &App) -> [String; 3] {
        [
            value(&self.picks[0], cx),
            value(&self.picks[1], cx),
            self.mode
                .read(cx)
                .selected_value()
                .cloned()
                .unwrap_or_default(),
        ]
    }

    fn refresh(&self, preset: &Preset, window: &mut Window, cx: &mut Context<Page>) {
        let models = preset.models(self.p.id);
        let [model, effort, _] = self.values(cx);
        let opts = [
            model_options(models, &self.saved[0]),
            efforts(models, preset.efforts(self.p.id), &model, &self.saved[1]),
        ];
        for ((pick, selected), (mut opts, _)) in self.picks.iter().zip([model, effort]).zip(opts) {
            if !opts.iter().any(|o| o.0 == selected) {
                opts.push(Opt(selected.clone(), selected.into()));
            }
            pick.update(cx, |s, cx| s.set_items(opts, window, cx));
        }
    }
}

fn model_options(models: &[Model], saved: &str) -> (Vec<Opt<String>>, usize) {
    let listed = models.iter().filter(|m| m.value != "default");
    options(listed.map(|m| (m.value.clone(), m.label.clone())), saved)
}

fn efforts(
    models: &[Model],
    session_efforts: &[String],
    model: &str,
    saved: &str,
) -> (Vec<Opt<String>>, usize) {
    let model = Model::find(models, if model.is_empty() { "default" } else { model });
    let listed = if models.iter().all(|m| m.efforts.is_empty()) {
        session_efforts
    } else {
        model.map_or(&[][..], |m| &m.efforts)
    };
    options(listed.iter().map(|e| (e.clone(), effort_label(e))), saved)
}

impl Page {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let provider = cx.new(|cx| SelectState::new(vec![], None, window, cx));
        let mut page = Self {
            _subs: [
                cx.observe_in(
                    &Settings::global(cx),
                    window,
                    |page: &mut Page, _, window, cx| {
                        let preset = Preset::read(Settings::get(cx));
                        for field in &page.fields {
                            field.refresh(&preset, window, cx);
                        }
                        cx.notify();
                    },
                ),
                cx.subscribe(&provider, |_, _, _: &SelectEvent<_>, cx| cx.notify()),
            ],
            provider,
            saved_provider: None,
            fields: vec![],
            saving: false,
            error: None,
        };
        page.sync(window, cx);
        page
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = super::providers(cx);
        if self.saving
            || self
                .fields
                .iter()
                .map(|f| f.p.id)
                .eq(shown.iter().map(|p| p.id))
        {
            return;
        }
        let preset = Preset::read(Settings::get(cx));
        let saved = shown
            .iter()
            .find(|p| p.id == preset.provider)
            .or_else(|| shown.first())
            .map(|p| p.id);
        let options = shown.iter().map(|p| Opt(p.id, p.name.into())).collect();
        self.provider.update(cx, |provider, cx| {
            provider.set_items(options, window, cx);
            if provider.selected_value().is_none()
                && let Some(saved) = saved
            {
                provider.set_selected_value(&saved, window, cx);
            }
        });
        self.saved_provider = saved;
        let mut fields = std::mem::take(&mut self.fields);
        self.fields = shown
            .into_iter()
            .map(|p| {
                fields.iter().position(|f| f.p.id == p.id).map_or_else(
                    || Fields::new(p, &preset, window, cx),
                    |i| fields.swap_remove(i),
                )
            })
            .collect();
    }

    fn chosen(&self, cx: &App) -> Option<&'static str> {
        self.provider.read(cx).selected_value().copied()
    }

    fn changed(&self, cx: &App) -> bool {
        self.chosen(cx) != self.saved_provider
            || self.fields.iter().any(|f| f.values(cx) != f.saved)
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let provider = self.chosen(cx);
        let changed_provider = provider.filter(|p| Some(*p) != self.saved_provider);
        let values: Vec<_> = self.fields.iter().map(|f| f.values(cx)).collect();
        let edits: Vec<_> = (self.fields.iter().zip(&values))
            .flat_map(|(f, v)| {
                (0..3)
                    .filter(|&k| v[k] != f.saved[k])
                    .map(move |k| (f.p.id, k, Some(v[k].clone()).filter(|v| !v.is_empty())))
            })
            .collect();
        let core = kernel::core(cx).clone();
        let saved = blocking::run(cx, move || {
            Preset::save(&core, |preset| {
                if let Some(provider) = changed_provider {
                    preset.provider = provider.into();
                }
                for (id, k, v) in edits {
                    let c = preset.choices(id);
                    match k {
                        0 => c.model = v,
                        1 => c.effort = v,
                        _ => c.mode = v,
                    }
                }
            })
        });
        (self.saving, self.error) = (true, None);
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let saved = saved.await;
            _ = this.update(cx, |page, cx| {
                match saved {
                    Ok(_) => {
                        page.saved_provider = provider;
                        for (f, v) in page.fields.iter_mut().zip(values) {
                            f.saved = v;
                        }
                    }
                    Err(e) => page.error = Some(e.to_string()),
                }
                page.saving = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn choices(&self, f: &Fields, preset: &Preset, cx: &App) -> impl IntoElement + use<> {
        let id = |key: &str| SharedString::from(format!("chat.defaults.{}.{key}", f.p.id));
        let mode = f
            .mode
            .read(cx)
            .selected_value()
            .cloned()
            .unwrap_or_default();
        let mode_about: SharedString =
            f.p.mode(&mode)
                .map_or(DEFAULT_MODE_ABOUT, |m| m.about)
                .into();
        let no_models: Option<SharedString> = preset
            .models(f.p.id)
            .is_empty()
            .then(|| "No models reported yet.".into());
        let row = |key: &str,
                   label: &'static str,
                   visible: Option<SharedString>,
                   desc: Option<SharedString>,
                   tip: Option<SharedString>,
                   control: Stateful<Div>| {
            item(label, visible, cx)
                .id(id(&format!("{key}.row")))
                .test_support()
                .aria_label(label)
                .when_some(desc, |row, d| row.aria_description(d))
                .when_some(tip, |row, tip| {
                    row.tooltip(move |window, cx| tip_element(tip.clone(), window, cx))
                })
                .child(div().w(TAB_TITLE).child(control))
        };
        let rows = [
            row(
                "model",
                "Model",
                no_models.clone(),
                no_models,
                None,
                select(&f.picks[0], id("model"), cx),
            ),
            row(
                "effort",
                "Effort",
                None,
                None,
                None,
                select(&f.picks[1], id("effort"), cx),
            ),
            row(
                "mode",
                "Permission mode",
                None,
                Some(mode_about.clone()),
                Some(mode_about),
                mode_select(&f.mode, id("mode"), cx),
            ),
        ];
        card(Some(f.p.name), None, rows, cx)
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let enabled = !self.saving && self.changed(cx);
        let save = primary("chat.defaults.save", "Save", enabled, cx, |p, _, cx| {
            p.save(cx)
        });
        let preset = Preset::read(Settings::get(cx));
        let fields: Vec<_> = self
            .fields
            .iter()
            .map(|f| self.choices(f, &preset, cx))
            .collect();
        layout(
            "settings.chat",
            "Chat",
            "Defaults for new chats",
            Some(save.into_any_element()),
            cx,
        )
        .children(
            self.error
                .clone()
                .map(|e| error("chat.defaults.error", e, cx)),
        )
        .when(self.fields.is_empty(), |page| {
            page.child(muted(
                "Enable a provider in Settings › Agents to set chat defaults.",
                cx,
            ))
        })
        .when(!self.fields.is_empty(), |page| {
            let provider = select(&self.provider, "chat.defaults.provider", cx);
            page.child(
                div()
                    .id("chat.defaults.provider.row")
                    .test_support()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::LG)
                    .px(space::XXS)
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Default provider"),
                    )
                    .child(div().w(TAB_TITLE).child(provider)),
            )
        })
        .children(fields)
    }
}
