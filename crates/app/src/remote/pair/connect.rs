mod view;

use std::time::{Duration, Instant, UNIX_EPOCH};

use detached_core::error::{Error, Result};
use detached_core::remote::shared_words;
use detached_remote::{EndpointId, OwnedRelay, RelayGrant, RelayUrl};
use futures::channel::oneshot;
use gpui_kit::{AppContext, AsyncApp, Context, Entity, Subscription, Task, Window};
use kernel::calls::{Machine, Pipe};
use kernel::remote::{LinkState, Remote, knock};
use kernel::workspace::Workspace;
use kit::input::{InputEvent, InputState};

use super::super::{
    client, client_fingerprint, client_id, connect, host_name, open, remember_host,
};
use super::{
    Invitation, PairConfig, PipeOpener, deadline_from, endpoint_addr, own_name, pipe_opener,
};

enum ConnectStep {
    /// What is to be connected.
    Choose,
    /// Where the code of `self.way` is pasted.
    Paste,
    Waiting {
        invitation: Box<Invitation>,
        device_name: String,
        deadline: Option<Instant>,
        status: WaitStatus,
    },
    Connected {
        invitation: Box<Invitation>,
        device_name: String,
        remote: Entity<Remote>,
    },
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Way {
    Computer,
    Server,
}

enum WaitStatus {
    Knocking,
    /// Both sides read the words; `say` is gone once this one has answered.
    Words {
        words: [String; 4],
        say: Option<oneshot::Sender<bool>>,
    },
    /// An older host asks nothing here: its owner compares this computer's own words.
    OwnWords([String; 4]),
    Syncing,
    Failed(Failure),
}

enum After {
    Retry,
    Another,
    Done,
}

struct Failure {
    what: &'static str,
    /// What to check.
    check: String,
    after: After,
}

impl Failure {
    fn of(detail: &str) -> Self {
        use detached_core::said::Knock;
        let (what, check, after) = match Knock::from(detail) {
            Knock::Denied(_) => (
                "They said no",
                "Nothing was connected. Ask who is at the other computer.".into(),
                After::Another,
            ),
            Knock::Differ(_) => (
                "The words differ",
                "Nothing was connected: someone may stand between the two. Make a new code there and try once more.".into(),
                After::Another,
            ),
            Knock::AccessOff(_) => (
                "It lets nobody in",
                "On the other computer turn on Settings › Network › Let other computers in.".into(),
                After::Retry,
            ),
            Knock::Expired(_) => (
                "The code is over",
                "A code works once, for five minutes. Make a new one there.".into(),
                After::Another,
            ),
            Knock::Version(words) => ("The versions differ", words, After::Another),
            Knock::NoAnswer(_) => (
                "It did not answer",
                "Check that the other computer is on, is online and has Detached running.".into(),
                After::Retry,
            ),
            Knock::Other(words) => ("It could not be connected", words, After::Retry),
        };
        Self { what, check, after }
    }

    fn paired_offline() -> Self {
        Self {
            what: "Paired, waiting for it to answer",
            check: "This computer is paired and will connect as soon as the other one answers."
                .into(),
            after: After::Done,
        }
    }
}

pub(super) struct ConnectSheet {
    code_input: Entity<InputState>,
    name_input: Entity<InputState>,
    step: ConnectStep,
    way: Way,
    /// Under the code, and under the name.
    faults: [Option<String>; 2],
    _knock_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _remote_sub: Option<Subscription>,
    _input_subs: Vec<Subscription>,
}

impl ConnectSheet {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let typed = cx.default_global::<PairConfig>().typed.clone();
        let (step, way, code) = match typed {
            Some((way, code)) => (ConnectStep::Paste, way, code),
            None => (ConnectStep::Choose, Way::Computer, String::new()),
        };
        let code_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("dtch-inv-1:…")
                .default_value(code)
        });
        let name_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Device name")
                .default_value(own_name())
        });
        let code_sub = cx.subscribe(&code_input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.decode_and_continue(cx),
            InputEvent::Change => {
                let code = this.code_input.read(cx).value().to_string();
                if matches!(this.step, ConnectStep::Paste) {
                    let typed = (!code.is_empty()).then_some((this.way, code));
                    cx.global_mut::<PairConfig>().typed = typed;
                }
                this.faults[0] = None;
                cx.notify();
            }
            _ => {}
        });
        let name_sub = cx.subscribe(&name_input, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.decode_and_continue(cx),
            InputEvent::Change if this.faults[1].take().is_some() => cx.notify(),
            _ => {}
        });
        let listings_sub = Workspace::observe_listings(cx, |_, cx| cx.notify());
        code_input.update(cx, |code, cx| code.select_all(window, cx));
        Self {
            code_input,
            name_input,
            step,
            way,
            faults: [None, None],
            _knock_task: None,
            _tick_task: None,
            _remote_sub: None,
            _input_subs: vec![code_sub, name_sub, listings_sub],
        }
    }

    fn choose(&mut self, way: Way, window: &mut Window, cx: &mut Context<Self>) {
        self.way = way;
        self.step = ConnectStep::Paste;
        let input = self.code_input.clone();
        window.defer(cx, move |window, cx| {
            input.update(cx, |input, cx| input.focus(window, cx))
        });
        cx.notify();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.stop();
        self.step = ConnectStep::Choose;
        cx.notify();
    }

    /// Dropping the request takes it back from the host.
    fn stop(&mut self) {
        self._knock_task = None;
        self._tick_task = None;
        self._remote_sub = None;
        self.faults = [None, None];
    }

    /// Asks for a code again, with the last one kept when `same`.
    fn retry(&mut self, same: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.stop();
        self.choose(self.way, window, cx);
        if same {
            return self.decode_and_continue(cx);
        }
        cx.global_mut::<PairConfig>().typed = None;
        self.code_input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn say(&mut self, same: bool, cx: &mut Context<Self>) {
        let ConnectStep::Waiting { status, .. } = &mut self.step else {
            return;
        };
        let WaitStatus::Words { say, .. } = status else {
            return;
        };
        if let Some(say) = say.take() {
            _ = say.send(same);
        }
        cx.notify();
    }

    fn decode_and_continue(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.step, ConnectStep::Paste) {
            return;
        }
        let raw = self.code_input.read(cx).value().to_string();
        let name = self.name_input.read(cx).value().trim().to_owned();
        self.faults = match Invitation::decode(&raw) {
            Err(e) => [Some(e.to_string()), None],
            Ok(_) if name.is_empty() => [None, Some("Give this computer a name".into())],
            Ok(_) if name.len() > 128 => [None, Some("The name is too long".into())],
            Ok(invitation) => return self.knock(invitation, name, cx),
        };
        cx.notify();
    }

    fn knock(&mut self, invitation: Invitation, device_name: String, cx: &mut Context<Self>) {
        let deadline = invitation
            .ttl
            .map(|secs| deadline_from(Some(secs), UNIX_EPOCH, cx))
            .or_else(|| {
                invitation
                    .expires_at
                    .map(|secs| deadline_from(None, UNIX_EPOCH + Duration::from_secs(secs), cx))
            });
        self.faults = [None, None];
        self.step = ConnectStep::Waiting {
            invitation: Box::new(invitation.clone()),
            device_name: device_name.clone(),
            deadline,
            status: WaitStatus::Knocking,
        };
        if deadline.is_some_and(|d| d <= cx.background_executor().now()) {
            return self.fail_knock("Invitation expired", cx);
        }
        if deadline.is_some() {
            self.start_tick(cx);
        }
        let opener = pipe_opener(cx);
        self._knock_task = Some(cx.spawn(async move |this, cx| {
            let pipe = match open_knock_pipe(&invitation, opener.clone(), cx).await {
                Ok(pipe) => pipe,
                Err(err) => {
                    _ = this.update(cx, |this, cx| this.fail_knock(&err.to_string(), cx));
                    return;
                }
            };
            let pairing = match knock(pipe, invitation.code.clone(), device_name.clone(), cx).await
            {
                Ok(pairing) => pairing,
                Err(err) => {
                    _ = this.update(cx, |this, cx| this.fail_knock(&err.to_string(), cx));
                    return;
                }
            };
            let ttl = pairing.knock.ttl;
            let expires_at = pairing.knock.expires_at;
            let both = pairing.knock.host.is_some();
            let (say, said) = oneshot::channel();
            _ = this.update(cx, |this, cx| {
                let next = deadline_from(ttl, expires_at, cx);
                let own = client_id(cx).unwrap_or_default();
                if let ConnectStep::Waiting {
                    deadline, status, ..
                } = &mut this.step
                {
                    *deadline = Some(next);
                    *status = match both {
                        true => WaitStatus::Words {
                            words: shared_words(&invitation.host, &own),
                            say: Some(say),
                        },
                        false => WaitStatus::OwnWords(client_fingerprint(cx)),
                    };
                }
                this.start_tick(cx);
                cx.notify();
            });
            let same = async move { said.await.unwrap_or(false) };
            match pairing.wait(same).await {
                Ok(()) => {
                    _ = this.update(cx, |this, cx| {
                        this.on_approved(invitation, device_name, opener, cx);
                    });
                }
                Err(err) => {
                    _ = this.update(cx, |this, cx| this.fail_knock(&err.to_string(), cx));
                }
            }
        }));
        cx.notify();
    }

    fn on_approved(
        &mut self,
        invitation: Invitation,
        device_name: String,
        opener: Option<PipeOpener>,
        cx: &mut Context<Self>,
    ) {
        self._tick_task = None;
        let Some(addr) = endpoint_addr(&invitation) else {
            self.fail_knock("The code has no address", cx);
            return;
        };
        let remote = match opener {
            Some(open_fn) => {
                let inv = invitation.clone();
                Remote::connect(
                    invitation.host.clone(),
                    invitation.workspace.clone(),
                    move || std::future::ready(open_fn(&inv)),
                    cx,
                )
            }
            None => connect(addr.clone(), invitation.workspace.clone(), cx),
        };
        // A machine that is known keeps the name the person gave it.
        let name = match host_name(&invitation.host, cx) {
            id if id == invitation.host => invitation.name.clone(),
            name => name.to_owned(),
        };
        remember_host(name, addr, remote.clone(), cx);
        cx.global_mut::<PairConfig>().typed = None;
        for link in Remote::all(cx) {
            let link = link.read(cx);
            let same_host =
                matches!(&link.scope().id().machine, Machine::Host(id) if id == &invitation.host);
            let fresh = link.state() == &LinkState::Connecting && link.attempt() == 0;
            if same_host && link.state() != &LinkState::Online && !fresh {
                link.retry();
            }
        }
        if remote.read(cx).state() == &LinkState::Online {
            self.step = ConnectStep::Connected {
                invitation: Box::new(invitation),
                device_name,
                remote,
            };
            cx.notify();
            return;
        }
        if !matches!(
            remote.read(cx).state(),
            LinkState::Connecting | LinkState::Reconnecting
        ) {
            remote.read(cx).retry();
        }
        self._remote_sub = Some(cx.observe(&remote, |this, remote, cx| {
            this.check_remote_sync(remote, cx);
        }));
        self.step = ConnectStep::Waiting {
            invitation: Box::new(invitation),
            device_name,
            deadline: None,
            status: WaitStatus::Syncing,
        };
        cx.notify();
    }

    fn check_remote_sync(&mut self, remote: Entity<Remote>, cx: &mut Context<Self>) {
        let state = remote.read(cx).state().clone();
        match state {
            LinkState::Online => {
                self._remote_sub = None;
                let prev = std::mem::replace(&mut self.step, ConnectStep::Choose);
                if let ConnectStep::Waiting {
                    invitation,
                    device_name,
                    ..
                } = prev
                {
                    self.step = ConnectStep::Connected {
                        invitation,
                        device_name,
                        remote,
                    };
                }
                cx.notify();
            }
            LinkState::Refused(access) => {
                self._remote_sub = None;
                self.fail_knock(&Error::from(access).to_string(), cx);
            }
            LinkState::Incompatible { client, host } => {
                self._remote_sub = None;
                self.fail_knock(&client.mismatch(&host), cx);
            }
            LinkState::Down => {
                self._remote_sub = None;
                self._knock_task = None;
                self._tick_task = None;
                if let ConnectStep::Waiting { status, .. } = &mut self.step {
                    *status = WaitStatus::Failed(Failure::paired_offline());
                    cx.notify();
                }
            }
            LinkState::Connecting | LinkState::Reconnecting => {}
        }
    }

    fn fail_knock(&mut self, detail: &str, cx: &mut Context<Self>) {
        self._knock_task = None;
        self._tick_task = None;
        if let ConnectStep::Waiting { status, .. } = &mut self.step {
            *status = WaitStatus::Failed(Failure::of(detail));
            cx.notify();
        }
    }

    fn start_tick(&mut self, cx: &mut Context<Self>) {
        self._tick_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let wait = this
                    .update(cx, |this, cx| {
                        let now = cx.background_executor().now();
                        match &mut this.step {
                            ConnectStep::Waiting {
                                deadline: Some(d),
                                status,
                                ..
                            } if !matches!(status, WaitStatus::Failed(_) | WaitStatus::Syncing) => {
                                let rem = d.saturating_duration_since(now);
                                if rem.is_zero() {
                                    *status = WaitStatus::Failed(Failure::of("Invitation expired"));
                                    this._knock_task = None;
                                    cx.notify();
                                    None
                                } else {
                                    cx.notify();
                                    Some(rem.min(Duration::from_secs(1)))
                                }
                            }
                            _ => None,
                        }
                    })
                    .ok()
                    .flatten();
                let Some(delay) = wait else {
                    break;
                };
                cx.background_executor().timer(delay).await;
            }
        }));
    }

    /// The name of the sheet at this step, and what is under it.
    fn head(&self) -> (&'static str, String) {
        match &self.step {
            ConnectStep::Choose => ("Connect a machine", "What do you want to connect?".into()),
            ConnectStep::Paste => match self.way {
                Way::Computer => (
                    "A computer with Detached",
                    "There: Machines, Connect a machine, Let one connect to this computer. Paste the code it shows.".into(),
                ),
                Way::Server => (
                    "A server without a screen",
                    "Run this in its terminal and paste the code it shows".into(),
                ),
            },
            ConnectStep::Waiting {
                invitation, status, ..
            } => {
                let name = &invitation.name;
                match status {
                    WaitStatus::Knocking => ("Connecting", format!("Reaching {name}")),
                    WaitStatus::Words { say: Some(_), .. } => {
                        ("Compare the words", format!("Does {name} show the same?"))
                    }
                    WaitStatus::Words { say: None, .. } | WaitStatus::OwnWords(_) => {
                        ("Compare the words", format!("Now answer on {name}"))
                    }
                    WaitStatus::Syncing => ("Connecting", format!("Opening {name}")),
                    WaitStatus::Failed(f) if matches!(f.after, After::Done) => {
                        ("Paired", name.clone())
                    }
                    WaitStatus::Failed(_) => ("Not connected", name.clone()),
                }
            }
            ConnectStep::Connected {
                invitation,
                device_name,
                ..
            } => (
                "Connected",
                format!("{device_name} and {}", invitation.name),
            ),
        }
    }
}

async fn open_knock_pipe(
    invitation: &Invitation,
    opener: Option<PipeOpener>,
    cx: &AsyncApp,
) -> Result<Pipe> {
    if let Some(open_fn) = opener {
        return open_fn(invitation);
    }
    let addr = endpoint_addr(invitation)
        .ok_or_else(|| Error::Other("Host endpoint ID is invalid.".into()))?;
    let link = cx.update(|cx| client(cx)).await?;
    let mut admitted = false;
    let mut admit_err = None;
    for entry in &invitation.grants {
        let Ok(url) = entry.url.parse::<RelayUrl>() else {
            continue;
        };
        let Ok(id) = entry.id.parse::<EndpointId>() else {
            continue;
        };
        let Ok(grant) = serde_json::from_value::<RelayGrant>(entry.grant.clone()) else {
            continue;
        };
        match link.admit(OwnedRelay { url, id }, addr.id, grant).await {
            Ok(()) => admitted = true,
            Err(err) => admit_err = Some(err),
        }
    }
    // An own relay can reject the grant when the device already has access.
    let pipe = open(&link, addr).await;
    if pipe.is_err()
        && !admitted
        && invitation.addrs.is_empty()
        && let Some(err) = admit_err
    {
        return Err(Error::Other(err.to_string()));
    }
    pipe
}

#[cfg(test)]
mod tests;
