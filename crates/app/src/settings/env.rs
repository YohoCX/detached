//! The Env profiles page: each profile's variable names, and a form that sets its values. Values go
//! to the env store and never come back to the page.

use detached_core::secrets::{self, Profiles, Scope};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window,
    div, px,
};
use kernel::calls::ScopeId;
use kernel::resource::Interest;
use kernel::secrets::EnvEdit;
use kernel::settings::Settings;
use kernel::workspace::Workspace;

use crate::ui::{
    self,
    page::{button, card, error, item, labeled, layout, muted, primary},
    text,
};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let mut page = Page {
            target: (Workspace::get(cx).scope().id().clone(), None),
            layers: None,
            scope: None,
            form: None,
            busy: false,
            error: None,
            _workspace: Workspace::observe(cx, |this: &mut Page, cx| this.follow(cx)),
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        };
        page.follow(cx);
        page
    })
    .into()
}

struct Form {
    /// The profile it sets; None names a new one.
    profile: Option<String>,
    name: Entity<InputState>,
    vars: Vec<(Entity<InputState>, Entity<InputState>)>,
}

struct Page {
    target: (ScopeId, Option<String>),
    scope: Option<Scope>,
    layers: Option<Interest<[Profiles; 2]>>,
    form: Option<Form>,
    busy: bool,
    error: Option<String>,
    _workspace: Subscription,
    _settings: Subscription,
}

impl Page {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        let target = (scope.id().clone(), crate::dock::bound_repo(cx));
        if self.target != target {
            self.layers = target.1.as_deref().map(|checkout| {
                Interest::view(kernel::secrets::overrides_in(cx, scope, checkout), cx)
            });
            self.target = target;
            (self.scope, self.form, self.error) = (None, None, None);
        }
        cx.notify();
    }

    fn profiles(&self, cx: &App) -> Profiles {
        match self.scope {
            None => Settings::in_scope(cx, &self.target.0)
                .and_then(|s| s.block(secrets::BLOCK))
                .unwrap_or_default(),
            Some(scope) => self
                .layers
                .as_ref()
                .and_then(|r| r.read(cx).value.as_ref())
                .map(|layers| layers[usize::from(scope == Scope::Worktree)].clone())
                .unwrap_or_default(),
        }
    }

    fn switch(&mut self, scope: Option<Scope>, cx: &mut Context<Self>) {
        (self.scope, self.form, self.error) = (scope, None, None);
        if let Some(layers) = &self.layers {
            layers.refresh(cx);
        }
        cx.notify();
    }

    fn edit(&mut self, profile: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let names = (profile.as_ref())
            .and_then(|p| self.profiles(cx).remove(p))
            .unwrap_or_default();
        let mut form = Form {
            profile,
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Profile")),
            vars: vec![],
        };
        for n in names {
            let name = cx.new(|cx| InputState::new(window, cx).default_value(n));
            let value =
                cx.new(|cx| (InputState::new(window, cx).masked(true)).placeholder("Unchanged"));
            form.vars.push((name, value));
        }
        self.form = Some(form);
        self.error = None;
        if self.form.as_ref().is_some_and(|f| f.vars.is_empty()) {
            self.add(window, cx);
        }
        cx.notify();
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("NAME"));
        let value = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("Value")
        });
        if let Some(f) = &mut self.form {
            f.vars.push((name, value));
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(f) = &self.form else { return };
        let text = |i: &Entity<InputState>| i.read(cx).value().to_string();
        let profile = f
            .profile
            .clone()
            .unwrap_or_else(|| text(&f.name).trim().into());
        let vars: Vec<_> = (f.vars.iter())
            .map(|(n, v)| (text(n).trim().to_string(), text(v)))
            .filter(|(n, _)| !n.is_empty())
            .collect();
        let edit = match self.scope.zip(self.target.1.clone()) {
            Some((scope, checkout)) => EnvEdit::SaveOverride {
                checkout,
                scope,
                profile,
                vars,
            },
            None => EnvEdit::SaveProfile { profile, vars },
        };
        self.run(cx, edit);
    }

    fn remove(&mut self, profile: String, cx: &mut Context<Self>) {
        let edit = match self.scope.zip(self.target.1.clone()) {
            Some((scope, checkout)) => EnvEdit::SaveOverride {
                checkout,
                scope,
                profile,
                vars: vec![],
            },
            None => EnvEdit::RemoveProfile(profile),
        };
        self.run(cx, edit);
    }

    fn run(&mut self, cx: &mut Context<Self>, edit: EnvEdit) {
        let scope = Workspace::get(cx).scope();
        if self.busy || scope.id() != &self.target.0 || crate::dock::bound_repo(cx) != self.target.1
        {
            return;
        }
        let done = scope.edit_env(cx, edit);
        let target = self.target.clone();
        let layers = self.layers.as_ref().map(|i| i.resource().clone());
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let done = done.await;
            if let Some(layers) = layers {
                layers.update(cx, |layers, cx| layers.refresh(cx));
            }
            this.update(cx, |this, cx| {
                this.busy = false;
                if this.target == target {
                    match done {
                        Ok(()) => (this.form, this.error) = (None, None),
                        Err(e) => this.error = Some(e.to_string()),
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn editor(&self, f: &Form, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = vec![];
        if f.profile.is_none() {
            let name = div()
                .w(px(240.))
                .child(ui::input(&f.name, cx).id("env.name"));
            rows.push(item("Name", None, cx).child(name).into_any_element());
        }
        for (i, (name, value)) in f.vars.iter().enumerate() {
            let id = |what| SharedString::from(format!("env.var.{i}.{what}"));
            rows.push(
                div()
                    .flex()
                    .gap(ui::space::MD)
                    .px(ui::space::LG)
                    .py(ui::space::MD)
                    .child(div().w_1_3().child(ui::input(name, cx).id(id("name"))))
                    .child(div().flex_1().child(ui::input(value, cx).id(id("value"))))
                    .into_any_element(),
            );
        }
        rows.push(
            item(
                muted("An empty value keeps the stored one.", cx).text_size(text::small()),
                None,
                cx,
            )
            .child(button(
                "env.add",
                "Add variable",
                !self.busy,
                cx,
                |p, w, cx| p.add(w, cx),
            ))
            .child(button(
                "env.cancel",
                "Cancel",
                !self.busy,
                cx,
                |p, _, cx| {
                    (p.form, p.error) = (None, None);
                    cx.notify();
                },
            ))
            .child(primary("env.save", "Save", !self.busy, cx, |p, _, cx| {
                p.save(cx)
            }))
            .into_any_element(),
        );
        rows.extend(self.error.clone().map(|e| error("env.error", e, cx)));
        let title = match &f.profile {
            Some(p) => format!("Profile {p}"),
            None => "New profile".into(),
        };
        div()
            .flex()
            .flex_col()
            .child(
                labeled("env.editing", title)
                    .px(ui::space::XS)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(card(None, None, rows, cx))
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let about = "Variables for processes, and for `detached-cli env run <profile>` once you \
                     allow it.";
        let new = self.form.is_none().then(|| {
            button("env.new", "New profile", !self.busy, cx, |p, w, cx| {
                p.edit(None, w, cx)
            })
            .into_any_element()
        });
        let mut page = layout("settings.env", "Env profiles", about, new, cx);
        if let Some(path) = &self.target.1 {
            let scopes = div().flex().gap(ui::space::SM);
            let scopes = [
                ("env.scope.global", "Global", None),
                (
                    "env.scope.repository",
                    "Repository",
                    Some(Scope::Repository),
                ),
                ("env.scope.worktree", "Checkout", Some(Scope::Worktree)),
            ]
            .into_iter()
            .fold(scopes, |row, (id, label, scope)| {
                row.child(button(
                    id,
                    label,
                    !self.busy && scope != self.scope,
                    cx,
                    move |p, _, cx| {
                        p.switch(scope, cx);
                    },
                ))
            });
            page = page.child(item(scopes, Some(path.clone().into()), cx));
        }
        if self.scope.is_some()
            && let Some(layers) = &self.layers
            && let Some(e) = &layers.read(cx).error
        {
            page = page.child(error("env.overrides.error", e.clone(), cx));
        }
        let profiles = self.profiles(cx);
        let mut rows: Vec<_> = profiles
            .iter()
            .map(|(name, vars)| {
                let id = |what| SharedString::from(format!("env.{what}.{name}"));
                let (edit, remove) = (name.clone(), name.clone());
                item(
                    div().font_weight(FontWeight::MEDIUM).child(name.clone()),
                    None,
                    cx,
                )
                .id(id("profile"))
                .test_support()
                .aria_label(format!("{name} · {}", vars.join(", ")))
                .child(
                    muted(vars.join(", "), cx)
                        .font_family(ui::theme::mono(cx))
                        .text_size(text::small())
                        .truncate(),
                )
                .child(button(
                    id("edit"),
                    "Edit",
                    !self.busy,
                    cx,
                    move |p, w, cx| p.edit(Some(edit.clone()), w, cx),
                ))
                .child(button(
                    id("remove"),
                    "Remove",
                    !self.busy,
                    cx,
                    move |p, _, cx| p.remove(remove.clone(), cx),
                ))
                .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            rows.push(item(muted("No profiles yet.", cx), None, cx).into_any_element());
        }
        if self.form.is_none() {
            rows.extend(self.error.clone().map(|e| error("env.error", e, cx)));
        }
        let about = "Values are encrypted under a key in the system's credential store. A log shows \
                     each value of 4 characters or more as [redacted]; a shorter one shows as it \
                     is, to agents that read the log too.";
        page = page.child(card(Some("Profiles"), Some(about.into()), rows, cx));
        page.children(self.form.as_ref().map(|f| self.editor(f, cx)))
    }
}
