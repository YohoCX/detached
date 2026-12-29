//! The plugins that are here: on or off, what each adds, its settings and what can be done to it.

use detached_core::plugins::catalog::Entry;
use detached_core::plugins::{Plugin, Scope, State};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::FluentBuilder,
};
use kernel::resource::Known;
use kernel::settings::Settings;
use kit::Tone;
use kit::basis::{Icon, column, row};
use kit::controls::{Button, button, icon_button, toggle};
use kit::fmt::short_sha;
use kit::patterns::{Setting, empty, said, setting, settings};
use kit::tokens::space;

use super::{Change, Page, plugin_title};

/// How many of each thing it adds.
fn adds(p: &Plugin) -> String {
    let m = &p.manifest;
    let count = |some: bool| usize::from(some);
    let parts = [
        (
            m.tabs.iter().filter(|t| t.source.is_some()).count(),
            "table",
        ),
        (
            m.tabs.iter().filter(|t| t.tui.is_some()).count(),
            "terminal screen",
        ),
        (m.actions.len(), "action"),
        (m.schedules.len(), "schedule"),
        (m.themes.len(), "theme"),
        (count(m.worktree.is_some()), "source of worktrees"),
        (count(m.tracker.is_some()), "issue tracker"),
        (count(m.mcp.is_some()), "tool server"),
        (m.hooks.len(), "hook"),
        (count(m.docs.is_some()), "source of docs"),
        (m.files.len(), "file type"),
    ];
    let parts: Vec<_> = (parts.into_iter())
        .filter(|(n, _)| *n > 0)
        .map(|(n, part)| kit::fmt::count(n, part, &format!("{part}s")))
        .collect();
    parts.join(", ")
}

fn state(p: &Plugin, next: Option<&Entry>) -> (String, Tone) {
    let (word, tone) = match &p.state {
        State::Off => ("Off", Tone::Dim),
        State::On => ("On", Tone::Dim),
        State::Consent => ("Waits for you: see what it runs", Tone::Waits),
        State::Broken(e) => return (e.clone(), Tone::Bad),
    };
    let over = p.shadowed.then(|| "this workspace has its own".to_owned());
    let dev = p.dev.then(|| "works from its folder".to_owned());
    let next = next.map(|next| format!("{} is out", next.version));
    let version = Some(p.manifest.version.clone());
    let line = [Some(word.to_owned()), version, dev, over, next];
    let line: Vec<_> = (line.into_iter().flatten())
        .filter(|part| !part.is_empty())
        .collect();
    (line.join(", "), tone)
}

fn section(id: &'static str, rows: impl IntoElement) -> impl IntoElement {
    div().id(id).test_support().child(rows)
}

impl Page {
    fn act(
        &self,
        id: SharedString,
        label: &'static str,
        change: Change,
        cx: &Context<Self>,
    ) -> Button {
        button(id, label)
            .disabled(self.busy)
            .on_click(cx.listener(move |page, _, window, cx| {
                page.change(change.clone(), window, cx);
            }))
    }

    /// What is done to it now and then.
    fn acts(
        &self,
        p: &Plugin,
        id: &dyn Fn(&str) -> SharedString,
        cx: &Context<Self>,
    ) -> Vec<Button> {
        let broken = matches!(p.state, State::Broken(_));
        let of = |name: &str, label: &'static str| button(id(name), label).disabled(self.busy);
        let mut acts = vec![];
        if !p.manifest.secrets.is_empty() && !broken {
            let p = p.clone();
            acts.push(
                of("secrets", "Secrets").on_click(
                    cx.listener(move |page, _, w, cx| page.open_secrets(p.clone(), w, cx)),
                ),
            );
        }
        if p.manifest.mcp.is_some() && p.state == State::On {
            let p = p.clone();
            acts.push(
                of("test", "Try its tools")
                    .on_click(cx.listener(move |page, _, _, cx| page.test_mcp(p.clone(), cx))),
            );
        }
        if !broken {
            let p = p.clone();
            acts.push(
                of("logs", "Log").on_click(move |_, w, cx| super::super::open_logs(&p, w, cx)),
            );
        }
        if self.scope.id().is_local() {
            let dir = p.dir.clone();
            acts.push(
                of("folder", "Open folder")
                    .on_click(move |_, _, cx| crate::util::open_folder(dir.clone(), cx)),
            );
        }
        if !broken || p.has_source {
            if p.git.is_some() {
                let p = p.clone();
                acts.push(of("check", "Look for an update").on_click(
                    cx.listener(move |page, _, w, cx| page.check_update(p.clone(), w, cx)),
                ));
            } else if !p.dev {
                let change = Change::Update(p.clone());
                acts.push(self.act(id("update"), "Update from a folder", change, cx));
            }
        }
        if p.state == State::Consent {
            acts.push(self.act(id("disable"), "Turn off", Change::Disable(p.clone()), cx));
        }
        acts.push(self.act(id("remove"), "Remove", Change::Remove(p.clone()), cx));
        acts.into_iter().map(Button::quiet).collect()
    }

    fn details(
        &self,
        p: &Plugin,
        id: &dyn Fn(&str) -> SharedString,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let line = |name: &str, text: String| said(id(name), text, Tone::Dim);
        let source = p.git.as_ref().map(|git| {
            let sub = (git.subdir.as_ref()).map_or(String::new(), |s| format!(", folder {s}"));
            let at = short_sha(&git.commit, 7);
            line(
                "git",
                format!("From {} at {} ({at}){sub}", git.url, git.rev),
            )
        });
        let hooks = p.manifest.hooks.iter().map(|h| {
            let on = match h.branches.is_empty() {
                true => String::new(),
                false => format!(" ({})", h.branches.join(", ")),
            };
            let id = format!("plugins.hook.{}.{}", p.manifest.id, h.id);
            let text = format!("Hook {}: {}{on}", h.id, h.on.join(", "));
            said(SharedString::from(id), text, Tone::Dim)
        });
        let about = Some(p.manifest.description.clone()).filter(|d| !d.is_empty());
        let adds = Some(adds(p)).filter(|a| !a.is_empty());
        let broken = matches!(p.state, State::Broken(_));
        let values = (p.manifest.settings.iter())
            .filter(|_| !broken)
            .map(|def| self.value_row(p, def, cx));
        column()
            .pb(space::MD)
            .children(about.map(|about| line("about", about)))
            .children(adds.map(|adds| line("adds", format!("Adds {adds}"))))
            .children(source)
            .children(hooks)
            .children(values)
            .child(row().flex_wrap().children(self.acts(p, id, cx)))
    }

    fn entry(&self, p: &Plugin, update: Option<&Entry>, cx: &Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("plugins.{what}.{}", p.manifest.id));
        let of = (p.scope.clone(), p.manifest.id.clone());
        let open = self.open.contains(&of);
        let here = |scope: &Scope, id: &str| scope == &p.scope && id == p.manifest.id;
        let update = update.filter(|_| !matches!(p.state, State::Broken(_)));
        let warning = (!matches!(p.state, State::Broken(_)))
            .then(|| p.manifest.tracker_warning())
            .flatten();
        let theme_note = (!matches!(p.state, State::Broken(_))
            && p.scope != Scope::Global
            && !p.manifest.themes.is_empty())
        .then_some("Its themes show when it is installed for every workspace");
        let (line, tone) = state(p, update);
        let title = plugin_title(p);
        let look = (p.state == State::Consent).then(|| {
            let review = self.act(id("review"), "Look", Change::Review(p.clone()), cx);
            review.main()
        });
        let switch = matches!(p.state, State::On | State::Off).then(|| {
            let on = p.state == State::On;
            let p = p.clone();
            toggle(
                id(if on { "disable" } else { "enable" }),
                format!("Use {title}"),
            )
            .on(on)
            .disabled(self.busy)
            .on_change(cx.processor(move |page, on: bool, window, cx| {
                let change = match on {
                    true => Change::Enable(p.clone()),
                    false => Change::Disable(p.clone()),
                };
                page.change(change, window, cx);
            }))
        });
        let more = icon_button(
            id("more"),
            if open { Icon::Down } else { Icon::Chevron },
            "Details",
        )
        .on_click(cx.listener(move |page, _, _, cx| {
            if !page.open.remove(&of) {
                page.open.insert(of.clone());
            }
            cx.notify();
        }));
        setting(id("item"), title.to_owned())
            .says(id("state"), line)
            .tone(tone)
            .when_some(update, |r, next| {
                let change = Change::UpdateCatalog(p.clone(), next.version.clone());
                r.control(self.act(id("catalog_update"), "Update", change, cx).main())
            })
            .when_some(look, Setting::control)
            .control(more)
            .when_some(switch, Setting::control)
            .when_some(warning, |r, msg| {
                r.under(said(id("warning"), msg, Tone::Waits))
            })
            .when_some(theme_note, |r, msg| {
                r.under(said(id("theme_scope"), msg, Tone::Dim))
            })
            .when(open, |r| r.under(self.details(p, &id, cx)))
            .when_some(self.update.as_ref(), |r, (scope, of, view)| {
                match here(scope, of) {
                    true => r.under(self.update_panel(&id, view, cx)),
                    false => r,
                }
            })
            .when_some(self.secrets.as_ref(), |r, form| {
                match here(&form.plugin_scope, &form.plugin_id) {
                    true => r.under(self.secrets_form(form, cx)),
                    false => r,
                }
            })
            .when_some(self.tested.as_ref(), |r, found| {
                match here(&found.plugin_scope, &found.plugin_id) {
                    true => r.under(self.tools(found, cx)),
                    false => r,
                }
            })
            .into_any_element()
    }

    pub(super) fn installed(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let list = self.list.read(cx);
        let app = self.scope.app_version();
        let of = |scope: &Scope| -> Vec<AnyElement> {
            let plugins = list.value.iter().flatten().filter(|p| &p.scope == scope);
            plugins
                .map(|p| {
                    let update = self.catalog.as_ref().and_then(|c| c.update_for(p, &app));
                    self.entry(p, update, cx)
                })
                .collect()
        };
        let (all, own) = (
            of(&Scope::Global),
            (self.ws.as_ref()).map_or(vec![], |ws| of(&Scope::Workspace(ws.clone()))),
        );
        let mut parts = vec![];
        let host_path = self.host_path(cx).map(IntoElement::into_any_element);
        parts.extend(host_path);
        let none = (all.is_empty() && own.is_empty())
            .then(|| match list.known() {
                Known::Reading => Some(empty("Loading")),
                Known::Failed(_) => None,
                Known::Is(..) => Some(
                    empty("No plugins yet").button(
                        button("plugins.none.catalog", "Open the Catalog")
                            .on_click(|_, _, cx| crate::settings::open(cx, "catalog")),
                    ),
                ),
            })
            .flatten();
        let every = div()
            .children(none)
            .child(section("plugins.section.global", settings().children(all)));
        parts.push(every.into_any_element());
        if let Some(ws) = &self.ws
            && !own.is_empty()
        {
            let name = Settings::in_scope(cx, self.scope.id())
                .and_then(|s| s.workspaces.iter().find(|w| &w.id == ws))
                .map_or("This workspace".into(), |w| w.name.clone());
            let own = settings().title(format!("In {name} alone")).children(own);
            parts.push(section("plugins.section.workspace", own).into_any_element());
        }
        parts
    }
}
