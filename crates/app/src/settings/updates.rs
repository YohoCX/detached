//! The Updates page: the running version, what the updater is doing, and its buttons.

use detached_core::error::Error;
use detached_core::update::{Install, RELEASES};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FontWeight, IntoElement, ParentElement, Render,
    Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{HostUpdateTarget, Machine, Scope, WriteOutcome};
use kernel::update::{self, HostAction, HostStatus, State, Update};
use kernel::workspace::Workspace;

use crate::{dock, terminal};
use ui::key_hints::HintClick;
use ui::page::{button, card, item, labeled, layout, primary};
use ui::{self, space, text, theme};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let mut page = Updates {
            warning: None,
            host: None,
            _update: cx.observe(&Update::global(cx), |_, _, cx| cx.notify()),
            _workspace: Workspace::observe(cx, Updates::follow),
        };
        page.follow(cx);
        page
    })
    .into()
}

fn restart(w: &mut Window, cx: &mut App) {
    dock::confirm_restart(
        |_, cx| Update::global(cx).update(cx, Update::apply_ready),
        w,
        cx,
    );
}

struct Updates {
    warning: Option<Vec<String>>,
    host: Option<Entity<HostUpdates>>,
    _update: Subscription,
    _workspace: Subscription,
}

impl Updates {
    fn follow(&mut self, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope().clone();
        if self
            .host
            .as_ref()
            .is_some_and(|host| host.read(cx).scope.id() == scope.id())
        {
            return;
        }
        self.host =
            (!scope.id().is_local() || update::serving_host(cx)).then(|| host_controls(scope, cx));
        cx.notify();
    }
}

/// What the page says the updater is doing.
fn status(u: &Update) -> String {
    let v = u.release.as_ref().map(|r| r.version.to_string());
    let v = v.unwrap_or_default();
    match (&u.install, &u.state) {
        (None, _) => "Updates are off: this build was not installed from a release package.".into(),
        (_, State::Idle) => "Not checked yet".into(),
        (_, State::Checking) => "Checking…".into(),
        (_, State::UpToDate) => "Up to date".into(),
        (Some(Install::Deb), State::Offered) => {
            format!("Detached {v} is out. The package manager updates it.")
        }
        (_, State::Offered) => format!("Detached {v} is available."),
        (_, s @ State::Downloading { received, .. }) => match s.percent() {
            Some(p) => format!("Downloading {v}: {p}%"),
            None => format!("Downloading {v}: {:.1} MB", *received as f64 / 1e6),
        },
        (_, State::Verifying) => format!("Verifying {v}…"),
        (_, State::Ready) => format!("Detached {v} is ready and installs on Restart now."),
        (_, State::Installing) => format!("Installing {v}…"),
        (_, State::Failed(e)) => e.clone(),
    }
}

impl Render for Updates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let update = Update::global(cx);
        let u = update.read(cx);
        let version = format!("Detached {}", u.feed.version);
        let (deb, state) = (u.install == Some(Install::Deb), &u.state);
        let offered = u.release.is_some() && matches!(state, State::Offered | State::Failed(_));
        let check = u.can_check();
        let failed = matches!(state, State::Failed(_));
        let act = move |f: fn(&mut Update, &mut Context<Update>)| {
            move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                Update::global(cx).update(cx, f)
            }
        };
        let label = div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(labeled("settings.update.version", version).font_weight(FontWeight::MEDIUM))
            .child(
                labeled("settings.update.state", status(u))
                    .text_size(text::small())
                    .text_color(if failed { t.error } else { t.muted }),
            );
        let main = item(label, None, cx)
            .when(offered && !deb, |r| {
                r.child(primary(
                    "settings.update.download",
                    "Download",
                    true,
                    cx,
                    act(Update::download),
                ))
            })
            .when(matches!(state, State::Downloading { .. }), |r| {
                r.child(button(
                    "settings.update.cancel",
                    "Cancel",
                    true,
                    cx,
                    act(|u, _| u.cancel()),
                ))
            })
            .when(*state == State::Ready, |r| {
                r.child(primary(
                    "settings.update.restart",
                    "Restart now",
                    self.warning.is_none(),
                    cx,
                    |this, w, cx| {
                        let live = [dock::running(cx), terminal::live(cx)].concat();
                        match live.is_empty() {
                            true => restart(w, cx),
                            false => this.warning = Some(live),
                        }
                        cx.notify();
                    },
                ))
            })
            .when(deb, |r| {
                r.child(button(
                    "settings.update.releases",
                    "Open releases page",
                    true,
                    cx,
                    |_, _, cx| crate::util::open_link(RELEASES, cx),
                ))
            })
            .when(u.install.is_some(), |r| {
                r.child(button(
                    "settings.update.check",
                    "Check now",
                    check,
                    cx,
                    act(Update::check),
                ))
            });
        let warning = self
            .warning
            .as_ref()
            .filter(|_| *state == State::Ready)
            .map(|live| {
                let text = format!("Restarting ends {}.", live.join(", "));
                let keep = |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                    this.warning = None;
                    cx.notify();
                };
                item(
                    labeled("settings.update.warning", text).text_color(t.warning),
                    None,
                    cx,
                )
                .child(button("settings.update.keep", "Not now", true, cx, keep))
                .child(button(
                    "settings.update.anyway",
                    "Restart anyway",
                    true,
                    cx,
                    move |this, w, cx| {
                        keep(this, w, cx);
                        restart(w, cx);
                    },
                ))
            });
        let rows = std::iter::once(main).chain(warning);
        let about = "New versions come from Detached's signed release feed.";
        let local_service = update::serving_host(cx) && Workspace::get(cx).scope().id().is_local();
        layout("settings.updates", "Updates", about, None, cx)
            .when(!local_service, |page| {
                page.child(card(
                    self.host.as_ref().map(|_| "This computer"),
                    None,
                    rows,
                    cx,
                ))
            })
            .children(self.host.clone())
    }
}

pub(super) fn host_controls(scope: Scope, cx: &mut App) -> Entity<HostUpdates> {
    cx.new(|cx| {
        let mut host = HostUpdates {
            scope,
            status: None,
            message: None,
            busy: false,
        };
        host.check(cx);
        host
    })
}

pub(super) struct HostUpdates {
    scope: Scope,
    status: Option<(HostUpdateTarget, HostStatus)>,
    message: Option<(String, bool)>,
    busy: bool,
}

impl HostUpdates {
    fn check(&mut self, cx: &mut Context<Self>) {
        self.status = None;
        self.message = None;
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

    fn ask(&self, action: HostAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target, _)) = &self.status else {
            return;
        };
        let (title, label) = match &action {
            HostAction::Install { version } => (
                format!("Update host to Detached {version}?"),
                "Update and restart host",
            ),
            HostAction::Restart => ("Restart host?".into(), "Restart host"),
        };
        let target = target.clone();
        let host = cx.weak_entity();
        let local = self.scope.id().is_local();
        let client_update = !local && matches!(&action, HostAction::Install { .. });
        let reason = if local {
            "Restarting closes this window and ends active turns and host terminal sessions."
        } else {
            "Restarting disconnects this client until the host returns. Active turns and host \
             terminal sessions end."
        };
        let (footer_target, footer_action, footer_host) =
            (target.clone(), action.clone(), host.clone());
        let layer = ui::Layer::new(
            "settings.hostUpdate.confirm",
            title,
            ui::overlay::Kind::sheet(ui::overlay::size::SHEET),
            move |_, _| {
                div()
                    .p(space::LG)
                    .flex()
                    .flex_col()
                    .gap(space::LG)
                    .child(reason)
                    .when(client_update, |sheet| {
                        sheet.child("This client will need a matching version to reconnect.")
                    })
                    .into_any_element()
            },
        )
        .footer(move |_, cx| {
            let (target, action, host) = (
                footer_target.clone(),
                footer_action.clone(),
                footer_host.clone(),
            );
            div()
                .px(space::LG)
                .py(space::MD)
                .flex()
                .flex_wrap()
                .justify_end()
                .gap(space::SM)
                .child(
                    ui::button("settings.hostUpdate.cancel", "Cancel", cx)
                        .test_support()
                        .on_hint_click(|_, w, cx| crate::shell::close_overlay(w, cx)),
                )
                .child(
                    ui::primary_button("settings.hostUpdate.accept", label, cx)
                        .test_support()
                        .on_hint_click(move |_, w, cx| {
                            crate::shell::close_overlay(w, cx);
                            host.update(cx, |host, cx| {
                                host.run(&target, action.clone(), cx);
                            })
                            .ok();
                        }),
                )
                .into_any_element()
        })
        .primary(move |w, cx| {
            crate::shell::close_overlay(w, cx);
            host.update(cx, |host, cx| {
                host.run(&target, action.clone(), cx);
            })
            .ok();
        });
        crate::shell::open_overlay(layer, window, cx);
    }

    fn run(&mut self, target: &HostUpdateTarget, action: HostAction, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let message = match action {
            HostAction::Install { .. } => "Updating host…",
            HostAction::Restart => "Restarting host…",
        };
        self.message = Some((message.into(), false));
        let done = target.confirm(cx, action);
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = done.await;
            this.update(cx, |host, cx| {
                host.busy = false;
                host.message = Some(match result {
                    WriteOutcome::Confirmed(()) => {
                        host.status = None;
                        ("Host restart requested".into(), false)
                    }
                    WriteOutcome::Refused(Error::Cancelled) => {
                        ("Host action cancelled".into(), false)
                    }
                    WriteOutcome::Refused(error) => (error.to_string(), true),
                    WriteOutcome::Unknown => {
                        host.status = None;
                        (
                            "The host disconnected before confirming the outcome. Check again after \
                             reconnecting."
                                .into(),
                            true,
                        )
                    }
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Render for HostUpdates {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let title = match &self.scope.id().machine {
            Machine::Local => "Host updates".to_string(),
            Machine::Host(host) => format!("Host updates · {host}"),
        };
        let status = self.status.as_ref().map(|(_, s)| s);
        let version = status.map(|s| format!("Detached {}", s.version));
        let offer = status.and_then(|s| s.offer.as_ref().ok()?.as_ref());
        let message = self
            .message
            .clone()
            .or_else(|| match status.map(|s| &s.offer) {
                Some(Ok(Some(v))) => Some((format!("Detached {v} is available"), false)),
                Some(Ok(None)) => Some(("No update available".into(), false)),
                Some(Err(error)) => Some((error.clone(), true)),
                _ if self.busy => Some(("Checking for updates…".into(), false)),
                _ => None,
            });
        let label = div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .children(version.map(|v| labeled("settings.hostUpdate.version", v)))
            .children(message.map(|(message, error)| {
                labeled("settings.hostUpdate.state", message)
                    .text_size(text::small())
                    .text_color(if error { t.error } else { t.muted })
            }));
        let row = item(label, None, cx)
            .when_some(offer.cloned(), |r, version| {
                r.child(primary(
                    "settings.hostUpdate.install",
                    "Update host…",
                    !self.busy,
                    cx,
                    move |this, w, cx| {
                        this.ask(
                            HostAction::Install {
                                version: version.clone(),
                            },
                            w,
                            cx,
                        );
                    },
                ))
            })
            .when(status.is_some(), |r| {
                r.child(button(
                    "settings.hostUpdate.restart",
                    "Restart host…",
                    !self.busy,
                    cx,
                    |this, w, cx| this.ask(HostAction::Restart, w, cx),
                ))
            })
            .child(button(
                "settings.hostUpdate.check",
                "Check now",
                !self.busy,
                cx,
                |this, _, cx| this.check(cx),
            ));
        card(Some(&title), None, [row], cx)
    }
}
