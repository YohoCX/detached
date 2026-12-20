use detached_remote::{OwnedRelay, RelayUrl, Relays};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription, Task,
    WeakEntity, Window, div, prelude::FluentBuilder, px,
};
use kernel::calls::{Scope, SettingsEdit};

use super::remote::pair::{error_line, fingerprint_pills, section_label, sheet_header};
use super::remote::setup::parse_relay_code;
use super::remote::{RelayProbe, probe_relay};
use super::{RemotePage, shell};
use ui::key_hints::HintClick;
use ui::overlay::{Kind, Layer};
use ui::theme::mono;
use ui::{self, Signal, space, text, theme};

const ADD_SERVER_ID: &str = "remote.addServer";
const SHEET_WIDTH: gpui_kit::Pixels = px(540.);

enum AddServerState {
    Idle,
    Checking(String),
    Checked {
        domain: String,
        url: RelayUrl,
        code: String,
        probe: RelayProbe,
    },
    Enrolling(String),
    Failed(String),
}

struct AddServerSheet {
    scope: Scope,
    host_name: String,
    relays: Relays,
    page: Option<WeakEntity<RemotePage>>,
    input: Entity<InputState>,
    state: AddServerState,
    _task: Option<Task<()>>,
    _sub: Subscription,
}

impl AddServerSheet {
    fn new(
        scope: Scope,
        host_name: String,
        relays: Relays,
        page: Option<WeakEntity<RemotePage>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("dtch-srv-1:your-server.example.dev:…")
        });
        let sub = cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.check(cx),
            InputEvent::Change if !matches!(this.state, AddServerState::Idle) => {
                this.state = AddServerState::Idle;
                cx.notify();
            }
            _ => {}
        });
        Self {
            scope,
            host_name,
            relays,
            page,
            input,
            state: AddServerState::Idle,
            _task: None,
            _sub: sub,
        }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).value().to_string();
        let (domain, url, code) = match parse_relay_code(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                self.state = AddServerState::Failed(err.to_string());
                cx.notify();
                return;
            }
        };
        self.state = AddServerState::Checking(domain.clone());
        let probe = probe_relay(url.clone(), cx);
        self._task = Some(cx.spawn(async move |this, cx| {
            let result = probe.await;
            _ = this.update(cx, |this, cx| {
                this.state = match result {
                    Ok(probe) => AddServerState::Checked {
                        domain,
                        url,
                        code,
                        probe,
                    },
                    Err(err) => AddServerState::Failed(err.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn enroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let AddServerState::Checked {
            domain,
            url,
            code,
            probe,
        } = &self.state
        else {
            return;
        };
        let (domain, url, code, probe) = (domain.clone(), url.clone(), code.clone(), probe.clone());
        let mut next = self.relays.clone();
        if !next.owned.iter().any(|r| r.url == url) {
            next.owned.push(OwnedRelay {
                url: url.clone(),
                id: probe.id,
            });
        }
        let Ok(value) = serde_json::to_value(&next) else {
            self.state = AddServerState::Failed("Could not serialize relay settings.".into());
            cx.notify();
            return;
        };
        self.state = AddServerState::Enrolling(domain.clone());
        let scope = self.scope.clone();
        let enroll = scope.enroll_relay(cx, url.to_string(), probe.id.to_string(), code);
        let page = self.page.clone();
        self._task = Some(cx.spawn_in(window, async move |this, cx| {
            if let Err(err) = enroll.await {
                _ = this.update_in(cx, |this, _, cx| {
                    this.state = AddServerState::Failed(err.to_string());
                    cx.notify();
                });
                return;
            }
            let save =
                cx.update(|_, cx| scope.edit_settings(cx, SettingsEdit::RemoteRelays(value)));
            let result = match save {
                Ok(task) => task.await,
                Err(_) => return,
            };
            _ = this.update_in(cx, |this, window, cx| match result {
                Ok(_) => {
                    if let Some(page) = &page {
                        _ = page.update(cx, |p, cx| {
                            p.feedback = Some((
                                format!("Added {domain} ({} ms) to relay list", probe.latency_ms),
                                false,
                            ));
                            p.refresh_info(cx);
                            cx.notify();
                        });
                    }
                    shell::close_overlay(window, cx);
                }
                Err(err) => {
                    this.state = AddServerState::Failed(err.to_string());
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }
}

impl Render for AddServerSheet {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let can_add = matches!(self.state, AddServerState::Checked { .. });
        let status: AnyElement = match &self.state {
            AddServerState::Idle => div()
                .text_size(text::small())
                .text_color(t.muted)
                .child("Paste the one-time code printed by detached-server and click Check to verify its four-word fingerprint.")
                .into_any_element(),
            AddServerState::Checking(domain) => div()
                .flex()
                .items_center()
                .gap(space::SM)
                .text_size(text::small())
                .text_color(t.muted)
                .child(ui::signal_dot(Signal::Pulse, cx))
                .child(format!("Checking {domain}…"))
                .into_any_element(),
            AddServerState::Enrolling(domain) => div()
                .flex()
                .items_center()
                .gap(space::SM)
                .text_size(text::small())
                .text_color(t.muted)
                .child(ui::signal_dot(Signal::Pulse, cx))
                .child(format!("Enrolling {} with {domain}…", self.host_name))
                .into_any_element(),
            AddServerState::Checked { domain, probe, .. } => {
                let fp_label = probe.fingerprint.join(" · ");
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .text_size(text::small())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child(ui::signal_dot(Signal::Ready, cx))
                            .child(format!("{domain} · {} ms · TLS", probe.latency_ms)),
                    )
                    .child(fingerprint_pills(
                        "remote.addServer.fingerprint",
                        &probe.fingerprint,
                        &fp_label,
                        cx,
                    ))
                    .child(
                        div()
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(format!(
                                "Closed to strangers: only {} and its paired devices can use this relay.",
                                self.host_name
                            )),
                    )
                    .into_any_element()
            }
            AddServerState::Failed(err) => error_line("remote.addServer.error", err.clone(), cx),
        };

        let body = div()
            .p(space::XL)
            .flex()
            .flex_col()
            .gap(space::LG)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .child(section_label("One-time code from detached-server", cx))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .font_family(mono(cx))
                                    .child(ui::input(&self.input, cx).id("remote.addServer.code")),
                            )
                            .child(
                                ui::button("remote.addServer.check", "Check", cx)
                                    .test_support()
                                    .role(Role::Button)
                                    .aria_label("Check")
                                    .on_hint_click(cx.listener(|this, _, _, cx| this.check(cx))),
                            ),
                    ),
            )
            .child(ui::card(div(), cx).p(space::LG).child(status));
        let footer = div()
            .px(space::XL)
            .py(space::LG)
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(space::MD)
            .child(
                ui::quiet_button("remote.addServer.cancel", "Cancel", cx)
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Cancel")
                    .on_hint_click(|_, w, cx| shell::close_overlay(w, cx)),
            )
            .child(
                ui::disabled(
                    ui::primary_button("remote.addServer.confirm", "Add server", cx)
                        .role(Role::Button)
                        .aria_label("Add server")
                        .when(!can_add, |b| b.opacity(0.5))
                        .on_hint_click(cx.listener(|this, _, w, cx| this.enroll(w, cx))),
                    !can_add,
                )
                .test_support(),
            )
            .into_any_element();
        ui::pinned(body, footer, cx)
            .id("remote.addServer.sheet")
            .test_support()
    }
}

pub(super) fn open_add_server_sheet(
    scope: Scope,
    host_name: String,
    relays: Relays,
    page: Option<WeakEntity<RemotePage>>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| AddServerSheet::new(scope, host_name.clone(), relays, page, window, cx));
    let body = view.clone();
    let primary_view = view.clone();
    let layer = Layer::new(
        ADD_SERVER_ID,
        "Add a relay server",
        Kind::sheet(SHEET_WIDTH),
        move |_, _| body.clone().into_any_element(),
    )
    .fixed()
    .primary(move |w, cx| primary_view.update(cx, |this, cx| this.enroll(w, cx)))
    .watch(&view)
    .header(move |_, cx| {
        sheet_header(
            None,
            "Add a relay server".into(),
            format!("Pair an own detached-server with {host_name}"),
            None,
            cx,
        )
    });
    crate::window::show_overlay(layer, window, cx);
}
