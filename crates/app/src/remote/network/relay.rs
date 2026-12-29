//! A relay of one's own: its code, its four words, then the machine uses it.

use detached_core::error::{Error, Result};
use detached_remote::{OwnedRelay, RelayUrl, parse_enrollment_code};

use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render, Styled,
    Subscription, Task, Window,
};
use kernel::calls::Scope;
use kit::Tone;
use kit::basis::{column, row};
use kit::controls::{FieldEvent, FieldState, button, field};
use kit::patterns::{said, setting};

use super::{relays, save_relays};
use crate::remote::{RelayProbe, probe_relay};

pub(super) struct Closed;

pub(super) struct Adding {
    scope: Scope,
    code: Entity<FieldState>,
    /// The relay that answered, its words shown.
    found: Option<(RelayUrl, String, RelayProbe)>,
    fault: Option<String>,
    busy: bool,
    task: Option<Task<()>>,
    _typed: Subscription,
}

impl EventEmitter<Closed> for Adding {}

pub(super) fn adding(scope: Scope, window: &mut Window, cx: &mut App) -> Entity<Adding> {
    cx.new(|cx| {
        let code = cx.new(|cx| FieldState::new(window, cx).placeholder("dtch-srv-1:…"));
        code.update(cx, |code, cx| code.focus(window, cx));
        let typed = cx.subscribe(&code, |this: &mut Adding, _, e: &FieldEvent, cx| match e {
            FieldEvent::PressEnter { .. } if this.busy => {}
            FieldEvent::PressEnter { .. } if this.found.is_some() => this.add(cx),
            FieldEvent::PressEnter { .. } => this.check(cx),
            FieldEvent::Change => {
                (this.found, this.fault) = (None, None);
                cx.notify();
            }
            _ => {}
        });
        Adding {
            scope,
            code,
            found: None,
            fault: None,
            busy: false,
            task: None,
            _typed: typed,
        }
    })
}

fn parse(raw: &str) -> Result<(RelayUrl, String)> {
    let code = raw.trim();
    let url = parse_enrollment_code(code)
        .and_then(|(domain, _)| format!("https://{domain}").parse().ok())
        .ok_or_else(|| {
            Error::Other("This is not a code of detached-server: it starts with dtch-srv-1".into())
        })?;
    Ok((url, code.to_owned()))
}

impl Adding {
    fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (url, code) = match parse(&self.code.read(cx).value()) {
            Ok(parsed) => parsed,
            Err(e) => {
                self.fault = Some(e.to_string());
                return cx.notify();
            }
        };
        (self.busy, self.fault) = (true, None);
        let probe = probe_relay(url.clone(), cx);
        self.task = Some(cx.spawn(async move |this, cx| {
            let probe = probe.await;
            _ = this.update(cx, |this, cx| {
                this.busy = false;
                match probe {
                    Ok(probe) => this.found = Some((url, code, probe)),
                    Err(e) => this.fault = Some(e.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some((url, code, probe)) = self.found.clone() else {
            return;
        };
        self.busy = true;
        let scope = self.scope.clone();
        let enrolled = scope.enroll_relay(cx, url.to_string(), probe.id.to_string(), code);
        kernel::spawn_entity(cx, async move |this, cx| {
            // The code works once: what it gave is kept whatever became of the form.
            let added = match enrolled.await {
                Ok(_) => {
                    let saved = cx.update(|cx| {
                        let mut relays = relays(&scope, cx);
                        relays.owned.retain(|r| r.url != url);
                        relays.owned.push(OwnedRelay { url, id: probe.id });
                        save_relays(&scope, &relays, cx)
                    });
                    saved.await
                }
                Err(e) => Err(e),
            };
            match added {
                Ok(()) => _ = this.update(cx, |_, cx| cx.emit(Closed)),
                Err(e) => crate::tell(&this, cx, e.to_string(), |this, why, cx| {
                    (this.busy, this.fault) = (false, Some(why.to_owned()));
                    cx.notify();
                    crate::window::in_sight(cx.entity_id(), cx)
                }),
            }
        })
        .detach();
        cx.notify();
    }
}

impl Render for Adding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cancel = button("network.relay.cancel", "Cancel")
            .quiet()
            .disabled(self.busy)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed)));
        let go = match self.found {
            Some(_) => button("network.relay.enroll", "Same words")
                .main()
                .on_click(cx.listener(|this, _, _, cx| this.add(cx))),
            None => button("network.relay.check", "Continue")
                .main()
                .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
        };
        let words = self.found.as_ref().map(|(_, _, probe)| {
            let words = probe.fingerprint.join(" · ");
            said(
                "network.relay.words",
                format!(
                    "It answers in {} ms. Its terminal shows {words}?",
                    probe.latency_ms
                ),
                Tone::Ink,
            )
        });
        setting("network.relay.new", "Code of the relay")
            .about("Run detached-server on a server of yours: it prints the code")
            .under(
                column()
                    .w_full()
                    .child(field("network.relay.code", &self.code, "Code").disabled(self.busy))
                    .children(words)
                    .children(
                        (self.fault.clone()).map(|e| said("network.relay.fault", e, Tone::Bad)),
                    )
                    .child(row().justify_end().child(cancel).child(go.busy(self.busy))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_names_the_relay() {
        let code = format!("dtch-srv-1:relay.example.dev:{}", "ab".repeat(32));
        let (url, same) = parse(&format!("  {code}\n")).unwrap();
        assert_eq!(url.as_str(), "https://relay.example.dev/");
        assert_eq!(same, code);
        assert!(parse("dtch-srv-1:relay.example.dev:short").is_err());
        assert!(parse("").is_err());
    }
}
