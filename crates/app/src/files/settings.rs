//! The Hidden files page of Settings: names the file tree hides in every repository.

use detached_core::git::files::{self, TreeSettings, literal_name};
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render, SharedString,
    Styled, Subscription, Window, div,
};
use kernel::activity::{Notice, ToastAction};
use kernel::calls::{FileSettingsEdit, Scope, ScopeId, WriteOutcome};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{row, small};
use kit::controls::{FieldEvent, FieldState, button, field};
use kit::patterns::{said, setting, settings, settings_page};

use crate::settings::on_host;

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let name = cx.new(|cx| FieldState::new(window, cx).placeholder(".env or *.log"));
        let typed = cx.subscribe_in(&name, window, |page: &mut Page, _, e, window, cx| match e {
            FieldEvent::PressEnter { .. } => page.add(window, cx),
            _ => cx.notify(),
        });
        Page {
            name,
            scope: Workspace::get(cx).scope().id().clone(),
            busy: false,
            fault: None,
            _changes: [
                typed,
                cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
                Workspace::observe(cx, |_: &mut Page, cx| cx.notify()),
            ],
        }
    })
    .into()
}

pub fn hide(scope: &Scope, name: String, cx: &mut App) {
    let done = scope.edit_file_settings(cx, FileSettingsEdit::HideName(name.clone()));
    let scope = scope.id().clone();
    kernel::spawn(cx, async move |cx| {
        let error = edit_error(done.await);
        cx.update(|cx| {
            if let Some(error) = error {
                kernel::activity::say(error, true, cx);
            } else {
                kernel::activity::notify(
                    Notice {
                        title: format!("{name} hidden in every repository"),
                        action: Some(("Undo".into(), ToastAction::ShowHiddenFile { scope, name })),
                        duration_ms: Some(10_000),
                        ..Notice::default()
                    },
                    cx,
                );
            }
        });
    })
    .detach();
}

pub(crate) fn restore_hidden(scope: &ScopeId, name: String, cx: &mut App) {
    let Some(scope) = crate::chat::route(scope, cx) else {
        return kernel::activity::say("Host workspace is unavailable", true, cx);
    };
    let done = scope.edit_file_settings(
        cx,
        FileSettingsEdit::Hidden {
            pattern: literal_name(&name),
            add: false,
        },
    );
    kernel::spawn(cx, async move |cx| {
        if let Some(error) = edit_error(done.await) {
            cx.update(|cx| kernel::activity::say(error, true, cx));
        }
    })
    .detach();
}

fn edit_error(outcome: WriteOutcome<()>) -> Option<String> {
    match outcome {
        WriteOutcome::Confirmed(()) => None,
        WriteOutcome::Refused(e) => Some(e.to_string()),
        WriteOutcome::Unknown => Some("The host did not confirm the settings change.".into()),
    }
}

struct Page {
    name: Entity<FieldState>,
    scope: ScopeId,
    busy: bool,
    fault: Option<SharedString>,
    _changes: [Subscription; 3],
}

impl Page {
    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pattern = self.name.read(cx).value().trim().to_string();
        self.fault = files::rule(&pattern).err().map(|e| e.to_string().into());
        if self.fault.is_none() && !pattern.is_empty() {
            self.write(pattern, true, window, cx);
        }
        cx.notify();
    }

    fn write(&mut self, pattern: String, add: bool, window: &mut Window, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope();
        if self.busy || scope.id() != &self.scope {
            return;
        }
        let sent = pattern.clone();
        let done = scope.edit_file_settings(cx, FileSettingsEdit::Hidden { pattern, add });
        self.busy = true;
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let fault = edit_error(done.await);
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if add && fault.is_none() && this.name.read(cx).value().trim() == sent {
                    this.name.update(cx, |f, cx| f.set_value("", window, cx));
                }
                this.fault = fault.map(Into::into);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hidden = Settings::in_scope(cx, &self.scope)
            .and_then(|s| s.block::<TreeSettings>("files"))
            .unwrap_or_default()
            .hidden;
        let rows = hidden.into_iter().enumerate().map(|(i, name)| {
            let shown = name.clone();
            let id = |part: &str| SharedString::from(format!("files.hidden.{part}.{i}"));
            let show = cx.listener(move |this, _, window, cx| {
                this.write(shown.clone(), false, window, cx);
            });
            setting(id("row"), name).file().control(
                button(id("remove"), "Show again")
                    .disabled(self.busy)
                    .on_click(show),
            )
        });
        let add = row()
            .items_start()
            .child(
                div()
                    .flex_1()
                    .child(field("files.hidden.input", &self.name, "A name to hide")),
            )
            .child(
                button("files.hidden.add", "Hide")
                    .busy(self.busy)
                    .grey(
                        self.name
                            .read(cx)
                            .value()
                            .trim()
                            .is_empty()
                            .then_some("Write a name first"),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
            );
        let fault = self.fault.clone();
        let fault = fault.map(|f| said("files.hidden.error", f, Tone::Bad));
        settings_page("settings.files", "Hidden files", [])
            .children(on_host("settings.files.host", &self.scope, cx))
            .child(
                settings()
                    .child(small("The file tree leaves them out in every repository").dim())
                    .child(add)
                    .children(fault)
                    .children(rows),
            )
    }
}
