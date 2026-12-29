//! Where plugins come from: the signed catalog, Git, a folder.

use std::path::Path;

use detached_core::plugins::catalog::{Catalog, Entry};
use detached_core::plugins::{Scope, State};
use gpui_kit::{
    AnyElement, AsyncApp, AsyncWindowContext, Context, IntoElement, ParentElement, SharedString,
    div, prelude::FluentBuilder,
};
use kernel::activity::{Notice, ToastAction};
use kernel::settings::Settings;
use kit::Tone;
use kit::controls::{button, segmented};
use kit::patterns::{said, setting, settings};

use super::{Change, Page};

pub(super) fn git_name(url: &str, subdir: Option<&str>) -> String {
    fn last(s: &str) -> Option<&str> {
        s.trim_end_matches('/')
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
    }
    subdir
        .and_then(last)
        .or_else(|| {
            last(url)
                .map(|s| s.strip_suffix(".git").unwrap_or(s))
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("Plugin")
        .to_owned()
}

pub(super) fn catalog_name(catalog: Option<&Catalog>, id: &str) -> String {
    catalog
        .and_then(|c| c.plugins.iter().find(|e| e.id == id))
        .map(|e| e.name.as_str())
        .filter(|n| !n.is_empty())
        .unwrap_or(id)
        .to_owned()
}

pub(super) fn folder_name(folder: Option<&Path>) -> String {
    folder
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .unwrap_or("Plugin")
        .to_owned()
}

pub(super) fn installed(
    name: Option<String>,
    seen: bool,
    waits: bool,
    cx: &mut AsyncWindowContext,
) {
    let Some(name) = name else { return };
    let cx: &mut AsyncApp = cx;
    cx.update(|cx| {
        if seen {
            crate::settings::open(cx, "plugins");
        } else if !waits {
            let open = ToastAction::Open {
                what: "plugins",
                of: String::new(),
            };
            kernel::activity::notify(
                Notice {
                    title: format!("{name} is installed"),
                    action: Some(("Open".into(), open)),
                    ..Notice::default()
                },
                cx,
            );
        }
    });
}

impl Page {
    pub(super) fn chosen_scope(&self) -> Scope {
        match &self.ws {
            Some(ws) if !self.into_all => Scope::Workspace(ws.clone()),
            _ => Scope::Global,
        }
    }

    /// Where a new plugin works; there is a choice from the second workspace on.
    pub(super) fn add_to_row(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let all = Settings::in_scope(cx, self.scope.id())?.workspaces.len();
        (self.ws.is_some() && all > 1).then(|| {
            let choice = segmented("plugins.into", "Add to", ["Every workspace", "This one"])
                .picked(usize::from(!self.into_all))
                .on_pick(cx.processor(|page, n, _, cx| {
                    page.into_all = n == 0;
                    cx.notify();
                }));
            settings().child(
                setting("plugins.into.row", "Add to")
                    .about("A plugin of one workspace is not seen in others")
                    .control(choice),
            )
        })
    }

    pub(super) fn sources(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let add = |id: &'static str, label: &'static str, change: fn(Scope) -> Change| {
            button(id, label)
                .disabled(self.busy)
                .on_click(cx.listener(move |page, _, w, cx| {
                    let into = page.chosen_scope();
                    page.change(change(into), w, cx);
                }))
        };
        let git = button("plugins.addGit", "From Git")
            .disabled(self.busy)
            .on_click(cx.listener(|page, _, w, cx| page.open_git(w, cx)));
        settings()
            .title("Not in the catalog")
            .child(
                setting("plugins.own", "Add one you have")
                    .about("You see what it runs before it is on")
                    .control(git)
                    .control(add("plugins.add", "From a folder", Change::Add)),
            )
            .children(self.host_path(cx))
            .when(self.scope.id().is_local(), |s| {
                s.child(
                    setting("plugins.dev", "One you write")
                        .about("Works from its folder: a change there counts at once")
                        .control(add("plugins.add_dev", "Choose its folder", Change::AddDev)),
                )
            })
    }

    pub(super) fn catalog(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let refresh = button("plugins.catalog.browse", "Refresh")
            .quiet()
            .busy(self.catalog_loading)
            .disabled(self.busy)
            .on_click(cx.listener(|page, _, _, cx| page.load_catalog(cx)));
        let app = self.scope.app_version();
        let entries = self.catalog.as_ref().map(|c| c.compatible(&app));
        let note = match (&self.catalog_error, &entries) {
            (Some(e), _) => Some(("plugins.catalog.error", e.clone(), Tone::Bad)),
            (_, None) if self.catalog_loading => {
                Some(("plugins.catalog.loading", "Loading".into(), Tone::Dim))
            }
            (_, None) => Some((
                "plugins.catalog.unavailable",
                "This build has no catalog".into(),
                Tone::Dim,
            )),
            (_, Some(all)) if all.is_empty() => Some((
                "plugins.catalog.empty",
                "Nothing in it fits this version".into(),
                Tone::Dim,
            )),
            _ => None,
        };
        let rows: Vec<_> = (entries.into_iter().flatten())
            .map(|entry| self.offer(entry, cx))
            .collect();
        div().child(
            settings()
                .title("Checked by Detached")
                .action(refresh)
                .children(note.map(|(id, line, tone)| said(id, line, tone)))
                .children(rows),
        )
    }

    fn offer(&self, entry: &Entry, cx: &Context<Self>) -> AnyElement {
        let id = |what: &str| SharedString::from(format!("plugins.catalog.{what}.{}", entry.id));
        let installed = self.list.read(cx).value.as_deref().unwrap_or(&[]);
        let into = self.chosen_scope();
        let have = (installed.iter()).find(|p| p.scope == into && p.manifest.id == entry.id);
        let app = self.scope.app_version();
        let next = have.and_then(|p| self.catalog.as_ref()?.update_for(p, &app));
        let act = |what: &str, label: &'static str, change: Change| {
            button(id(what), label)
                .disabled(self.busy)
                .on_click(cx.listener(move |page, _, w, cx| {
                    page.change(change.clone(), w, cx);
                }))
        };
        let line = [entry.version.to_string(), entry.description.clone()];
        let line: Vec<_> = line.into_iter().filter(|s| !s.is_empty()).collect();
        setting(id("item"), entry.name.clone())
            .about(line.join(". "))
            .map(|r| match (have, next) {
                (Some(p), Some(next)) => {
                    let (what, label) = match matches!(p.state, State::Broken(_)) {
                        true => ("reinstall", "Install again"),
                        false => ("update", "Update"),
                    };
                    let change = Change::UpdateCatalog(p.clone(), next.version.clone());
                    r.control(act(what, label, change).main())
                }
                (Some(p), None) if matches!(p.state, State::Broken(_)) => {
                    r.control(said(id("status"), "Broken", Tone::Bad))
                }
                (Some(_), None) => r.control(said(id("status"), "Installed", Tone::Dim)),
                (None, _) if entry.themes_only && into != Scope::Global => {
                    r.control(said(id("status"), "Every workspace only", Tone::Dim))
                }
                (None, _) => {
                    let version = entry.version.clone();
                    let change = Change::InstallCatalog(into, entry.id.clone(), version);
                    r.control(act("install", "Install", change))
                }
            })
            .into_any_element()
    }
}
