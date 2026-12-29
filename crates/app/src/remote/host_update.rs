//! The version of a machine, its update and its restart.

use detached_core::error::Error;
use gpui_kit::{
    App, AppContext, Context, Entity, IntoElement, ParentElement, Render, Task, Window,
    prelude::FluentBuilder,
};
use kernel::calls::{HostUpdateTarget, Scope, WriteOutcome};
use kernel::update::{HostAction, HostStatus};
use kit::Tone;
use kit::controls::button;
use kit::patterns::{banner, setting, settings};

pub(super) fn host_updates(scope: Scope, cx: &mut App) -> Entity<HostUpdates> {
    cx.new(|cx| {
        let mut host = HostUpdates {
            scope,
            reachable: true,
            status: None,
            message: None,
            busy: false,
            asks: None,
        };
        host.check(cx);
        host
    })
}

pub(super) struct HostUpdates {
    scope: Scope,
    reachable: bool,
    status: Option<(HostUpdateTarget, HostStatus)>,
    message: Option<(String, bool)>,
    busy: bool,
    /// What waits for a yes.
    asks: Option<HostAction>,
}

impl HostUpdates {
    pub(super) fn set_scope(&mut self, scope: Scope, reachable: bool, cx: &mut Context<Self>) {
        let back = !self.reachable && reachable;
        let stale = self
            .status
            .as_ref()
            .is_some_and(|(target, _)| target.is_stale(&scope));
        self.scope = scope;
        self.reachable = reachable;
        if stale {
            self.status = None;
        }
        if (back || stale) && reachable && !self.busy && self.status.is_none() {
            self.check(cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn active(&self) -> bool {
        self.busy || self.message.is_some()
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        self.message = None;
        self.asks = None;
        self.busy = true;
        let checked = self.scope.check_host_update(cx);
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = checked.await;
            this.update(cx, |host, cx| {
                host.busy = false;
                match result {
                    Ok(status) => host.status = Some(status),
                    Err(error) => host.message = Some((error.to_string(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(action), Some((target, _)), false) = (self.asks.take(), &self.status, self.busy)
        else {
            return;
        };
        let target = target.clone();
        cx.notify();
        if !self.scope.id().is_local() {
            self.apply(action, target, cx).detach();
            return;
        }
        let this = cx.entity().downgrade();
        let apply = move |_: &mut Window, cx: &mut App| {
            this.update(cx, |host, cx| host.apply(action, target, cx))
                .unwrap_or_else(|_| Task::ready(false))
        };
        window.defer(cx, |w, cx| super::api::confirm_host_restart(apply, w, cx));
    }

    fn apply(
        &mut self,
        action: HostAction,
        target: HostUpdateTarget,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.busy = true;
        let message = match action {
            HostAction::Install { .. } => "Updating host…",
            HostAction::Restart => "Restarting host…",
        };
        self.message = Some((message.into(), false));
        let done = target.confirm(cx, action);
        cx.notify();
        let this = cx.entity().downgrade();
        kernel::spawn_or(
            cx,
            || false,
            async move |cx| {
                let result = done.await;
                let ok = !matches!(result, WriteOutcome::Refused(_));
                _ = this.update(cx, |host, cx| {
                    host.busy = false;
                    if ok {
                        host.status = None;
                    }
                    cx.notify();
                });
                let (words, failed) = match result {
                    WriteOutcome::Confirmed(()) => ("Host restart requested".into(), false),
                    WriteOutcome::Refused(Error::Cancelled) => {
                        ("Host action cancelled".into(), false)
                    }
                    WriteOutcome::Refused(error) => (error.to_string(), true),
                    WriteOutcome::Unknown => (
                        "The host disconnected before confirming the outcome. Check again after \
                     reconnecting."
                            .into(),
                        true,
                    ),
                };
                let show = |host: &mut Self, words: &str, cx: &mut Context<Self>| {
                    host.message = Some((words.to_owned(), failed));
                    cx.notify();
                    crate::window::in_sight(cx.entity_id(), cx)
                };
                match failed {
                    true => crate::tell(&this, cx, words, show),
                    false => _ = this.update(cx, |host, cx| show(host, &words, cx)),
                }
                ok
            },
        )
    }
}

impl HostUpdates {
    fn news(&self) -> Option<(String, bool)> {
        self.message.clone().or_else(|| {
            let status = self.status.as_ref().map(|(_, s)| s);
            Some(match status {
                Some(s) if !s.service => ("Update it on that machine".into(), false),
                Some(s) => match &s.offer {
                    Ok(Some(v)) => (format!("Detached {v} is available"), false),
                    Ok(None) => ("No update available".into(), false),
                    Err(error) => (error.clone(), true),
                },
                None if self.busy => ("Checking for updates…".into(), false),
                None => return None,
            })
        })
    }

    fn question(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let local = self.scope.id().is_local();
        let ends = match local {
            true => match super::api::running(cx) {
                live if !live.is_empty() => {
                    format!("This closes the window and ends {}.", live.join(", "))
                }
                _ => "This closes the window.".into(),
            },
            false => {
                "Running turns and processes on it end; terminals stay, and this window waits for it."
                    .into()
            }
        };
        let (text, yes) = match self.asks.as_ref()? {
            HostAction::Install { version } => {
                let both = match local {
                    true => "",
                    false => " This computer needs the same version to connect again.",
                };
                (
                    format!("Update it to Detached {version} and restart? {ends}{both}"),
                    "Update and restart",
                )
            }
            HostAction::Restart => (format!("Restart it? {ends}"), "Restart"),
        };
        let cancel = cx.listener(|this, _, _, cx| {
            this.asks = None;
            cx.notify();
        });
        Some(
            banner("settings.hostUpdate.confirm", text)
                .tone(Tone::Waits)
                .button(
                    button("settings.hostUpdate.cancel", "Cancel")
                        .quiet()
                        .on_click(cancel),
                )
                .button(
                    button("settings.hostUpdate.accept", yes)
                        .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                ),
        )
    }
}

impl Render for HostUpdates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status.as_ref().map(|(_, s)| s);
        let service = status.is_some_and(|s| s.service);
        let version = status.map_or("Detached".into(), |s| format!("Detached {}", s.version));
        let offer = status
            .filter(|s| s.service)
            .and_then(|s| s.offer.as_ref().ok()?.clone());
        let ask = |id, label, action: HostAction| {
            button(id, label)
                .disabled(self.busy || !self.reachable)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.asks = Some(action.clone());
                    cx.notify();
                }))
        };
        let row = setting("settings.hostUpdate.version", version)
            .when_some(self.news(), |r, (text, bad)| {
                let r = r.says("settings.hostUpdate.state", text);
                if bad { r.tone(Tone::Bad) } else { r }
            })
            .when_some(offer, |r, version| {
                let install = HostAction::Install { version };
                r.control(ask("settings.hostUpdate.install", "Update", install).main())
            })
            .when(service, |r| {
                r.control(ask(
                    "settings.hostUpdate.restart",
                    "Restart",
                    HostAction::Restart,
                ))
            })
            .control(
                button("settings.hostUpdate.check", "Check now")
                    .disabled(self.busy || !self.reachable)
                    .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
            );
        settings().child(row).children(self.question(cx))
    }
}
