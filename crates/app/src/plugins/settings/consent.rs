//! The sheet that shows what a plugin runs and brings, and waits for a yes.

use detached_core::plugins::catalog::select_binary;
use detached_core::plugins::{Plugin, Secret};
use gpui_kit::{
    App, AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled, Window,
};
use kernel::calls::Scope as Route;
use kernel::plugins::Edit;
use kit::Tone;
use kit::basis::{column, small};
use kit::controls::button;
use kit::patterns::{said, sheet};
use kit::tokens::space;

use super::plugin_title;
use crate::window::{float, in_sight, sink, sink_it};

struct Consent {
    scope: Route,
    plugin: Plugin,
    busy: bool,
    fault: Option<String>,
}

pub(super) fn ask(scope: Route, plugin: Plugin, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| Consent {
        scope,
        plugin,
        busy: false,
        fault: None,
    });
    float("plugins.consent", view, window, cx);
}

/// A command as it is typed; a part with a space in it stands in quotes.
fn typed(command: &[String]) -> String {
    let parts = command
        .iter()
        .map(|part| match part.contains(char::is_whitespace) {
            true => format!("{part:?}"),
            false => part.clone(),
        });
    parts.collect::<Vec<_>>().join(" ")
}

/// What the plugin runs and brings, by name; `local` has the binaries of this computer alone.
fn parts(plugin: &Plugin, local: bool) -> Vec<(&'static str, Vec<String>)> {
    let m = &plugin.manifest;
    let mut runs: Vec<_> = m.commands().map(|c| typed(c)).collect();
    if local {
        runs.extend(select_binary(m.binaries()).map(|b| format!("Binary: {}", b.url)));
    } else {
        let all = m.binaries().iter();
        runs.extend(all.map(|(target, b)| format!("Binary ({target}): {}", b.url)));
    }
    let hooks = m.hooks.iter();
    let hooks = hooks.map(|h| format!("{}: {}", h.id, h.on.join(", ")));
    let names = m.files.iter().flat_map(|f| {
        let extensions = f.extensions.iter().map(|ext| format!(".{ext}"));
        extensions.chain(f.names.iter().cloned())
    });
    let names = names.collect::<Vec<_>>().join(", ");
    let files = match m.files.is_empty() {
        true => vec![],
        false => vec![
            "Sends requests with your secrets to addresses you allow".into(),
            format!("Reads {names} files you open"),
        ],
    };
    let parts = [
        ("Runs", runs),
        ("Hooks", hooks.collect()),
        ("Secrets", m.secrets.iter().map(Secret::summary).collect()),
        ("Files", files),
        ("Skills", plugin.skills.clone()),
        ("Playbooks", plugin.playbooks.clone()),
    ];
    parts.into_iter().filter(|p| !p.1.is_empty()).collect()
}

impl Consent {
    fn allow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.busy, self.fault) = (true, None);
        let done = (self.scope).edit_plugin(cx, Edit::Approve((&self.plugin).into()));
        let list = kernel::plugins::list(cx, self.scope.clone());
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let done = done.await;
            list.update(cx, |list, cx| list.refresh(cx));
            match done {
                Ok(_) => _ = this.update_in(cx, |_, w, cx| sink_it(cx.entity_id(), w, cx)),
                Err(e) => crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                    (this.busy, this.fault) = (false, Some(why.to_owned()));
                    cx.notify();
                    in_sight(cx.entity_id(), cx)
                }),
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for Consent {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = plugin_title(&self.plugin);
        let place = match self.scope.id().is_local() {
            true => "this computer",
            false => "the other machine",
        };
        let parts = parts(&self.plugin, self.scope.id().is_local());
        let (title, says) = match parts.iter().any(|p| p.0 == "Runs") {
            true => (
                format!("Allow {name} to run code?"),
                format!(
                    "It runs as you on {place}: it can read, change and send anything you can. \
                     Programs it calls by name can change without asking again."
                ),
            ),
            false => (
                format!("Allow {name}'s skills and playbooks?"),
                "Agents read them and do what they say. Look at its files first.".into(),
            ),
        };
        let parts = parts.into_iter().map(|(name, lines)| {
            let id = SharedString::from(format!("plugins.consent.{name}").to_lowercase());
            column().gap(space::XS / 2.).child(small(name)).child(said(
                id,
                lines.join("\n"),
                Tone::Dim,
            ))
        });
        let fault = self.fault.clone();
        sheet("plugins.consent", title, |w, cx| sink(w, cx))
            .wide()
            .child(small(says).dim().wraps())
            .children(parts)
            .children(fault.map(|e| said("plugins.consent.fault", e, Tone::Bad)))
            .act(
                button("plugins.consent.cancel", "Not now")
                    .disabled(self.busy)
                    .on_click(|_, w, cx| sink(w, cx)),
            )
            .act(
                button("plugins.consent.allow", "Allow")
                    .main()
                    .busy(self.busy)
                    .on_click(cx.listener(|this, _, w, cx| this.allow(w, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use detached_core::adapters::target;
    use detached_core::plugins::{Binary, Exposure, FileHandler, Manifest, Mcp, Scope, State};

    fn binary(on: &str) -> Binary {
        Binary {
            url: format!("https://example.test/{on}"),
            sha256: String::new(),
            size: 1,
        }
    }

    #[test]
    fn consent_names_what_runs_with_its_binaries_and_the_files_it_reads() {
        let plugin = Plugin {
            scope: Scope::Global,
            dir: "/tmp/http".into(),
            hash: String::new(),
            state: State::Consent,
            shadowed: false,
            dev: false,
            from_catalog: false,
            has_source: false,
            git: None,
            settings: Default::default(),
            skills: vec![],
            playbooks: vec![],
            manifest: Manifest {
                detached: 3,
                id: "http".into(),
                name: "HTTP".into(),
                files: vec![FileHandler {
                    extensions: vec!["http".into(), "rest".into()],
                    names: vec![],
                    run: None,
                    private: Some("Requests".into()),
                }],
                mcp: Some(Mcp {
                    run: vec!["detached-http".into()],
                    prefix: None,
                    tools: None,
                    always_confirm: vec![],
                    exposure: Exposure::Direct,
                    binary: ["linux-x86_64", "macos-aarch64", &target()]
                        .map(|t| (t.to_owned(), binary(t)))
                        .into(),
                }),
                ..Default::default()
            },
        };
        let parts = parts(&plugin, true);
        let (_, files) = parts.iter().find(|p| p.0 == "Files").unwrap();
        assert_eq!(
            files,
            &[
                "Sends requests with your secrets to addresses you allow",
                "Reads .http, .rest files you open"
            ]
        );
        let here = format!("Binary: https://example.test/{}", target());
        assert_eq!(parts[0], ("Runs", vec!["detached-http".to_owned(), here]));
        let (_, runs) = &super::parts(&plugin, false)[0];
        for on in ["linux-x86_64", "macos-aarch64"] {
            assert!(runs.contains(&format!("Binary ({on}): https://example.test/{on}")));
        }
    }
}
