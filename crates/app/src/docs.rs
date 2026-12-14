//! The Docs app: the current repo's index, plans, decisions by date and contracts, each doc's
//! sections and the places they cite, and what may have made a doc stale.

use std::collections::HashSet;

use detached_core::adapters::Provider;
use detached_core::docs::{Doc, Docs, Kind};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, Context, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::ScopeId;
use kernel::doc::Location;
use kernel::resource::Interest;
use kernel::workspace::Workspace;

use crate::actions::Registration;
use crate::dock::{self, AppSpec};
use crate::shell;
use crate::ui::key_hints::HintClick;
use crate::ui::overlay::{self, Layer};
use crate::ui::{self, GAP, Icon, radius, space, text, theme};

pub fn register(cx: &mut App) -> Vec<Registration> {
    let docs = AppSpec {
        name: "docs",
        id: "tab.docs",
        title: "Docs",
        action: Some("panel.docs"),
        view: |_, cx| cx.new(DocsApp::new).into(),
        shown: None,
        repo: Some(|v, cx| v.clone().downcast::<DocsApp>().ok()?.read(cx).repo.clone()),
    };
    dock::register_app(cx, docs);
    vec![]
}

fn preview_index(
    scope: ScopeId,
    repo: String,
    provider: &'static Provider,
    window: &mut Window,
    cx: &mut App,
) {
    let sheet = Layer::new(
        "docs.index-preview",
        format!("Create index with {}", provider.name),
        overlay::Kind::sheet(overlay::size::SHEET),
        move |_, cx| {
            let t = theme(cx);
            let (scope, repo) = (scope.clone(), repo.clone());
            div()
                .flex()
                .flex_col()
                .min_h_0()
                .gap(space::MD)
                .p(space::XL)
                .child(
                    div()
                        .flex_none()
                        .text_color(t.muted)
                        .child("Send task creates a new chat and immediately sends this message."),
                )
                .child(
                    div()
                        .id("docs.index-preview.task")
                        .test_support()
                        .role(Role::Group)
                        .aria_label(kernel::docs::WRITE_INDEX)
                        .flex_auto()
                        .min_h_0()
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .whitespace_normal()
                        .p(space::MD)
                        .rounded(radius::ITEM)
                        .bg(t.hover)
                        .child(kernel::docs::WRITE_INDEX),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .gap(space::SM)
                        .child(
                            ui::button("docs.index-preview.cancel", "Cancel", cx)
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
                        )
                        .child(
                            ui::primary_button("docs.index-preview.send", "Send task", cx)
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(move |_, w, cx| {
                                    let workspace = Workspace::get(cx);
                                    let can_send = workspace.scope().id() == &scope
                                        && workspace.scope().is_connected()
                                        && kernel::chat::default_provider_in(&scope, cx)
                                            .map(|p| p.id)
                                            == Some(provider.id);
                                    shell::close_overlay(w, cx);
                                    if !can_send {
                                        return crate::chat::say(
                                            "The provider or workspace changed. Open Create index again.",
                                            cx,
                                        );
                                    }
                                    crate::chat::ask(
                                        repo.clone(),
                                        kernel::docs::WRITE_INDEX.into(),
                                        cx,
                                    );
                                }),
                        ),
                )
                .into_any_element()
        },
    );
    shell::open_overlay(sheet, window, cx);
}

struct DocsApp {
    scope: Option<ScopeId>,
    repo_scope: ui::RepoScope,
    repo: Option<String>,
    docs: Option<Interest<Docs>>,
    /// The docs whose sections show.
    open: HashSet<String>,
    _workspace: Subscription,
}

impl DocsApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let mut app = DocsApp {
            scope: None,
            repo_scope: ui::RepoScope::Follow,
            repo: None,
            docs: None,
            open: HashSet::new(),
            _workspace: Workspace::observe(cx, |v: &mut Self, cx| {
                v.follow(cx);
                cx.notify();
            }),
        };
        app.follow(cx);
        app
    }

    fn set_repo_scope(&mut self, scope: ui::RepoScope, cx: &mut Context<Self>) {
        if self.repo_scope != scope {
            self.repo_scope = scope;
            self.follow(cx);
            cx.notify();
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let workspace = Workspace::get(cx);
        let scope = workspace.scope().id().clone();
        if self.scope.as_ref() != Some(&scope) {
            self.repo_scope = ui::RepoScope::Follow;
        }
        let repo = self.repo_scope.resolve(workspace).map(String::from);
        if self.scope.as_ref() != Some(&scope) || self.repo != repo {
            self.docs = repo
                .as_ref()
                .map(|r| Interest::view(kernel::docs::get(cx, r), cx));
            (self.scope, self.repo, self.open) = (Some(scope), repo, HashSet::new());
        }
    }

    fn doc(&self, repo: &str, d: &Doc, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let open = self.open.contains(&d.path);
        let date = d.path.trim_start_matches("docs/decisions/").get(..10);
        let date = date.unwrap_or_default();
        let short = d.path.strip_prefix("docs/").unwrap_or(&d.path);
        let (lead, name) = match (d.kind, short.rsplit_once('/')) {
            (Kind::Decision, _) => (format!("{date} · "), d.title.as_str()),
            (_, Some((dir, file))) => (format!("{dir}/"), file),
            (_, None) => (String::new(), short),
        };
        let mut label = match d.kind {
            Kind::Decision => format!("{date} · {}", d.title),
            _ => d.path.clone(),
        };
        if let Some(when) = &d.when {
            label += &format!(" · read when {when}");
        }
        let stale = format!("possibly stale: {} newer commits", d.newer.len());
        if !d.newer.is_empty() {
            label += &format!(" · {stale}");
        }
        if let Some(e) = &d.error {
            label += &format!(" · {e}");
        }
        let path = d.path.clone();
        // A doc with no sections to list opens on a click.
        let leaf = d.kind == Kind::Decision || d.sections.is_empty();
        let row = ui::row(
            SharedString::from(format!("docs.doc.{}", d.path)),
            false,
            cx,
        )
        .test_support()
        .aria_label(SharedString::from(label))
        .flex_col()
        .items_stretch()
        .gap(space::XXS)
        .py(space::SM)
        .cursor_pointer()
        .child(
            div()
                .flex()
                .items_center()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .w(px(18.))
                        .text_color(t.muted)
                        .when(!leaf, |s| {
                            s.child(if open { Icon::Down } else { Icon::Chevron }.size(px(12.)))
                        }),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis_start()
                        .text_color(t.muted)
                        .child(lead),
                )
                .child(
                    div()
                        .flex_auto()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .child(name.to_string()),
                )
                .when(!d.newer.is_empty(), |r| {
                    r.child(
                        div()
                            .id("stale")
                            .flex_none()
                            .ml(space::SM)
                            .px(space::SM)
                            .rounded(radius::BADGE)
                            .border_1()
                            .border_color(t.warning.opacity(0.5))
                            .text_size(text::label())
                            .text_color(t.warning)
                            .tooltip(move |window, cx| {
                                Tooltip::new(stale.clone()).build(window, cx)
                            })
                            .child("stale"),
                    )
                }),
        )
        .children(d.when.clone().map(|w| {
            div()
                .pl(space::XL)
                .text_size(text::small())
                .text_color(t.muted)
                .whitespace_normal()
                .line_clamp(2)
                .text_ellipsis()
                .child(format!("Read when {w}."))
        }))
        .children(d.error.clone().map(|e| {
            div()
                .pl(space::XL)
                .text_size(text::small())
                .text_color(t.error)
                .child(e)
        }))
        .on_hint_click(cx.listener({
            let repo = repo.to_string();
            move |v, _, _, cx| match leaf {
                true => kernel::nav::open(cx, at(&repo, &path, None)),
                false => {
                    if !v.open.remove(&path) {
                        v.open.insert(path.clone());
                    }
                    cx.notify();
                }
            }
        }));
        let body = open.then(|| {
            let link = |id: String, label: String, loc: Location| {
                div()
                    .id(SharedString::from(id))
                    .test_support()
                    .aria_label(SharedString::from(label.clone()))
                    .cursor_pointer()
                    .truncate()
                    .font_family(theme::mono(cx))
                    .text_size(text::small())
                    .hover(|s| s.text_color(t.fg))
                    .on_hint_click(move |_, _, cx| kernel::nav::open(cx, loc.clone()))
                    .child(label)
            };
            let sections = d.sections.iter().map(|s| {
                let place = format!("{}:{}", d.path, s.line);
                let cites = s.cites.iter().map(|(p, l)| {
                    let place = format!("{p}:{l}");
                    let id = format!("docs.cite.{}:{}.{place}", d.path, s.line);
                    link(id, place, at(repo, p, Some(*l)))
                        .ml(space::XL)
                        .text_color(t.muted)
                });
                div()
                    .flex()
                    .flex_col()
                    .child(link(
                        format!("docs.section.{place}"),
                        format!("{place} {}", s.heading),
                        at(repo, &d.path, Some(s.line as u32)),
                    ))
                    .children(cites)
            });
            let stale = d.newer.iter().map(|c| {
                let sha = &c.sha[..c.sha.len().min(8)];
                div()
                    .truncate()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(format!("{sha} {}", c.subject))
            });
            let body = div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .pl(space::XXL)
                .pb(space::SM)
                .when(!d.newer.is_empty(), |b| {
                    b.child(
                        div()
                            .text_size(text::small())
                            .text_color(t.warning)
                            .child("Its covered files changed since its last commit:"),
                    )
                    .children(stale)
                })
                .children(sections);
            ui::appear(format!("docs.open.{}", d.path), body, 2., ui::motion::FAST)
        });
        div()
            .flex()
            .flex_col()
            .child(row)
            .children(body)
            .into_any_element()
    }
}

/// `path` in `repo`'s working tree, at `line`.
fn at(repo: &str, path: &str, line: Option<u32>) -> Location {
    Location {
        repo: repo.into(),
        rev: None,
        path: path.into(),
        line,
        doc: None,
    }
}

impl Render for DocsApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let mut rows: Vec<AnyElement> = vec![];
        let mut message = None;
        match (&self.repo, &self.docs) {
            (Some(repo), Some(i)) => {
                let r = i.read(cx);
                let docs = r.value.clone();
                if let Some(e) = &r.error {
                    message = Some(e.clone());
                } else if docs.is_none() {
                    message = Some("Loading docs…".into());
                }
                let repo = repo.clone();
                if let Some(docs) = docs {
                    if !docs.index {
                        let name = Workspace::get(cx).name_of(&repo);
                        let scope = Workspace::get(cx).scope();
                        let id = scope.id().clone();
                        let provider = kernel::chat::default_provider_in(&id, cx);
                        let online = scope.is_connected();
                        let allowed = online && provider.is_some();
                        rows.push(
                            div()
                                .flex()
                                .flex_col()
                                .items_start()
                                .gap(GAP)
                                .p(GAP)
                                .child(
                                    div()
                                        .id("docs.no-index")
                                        .test_support()
                                        .aria_label("No index")
                                        .text_color(t.muted)
                                        .child(format!("{name} has no docs/INDEX.md.")),
                                )
                                .when_some(provider.filter(|_| allowed), |d, provider| {
                                    d.child(
                                        div()
                                            .text_color(t.muted)
                                            .child(format!("New {} chat", provider.name)),
                                    )
                                    .child(
                                        ui::button("docs.write-index", "Create index…", cx)
                                            .test_support()
                                            .role(gpui_kit::Role::Button)
                                            .tab_index(0)
                                            .on_hint_click(move |_, window, cx| {
                                                preview_index(
                                                    id.clone(),
                                                    repo.clone(),
                                                    provider,
                                                    window,
                                                    cx,
                                                )
                                            }),
                                    )
                                })
                                .when(!online, |d| {
                                    d.child("Reconnect to the host to create the index.")
                                })
                                .when(online && !allowed, |d| {
                                    d.child("An enabled provider is needed to create the index.")
                                        .child(
                                            ui::quiet_button(
                                                "docs.agents",
                                                "Open Agents settings",
                                                cx,
                                            )
                                            .test_support()
                                            .role(gpui_kit::Role::Button)
                                            .tab_index(0)
                                            .on_hint_click(|_, _, cx| {
                                                crate::settings::open(cx, "agents")
                                            }),
                                        )
                                })
                                .into_any_element(),
                        );
                    }
                    for (kind, title) in [
                        (Kind::Module, "Index"),
                        (Kind::Plan, "Plans"),
                        (Kind::Decision, "Decisions"),
                        (Kind::Contract, "Contracts"),
                    ] {
                        let of: Vec<_> = docs.all.iter().filter(|d| d.kind == kind).collect();
                        if of.is_empty() {
                            continue;
                        }
                        rows.push(
                            div()
                                .flex()
                                .gap(space::SM)
                                .px(space::MD)
                                .pt(if rows.is_empty() {
                                    space::SM
                                } else {
                                    space::XL
                                })
                                .pb(space::XS)
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.muted)
                                .child(title.to_uppercase())
                                .child(
                                    div()
                                        .font_weight(FontWeight::NORMAL)
                                        .child(of.len().to_string()),
                                )
                                .into_any_element(),
                        );
                        let repo = self.repo.clone().unwrap_or_default();
                        rows.extend(of.into_iter().map(|d| self.doc(&repo, d, cx)));
                    }
                }
            }
            _ => message = Some("Select a repository".into()),
        }
        let picker = ui::repo_picker(
            "docs.repo",
            &self.repo_scope,
            false,
            {
                let entity = cx.entity();
                move |next, _, cx| {
                    entity.update(cx, |this, cx| this.set_repo_scope(next, cx));
                }
            },
            window,
            cx,
        );
        div()
            .id("docs.app")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::XS)
                    .p(GAP)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::title())
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Docs"),
                    )
                    .children(picker)
                    .child(
                        ui::titled(
                            ui::icon_button("docs.refresh", Icon::Refresh, cx),
                            "Refresh docs",
                        )
                        .test_support()
                        .on_hint_click(cx.listener(|v, _, _, cx| {
                            if let Some(i) = &v.docs {
                                i.refresh(cx);
                            }
                        })),
                    ),
            )
            .children(message.map(|m| {
                div()
                    .id("docs.message")
                    .test_support()
                    .aria_label(SharedString::from(m.clone()))
                    .px(GAP)
                    .text_color(t.muted)
                    .child(m)
            }))
            .child(
                div()
                    .id("docs.list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(space::XS)
                    .children(rows),
            )
    }
}
