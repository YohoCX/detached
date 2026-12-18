//! The Skills page: the folder list and every skill in it, with its source and what overrides it.

use detached_core::skills::{Skills, Source};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use kernel::calls::{Machine, Scope};
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use ui::key_hints::HintClick;
use ui::page::{
    Tone, button, card, item, item_actions, labeled, layout, muted, refresh, state, tag, toggle,
};
use ui::{self, theme};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let scope = Workspace::get(cx).scope().clone();
    cx.new(|cx| {
        let mut page = Page {
            scope,
            repo: None,
            data: None,
            busy: false,
            show_inactive: false,
            error: None,
            _workspace: super::observe_repo(cx, |this: &mut Page, cx| this.follow(cx)),
        };
        page.follow(cx);
        page
    })
    .into()
}

struct Page {
    scope: Scope,
    repo: Option<String>,
    data: Option<Interest<Skills>>,
    busy: bool,
    show_inactive: bool,
    error: Option<String>,
    _workspace: Subscription,
}

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        if workspace.scope().id() != self.scope.id() {
            return;
        }
        let repo = super::target_repo(cx);
        if self.data.is_none() || self.repo != repo {
            let skills = kernel::skills::get(cx, self.scope.clone(), repo.clone());
            (self.repo, self.error) = (repo, None);
            self.data = Some(Interest::view(skills, cx));
            cx.notify();
        }
    }

    fn edit(
        &mut self,
        done: gpui_kit::Task<detached_core::error::Result<()>>,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.error = result.err().map(|e| e.to_string());
                if let Some(data) = &this.data {
                    data.refresh(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn read_agents(&mut self, on: bool, cx: &mut Context<Self>) {
        let done = self.scope.read_agents_skills(cx, on);
        self.edit(done, cx);
    }

    fn toggle_skill(&mut self, key: String, on: bool, cx: &mut Context<Self>) {
        let done = self.scope.toggle_skill(cx, key, on);
        self.edit(done, cx);
    }
}

/// The short name of a skill's source, for its chip.
fn source(s: Source) -> &'static str {
    match s {
        Source::Project => "repo",
        s => s.title(),
    }
}

impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let refresh = refresh("skills.refresh", !self.busy, cx, |this, cx| {
            if let Some(data) = &this.data {
                data.refresh(cx);
            }
        });
        let about = "What the agents can load in this repository, and where it comes from.";
        let title = match &self.repo {
            Some(r) => format!(
                "Skills · {}",
                Workspace::get(cx).name_of_in(self.scope.id(), r)
            ),
            None => "Skills".into(),
        };
        let mut page = layout("settings.skills", &title, about, Some(refresh), cx);
        if let Machine::Host(host) = &self.scope.id().machine {
            page = page.child(tag("settings.skills.host", host.clone(), cx));
        }
        let Some(data) = &self.data else {
            return page;
        };
        let resource = data.read(cx);
        if let Some(error) = &resource.error {
            page = page.child(labeled("skills.error", error.clone()).text_color(theme(cx).error));
            return page.child(button(
                "skills.retry",
                "Retry",
                !resource.loading(),
                cx,
                |this, _, cx| {
                    if let Some(data) = &this.data {
                        data.refresh(cx);
                    }
                },
            ));
        }
        let Some(value) = &resource.value else {
            return page.child(muted("Loading…", cx).id("skills.loading").test_support());
        };
        let value = value.clone();
        let skills = value
            .all
            .iter()
            .map(|s| {
                let state = match (&s.error, s.disabled, s.overridden, s.trusted, s.source) {
                    (Some(e), ..) => Some(("not passed", format!("not passed: {e}"), Tone::Bad)),
                    (_, true, ..) => Some(("off", "turned off".into(), Tone::Muted)),
                    (_, _, Some(by), ..) => {
                        let why = format!("overridden by {}", by.title());
                        Some(("overridden", why, Tone::Muted))
                    }
                    (_, _, _, false, Source::Project) => Some((
                        "not trusted",
                        "the repo's Claude settings are not trusted".into(),
                        Tone::Warn,
                    )),
                    (_, _, _, false, _) => Some((
                        "needs acceptance",
                        "needs acceptance on the Sharing page".into(),
                        Tone::Warn,
                    )),
                    _ => None,
                };
                let why = state
                    .as_ref()
                    .map_or(String::new(), |(_, why, _)| format!(" · {why}"));
                let source_title = s
                    .plugin
                    .as_ref()
                    .map_or(s.source.title(), |p| p.name.as_str());
                let chip = s
                    .plugin
                    .as_ref()
                    .map_or(source(s.source), |p| p.name.as_str());
                let aria = format!("{} · {source_title}{why}", s.name);
                let description = s.description.clone().unwrap_or_default();
                let tip: SharedString = match &state {
                    Some((_, why, _)) => {
                        format!("{description}\n\n{why}").trim().to_string().into()
                    }
                    None => description.clone().into(),
                };
                let name = div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(ui::space::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(s.name.clone()),
                    )
                    .child(tag("source", chip.to_string(), cx));
                let row_id = match &s.plugin {
                    Some(p) => format!("skills.Plugin.{}.{}", p.id, s.name),
                    None => format!("skills.{:?}.{}", s.source, s.name),
                };
                let mut row = item(name, None, cx)
                    .id(SharedString::from(row_id))
                    .test_support()
                    .aria_label(aria)
                    .when(!tip.is_empty(), |r| {
                        r.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .children(state.map(|(word, _, tone)| ui::page::state(word, tone, cx)));
                if s.error.is_none() && s.trusted && (s.overridden.is_none() || s.disabled) {
                    let toggle_id = match &s.plugin {
                        Some(p) => format!("skills.toggle.Plugin.{}.{}", p.id, s.name),
                        None => format!("skills.toggle.{:?}.{}", s.source, s.name),
                    };
                    let key = s.key();
                    let next = s.disabled;
                    let switch = toggle(
                        toggle_id,
                        !s.disabled,
                        format!("Enable {} skill", s.name),
                        window,
                        cx,
                    );
                    row = row.child(switch.when(!self.busy, |t| {
                        t.on_hint_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_skill(key.clone(), next, cx)
                        }))
                    }));
                }
                let review = (!s.trusted && s.error.is_none() && s.overridden.is_none())
                    .then(|| {
                        let scope = match s.source {
                            Source::Local => detached_core::store::Scope::Local,
                            Source::Shared => detached_core::store::Scope::Shared,
                            _ => return None,
                        };
                        let name = s.name.clone();
                        Some(button(
                            format!("skills.review.{:?}.{name}", s.source),
                            "Review in Sharing",
                            true,
                            cx,
                            move |_, _, cx| super::open_shared_skill(name.clone(), scope, cx),
                        ))
                    })
                    .flatten();
                match review {
                    Some(action) => item_actions(row, [action]).into_any_element(),
                    None => row.into_any_element(),
                }
            })
            .collect::<Vec<_>>();
        let none = value.all.is_empty().then(|| {
            item(
                labeled("skills.empty", "No skills found.")
                    .role(gpui_kit::Role::Status)
                    .text_color(theme(cx).muted),
                None,
                cx,
            )
        });
        page = page.child(card(
            Some("Skills"),
            None,
            skills
                .into_iter()
                .chain(none.map(IntoElement::into_any_element)),
            cx,
        ));
        let mut active_sources = vec![];
        let mut inactive_sources = vec![];
        for f in &value.folders {
            let word = match (f.on, f.present) {
                (false, _) => Some("off"),
                (true, false) => Some("missing"),
                (true, true) => None,
            };
            let id = match &f.plugin {
                Some(p) => format!("skills.folder.Plugin.{}", p.id),
                None => format!("skills.folder.{:?}", f.source),
            };
            let title = f
                .plugin
                .as_ref()
                .map_or(f.source.title(), |p| p.name.as_str());
            let path = f.path.display().to_string();
            let label = div()
                .flex()
                .items_center()
                .min_w_0()
                .gap(ui::space::MD)
                .child(
                    div()
                        .flex_none()
                        .w(px(136.))
                        .truncate()
                        .child(title.to_string()),
                )
                .child(ui::page::path(
                    SharedString::from(format!("{id}.path")),
                    path.clone(),
                    cx,
                ));
            let mut row = item(label, None, cx)
                .id(SharedString::from(id.clone()))
                .test_support()
                .aria_label(format!(
                    "{title}: {path}{}",
                    match word {
                        Some("off") => " · not read",
                        Some(_) => " · not present",
                        None => "",
                    }
                ))
                .children(word.map(|w| state(w, Tone::Muted, cx)));
            if f.source == Source::Agents {
                let on = f.on;
                let switch = toggle("skills.agents", on, "Read ~/.agents/skills", window, cx);
                row = row.child(switch.when(!self.busy, |t| {
                    t.on_hint_click(cx.listener(move |this, _, _, cx| this.read_agents(!on, cx)))
                }));
            }
            if word.is_none() || f.source == Source::Agents {
                active_sources.push(row.into_any_element());
            } else {
                inactive_sources.push(row.into_any_element());
            }
        }
        if !inactive_sources.is_empty() {
            let count = inactive_sources.len();
            let label = format!(
                "{count} unavailable {}",
                if count == 1 { "source" } else { "sources" }
            );
            active_sources.push(
                ui::pressable("skills.folders.inactive")
                    .test_support()
                    .role(Role::Button)
                    .aria_expanded(self.show_inactive)
                    .aria_label(label.clone())
                    .flex()
                    .items_center()
                    .gap(ui::space::SM)
                    .min_h(ui::theme::settings::ROW_MIN_H)
                    .px(ui::space::LG)
                    .py(ui::space::SM)
                    .text_size(ui::text::small())
                    .text_color(theme(cx).muted)
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        this.show_inactive = !this.show_inactive;
                        cx.notify();
                    }))
                    .child(ui::tree::chevron(self.show_inactive))
                    .child(label)
                    .into_any_element(),
            );
            if self.show_inactive {
                active_sources.extend(inactive_sources);
            }
        }
        let about = "Where skills are read from, the first one winning a name.";
        let failed = self
            .error
            .clone()
            .map(|e| ui::page::error("skills.sources.error", e, cx));
        page.child(card(
            Some("Sources"),
            Some(about.into()),
            active_sources.into_iter().chain(failed),
            cx,
        ))
    }
}
