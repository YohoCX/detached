mod older;
mod words;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::git::testutil::Sandbox;
use detached_core::testutil;
use detached_core::types::RepoInfo;
use futures::channel::mpsc;
use futures::{FutureExt, SinkExt, StreamExt};
use gpui::{Entity, Task, TestAppContext};

use crate::activity::Activity;
use crate::calls::{Pipe, Request, ScopeId, WriteOutcome, closed, serve_local};
use crate::chat;
use crate::council::live as council;
use crate::inbox;
use crate::resource::{self, Interest, On, Policy};
use crate::settings::Settings;
use crate::usage::Recorded;
use crate::workspace::Workspace;

use super::client::{DOWN_AFTER, RETRY};
use super::devices::{self, Access, Command};
use super::host::{MAX_TCP_TUNNELS_PER_PEER, Subscription};
use super::projection::{Body, Frame, Patch, Rest, Snapshot};
use super::{
    LinkState, Listing, Pairing, Remote, SILENCE, Ticket, Version, Welcome, admit_tcp,
    host_connection, knock, wait_for_settings,
};

const REPO: &str = "/host/repo";

#[gpui::test]
fn relay_changes_wait_for_the_settings_acknowledgement(cx: &mut TestAppContext) {
    let (sub, wait) = cx.update(|cx| {
        let scope = ScopeId::local("workspace".into());
        let (sub, _) = Subscription::new(scope, Some("peer".into()), Version::current(), cx);
        (sub, wait_for_settings(2, cx))
    });
    cx.run_until_parked();
    assert!(!wait.is_ready());
    let app = cx.update(|cx| cx.to_async());
    sub.acknowledge_settings(1, &app);
    cx.run_until_parked();
    assert!(!wait.is_ready());
    sub.acknowledge_settings(2, &app);
    cx.foreground_executor().block_test(wait);
}

fn mock(cx: &TestAppContext) -> (Entity<Remote>, mpsc::UnboundedReceiver<Pipe>) {
    let (tx, rx) = mpsc::unbounded();
    let remote = cx.update(|cx| {
        Remote::connect(
            "host".into(),
            "workspace".into(),
            move || {
                let (client, host) = Pipe::pair();
                tx.unbounded_send(host).unwrap();
                std::future::ready(Ok(client))
            },
            cx,
        )
    });
    (remote, rx)
}

fn snapshot(status: &str, revision: u64, repo: &str) -> Snapshot {
    Snapshot {
        listing: Listing {
            repos: vec![RepoInfo {
                path: repo.into(),
                name: "repo".into(),
                folder: "/host".into(),
                worktree_of: None,
                read_only: false,
                held: false,
            }],
            aliases: HashMap::new(),
            sessions: Vec::new(),
            missing_excluded: Default::default(),
        }
        .into(),
        statuses: Arc::new([(repo.into(), Err(status.into()))].into()),
        settings: (
            revision,
            detached_core::settings::Settings {
                git_path: Some(status.into()),
                ..Default::default()
            }
            .into(),
        ),
        chats: BTreeMap::new(),
        transcripts: BTreeMap::new(),
        rest: Arc::new(Rest::default()),
    }
}

async fn welcome(host: &mut Pipe, ticket: &Ticket, snapshot: Snapshot) {
    assert!(matches!(
        host.recv().await.unwrap(),
        Request::Subscribe { workspace, .. } if workspace == "workspace"
    ));
    host.send(&Welcome::Version(Version::current()))
        .await
        .unwrap();
    host.send(&Frame {
        ticket: ticket.clone(),
        seq: 0,
        body: Body::Snapshot(Box::new(snapshot)),
        invalidations: BTreeSet::new(),
        device_changes: Vec::new(),
    })
    .await
    .unwrap();
    assert_eq!(host.recv::<u64>().await.unwrap(), 0);
}

fn ticket(boot: &str, stream: u64) -> Ticket {
    Ticket {
        boot: boot.into(),
        stream,
    }
}

fn tick(cx: &TestAppContext, elapsed: Duration) {
    cx.run_until_parked();
    cx.executor().advance_clock(elapsed);
    cx.run_until_parked();
}

#[gpui::test]
fn stale_frames_leave_the_mirror_alone_and_a_gap_takes_a_fresh_snapshot(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let first = ticket("boot-a", 1);
    foreground.block_test(welcome(&mut feed, &first, snapshot("initial", 9, REPO)));
    let scope = cx.read(|cx| remote.read(cx).scope().id().clone());
    let repo = cx.update(|cx| {
        Workspace::global(cx).update(cx, |workspace, cx| {
            workspace.switch_scope(&scope, cx);
            workspace.view(cx).repo(REPO).unwrap().clone()
        })
    });

    let status = |ticket: &Ticket, seq, value: Option<&str>| Frame {
        ticket: ticket.clone(),
        seq,
        body: Body::Update(Box::new(Patch {
            statuses: [(REPO.to_string(), value.map(|s| Err(s.into())))].into(),
            ..Patch::default()
        })),
        invalidations: BTreeSet::new(),
        device_changes: Vec::new(),
    };
    foreground.block_test(async {
        feed.send(&status(&ticket("old", 1), 1, Some("old boot")))
            .await
            .unwrap();
        feed.send(&status(&ticket("boot-a", 0), 1, Some("old stream")))
            .await
            .unwrap();
        feed.send(&status(&first, 0, Some("old sequence")))
            .await
            .unwrap();
    });
    cx.run_until_parked();
    cx.read(|cx| assert_eq!(repo.read(cx).status, Some(Err("initial".into()))));
    foreground.block_test(async {
        feed.send(&status(&first, 1, None)).await.unwrap();
        assert_eq!(feed.recv::<u64>().await.unwrap(), 1);
        feed.send(&status(&first, 3, Some("gap"))).await.unwrap();
        assert!(feed.recv::<u64>().await.is_err());
    });
    cx.read(|cx| {
        assert!(repo.read(cx).status.is_none());
        assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting);
    });

    tick(cx, RETRY);
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut feed,
        &ticket("boot-b", 1),
        snapshot("fresh", 1, REPO),
    ));
    cx.read(|cx| {
        assert_eq!(remote.read(cx).state(), &LinkState::Online);
        assert_eq!(Workspace::get(cx).repo(REPO), Some(&repo));
        assert_eq!(repo.read(cx).status, Some(Err("fresh".into())));
        assert_eq!(
            Settings::in_scope(cx, &scope).unwrap().git_path.as_deref(),
            Some("fresh")
        );
    });
}

#[gpui::test]
fn a_turn_counted_on_a_host_is_read_again_here_and_not_sent_back(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let ticket = ticket("boot", 1);
    foreground.block_test(welcome(&mut feed, &ticket, snapshot("", 1, REPO)));
    let reads = Rc::new(Cell::new(0));
    let woken = Rc::new(Cell::new(0));
    let _held = cx.update(|cx| {
        let scope = remote.read(cx).scope().clone();
        let (reads, woken) = (reads.clone(), woken.clone());
        let chats = resource::named(
            cx,
            scope,
            "chats".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::Turns],
            move |_, _| {
                reads.set(reads.get() + 1);
                Task::ready(Ok(()))
            },
        );
        let seen = cx.observe_global::<Recorded>(move |_| woken.set(woken.get() + 1));
        (Interest::new(chats, cx), seen)
    });
    cx.run_until_parked();
    let (read, counted) = (
        reads.get(),
        cx.update(|cx| cx.default_global::<Recorded>().0),
    );
    cx.run_until_parked();
    woken.set(0);

    foreground.block_test(async {
        let body = Body::Update(Box::new(Patch {
            recorded: true,
            ..Patch::default()
        }));
        let frame = Frame {
            ticket,
            seq: 1,
            body,
            invalidations: BTreeSet::new(),
            device_changes: Vec::new(),
        };
        feed.send(&frame).await.unwrap();
        assert_eq!(feed.recv::<u64>().await.unwrap(), 1);
    });
    cx.run_until_parked();
    assert_eq!((reads.get(), woken.get()), (read + 1, 1));
    cx.read(|cx| assert_eq!(cx.global::<Recorded>().0, counted));
}

#[gpui::test]
fn a_silent_link_drops_calls_and_keeps_cached_state_until_the_host_is_down(
    cx: &mut TestAppContext,
) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut feed,
        &ticket("boot", 1),
        snapshot("last", 1, REPO),
    ));
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let seen = cx.read(|cx| remote.read(cx).last_seen());
    let query = cx.read(|cx| scope.status(cx, REPO.into()));
    let mut call = foreground.block_test(pipes.next()).unwrap();
    assert!(matches!(
        foreground.block_test(call.recv()).unwrap(),
        Request::Start {
            ticket: Some(_),
            ..
        }
    ));

    tick(cx, SILENCE);
    assert!(foreground.block_test(query).is_err());
    assert!(foreground.block_test(call.recv::<Request>()).is_err());
    cx.read(|cx| {
        assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting);
        assert_eq!(remote.read(cx).last_seen(), seen);
    });
    tick(cx, DOWN_AFTER - SILENCE);
    cx.read(|cx| {
        assert_eq!(remote.read(cx).state(), &LinkState::Down);
        let repo = Workspace::get(cx).repo_in(scope.id(), REPO).unwrap();
        assert_eq!(repo.read(cx).status, Some(Err("last".into())));
    });
}

#[gpui::test]
fn the_log_file_says_why_a_machine_was_lost_and_when_it_is_back(cx: &mut TestAppContext) {
    let said = testutil::logged();
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    cx.read(|cx| remote.read(cx).scope().call_machine("Attic"));
    let foreground = cx.foreground_executor();
    let comes = |pipes: &mut mpsc::UnboundedReceiver<Pipe>, stream| {
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        let first = snapshot("v", stream, REPO);
        foreground.block_test(welcome(&mut feed, &ticket("boot", stream), first));
        feed
    };
    let feed = comes(&mut pipes, 1);
    assert!(said().contains("info  link    Connected to Attic in "));

    tick(cx, SILENCE);
    let lost = "warn  link    Lost Attic after 12.0 s: The other machine did not answer in time\n";
    assert!(said().contains(lost), "{}", said());

    drop(feed);
    drop(foreground.block_test(pipes.next()).unwrap());
    tick(cx, RETRY);
    let _feed = comes(&mut pipes, 2);
    let said = said();
    assert!(said.contains("Attic not reached: "), "{said}");
    assert!(
        said.contains("info  link    Attic is back after "),
        "{said}"
    );
}

#[gpui::test]
fn a_call_whose_line_broke_says_so_and_not_that_the_machine_is_old(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let first = snapshot("v", 1, REPO);
    foreground.block_test(welcome(&mut feed, &ticket("boot", 1), first));
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let missions = cx.read(|cx| scope.ledger(cx));
    drop(foreground.block_test(pipes.next()).unwrap());
    let Err(error) = foreground.block_test(missions) else {
        panic!("the list came over a broken line");
    };
    assert_eq!(error.to_string(), closed().to_string());
}

#[gpui::test]
fn dropping_the_host_closes_its_active_subscription(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _dir = crate::boot(&mut host);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let (mut reader, writer) = Pipe::pair();
    let server = host.read(|cx| serve_local(cx, writer));
    let foreground = cx.foreground_executor();
    foreground.block_test(async {
        reader
            .send(&Request::Subscribe {
                workspace,
                version: Version::current(),
            })
            .await
            .unwrap();
        assert_eq!(
            reader.recv::<Welcome>().await.unwrap(),
            Welcome::Version(Version::current())
        );
        assert!(matches!(
            reader.recv::<Frame>().await.unwrap().body,
            Body::Snapshot(_)
        ));
    });
    drop(host);
    assert!(foreground.block_test(server).is_err());
    assert!(foreground.block_test(reader.recv::<Frame>()).is_err());
}

#[gpui::test]
fn a_different_build_on_the_same_protocol_links_both_ways(cx: &mut TestAppContext) {
    let other = Version {
        build: "0.0.0-other".into(),
        ..Version::current()
    };
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor().clone();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(async {
        assert!(matches!(
            feed.recv().await.unwrap(),
            Request::Subscribe { .. }
        ));
        feed.send(&Welcome::Version(other.clone())).await.unwrap();
        feed.send(&Frame {
            ticket: ticket("boot", 1),
            seq: 0,
            body: Body::Snapshot(Box::new(snapshot("initial", 1, REPO))),
            invalidations: BTreeSet::new(),
            device_changes: Vec::new(),
        })
        .await
        .unwrap();
        assert_eq!(feed.recv::<u64>().await.unwrap(), 0);
    });
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

    let mut host = cx.new_app();
    let _dir = crate::boot(&mut host);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let (mut reader, writer) = Pipe::pair();
    let _server = host.read(|cx| serve_local(cx, writer));
    foreground.block_test(async {
        reader
            .send(&Request::Subscribe {
                workspace,
                version: other,
            })
            .await
            .unwrap();
        assert_eq!(
            reader.recv::<Welcome>().await.unwrap(),
            Welcome::Version(Version::current())
        );
        assert!(matches!(
            reader.recv::<Frame>().await.unwrap().body,
            Body::Snapshot(_)
        ));
    });
}

#[gpui::test]
fn a_protocol_mismatch_refuses_calls_even_with_the_same_build(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let version = Version {
        protocol: Version::current().protocol - 1,
        ..Version::current()
    };
    foreground.block_test(async {
        assert!(matches!(
            feed.recv().await.unwrap(),
            Request::Subscribe { .. }
        ));
        feed.send(&Welcome::Version(version.clone())).await.unwrap();
        assert!(feed.recv::<u64>().await.is_err());
    });
    let (query, cancel) = cx.read(|cx| {
        let remote = remote.read(cx);
        assert_eq!(
            remote.state(),
            &LinkState::Incompatible {
                client: Version::current(),
                host: version,
            }
        );
        let scope = remote.scope();
        assert!(Workspace::get(cx).scope_in(scope.id()).is_none());
        (
            scope.status(cx, REPO.into()),
            Activity::cancel_host_op(scope, "old", 1, cx),
        )
    });
    assert!(foreground.block_test(query).is_err());
    assert!(matches!(
        foreground.block_test(cancel),
        WriteOutcome::Refused(_)
    ));
    assert!(matches!(pipes.try_recv(), Err(mpsc::TryRecvError::Empty)));
}

fn device_pipe(
    host: &TestAppContext,
    endpoint: &str,
) -> impl Fn() -> std::future::Ready<Result<Pipe>> + Clone + use<> {
    let (tx, mut rx) = mpsc::unbounded();
    let endpoint = endpoint.to_owned();
    host.update(|cx| {
        crate::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                let endpoint = endpoint.clone();
                cx.update(|cx| crate::calls::serve(cx, pipe, endpoint))
                    .detach();
            }
        })
        .detach();
    });
    move || {
        let (client, host) = Pipe::pair();
        std::future::ready(
            tx.unbounded_send(host)
                .map(|_| client)
                .map_err(|_| closed()),
        )
    }
}

fn manage(host: &TestAppContext, command: Command) -> Result<devices::Reply> {
    let task = host.update(|cx| devices::local(cx, command));
    host.foreground_executor().block_test(task)
}

fn invite(host: &TestAppContext) -> String {
    let devices::Reply::Invite(invite) = manage(host, Command::Invite).unwrap() else {
        panic!("expected invitation");
    };
    invite.code
}

fn join(
    cx: &TestAppContext,
    open: &impl Fn() -> std::future::Ready<Result<Pipe>>,
    code: String,
) -> Result<Pairing> {
    let pipe = cx.foreground_executor().block_test(open())?;
    let task =
        cx.update(|cx| cx.spawn(async move |cx| knock(pipe, code, "Laptop".into(), cx).await));
    cx.foreground_executor().block_test(task)
}

async fn subscribe_from(mut pipe: Pipe, workspace: &str) -> (Pipe, Welcome) {
    pipe.send(&Request::Subscribe {
        workspace: workspace.into(),
        version: Version::current(),
    })
    .await
    .unwrap();
    let welcome = pipe.recv().await.unwrap();
    (pipe, welcome)
}

async fn refused_call(mut pipe: Pipe, workspace: &str, ticket: Option<Ticket>, reason: &str) {
    pipe.send(&Request::Start {
        id: 1,
        workspace: workspace.into(),
        version: Version::current(),
        ticket,
        call: Box::new(crate::calls::Call::Status { repo: REPO.into() }),
        cancelled: false,
    })
    .await
    .unwrap();
    let response: serde_json::Value = pipe.recv().await.unwrap();
    assert!(
        response["reply"]["refused"]
            .as_str()
            .unwrap()
            .contains(reason)
    );
}

#[gpui::test]
fn devices_pair_once_and_the_host_cuts_revoked_and_disabled_links(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host = crate::boot(&mut host);
    let _client = crate::boot(cx);
    let local = host.read(|cx| Workspace::get(cx).local_id().clone());
    let owner = device_pipe(&host, "owner");
    let joiner = device_pipe(&host, "joiner");
    let stranger = device_pipe(&host, "stranger");
    let foreground = cx.foreground_executor().clone();

    let welcome = |open: &dyn Fn() -> std::future::Ready<Result<Pipe>>| {
        let pipe = foreground.block_test(open()).unwrap();
        foreground
            .block_test(subscribe_from(pipe, &local.workspace))
            .1
    };
    assert_eq!(
        welcome(&owner),
        Welcome::Refused {
            refused: Access::Off
        }
    );
    manage(&host, Command::SetEnabled(true)).unwrap();
    assert_eq!(
        welcome(&owner),
        Welcome::Refused {
            refused: Access::Unknown
        }
    );
    let call = foreground.block_test(stranger()).unwrap();
    foreground.block_test(refused_call(call, &local.workspace, None, "unknown"));

    let code = invite(&host);
    let pairing = join(cx, &owner, code.clone()).unwrap();
    assert_eq!(pairing.knock.endpoint, "owner");
    assert!(join(cx, &stranger, code.clone()).is_err());
    assert_eq!(
        welcome(&owner),
        Welcome::Refused {
            refused: Access::Unknown
        }
    );
    manage(
        &host,
        Command::Approve {
            knock: pairing.knock.id.clone(),
        },
    )
    .unwrap();
    foreground
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();
    assert!(join(cx, &stranger, code).is_err());

    let remote = cx.update(|cx| Remote::connect("home".into(), local.workspace.clone(), owner, cx));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
    let manage_remotely = |app: &TestAppContext, command| {
        foreground.block_test(app.read(|cx| remote.read(cx).manage(command, cx)))
    };
    let WriteOutcome::Confirmed(devices::Reply::Invite(invitation)) =
        manage_remotely(cx, Command::Invite)
    else {
        panic!("paired client could not invite");
    };
    let pairing = join(cx, &joiner, invitation.code).unwrap();
    tick(cx, crate::blocking::FRAME);
    cx.read(|cx| {
        let devices = remote.read(cx).devices().unwrap();
        assert_eq!(
            devices.pending.as_slice(),
            std::slice::from_ref(&pairing.knock)
        );
    });
    assert!(matches!(
        manage_remotely(
            cx,
            Command::Approve {
                knock: pairing.knock.id.clone()
            }
        ),
        WriteOutcome::Confirmed(devices::Reply::Done)
    ));
    foreground
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();
    tick(cx, crate::blocking::FRAME);
    cx.read(|cx| {
        assert!(
            remote
                .read(cx)
                .devices()
                .unwrap()
                .paired
                .contains_key("joiner")
        )
    });

    let chat_id = host.update(|cx| {
        let chat = chat::local(
            local.workspace.clone(),
            detached_core::sessions::MAIN.into(),
            REPO.into(),
            0,
            vec![],
            cx,
        );
        chat.read(cx).id().to_owned()
    });
    let viewer = cx
        .update(|cx| Remote::connect("viewer".into(), local.workspace.clone(), joiner.clone(), cx));
    crate::wait_until(cx, |cx| viewer.read(cx).state() == &LinkState::Online);
    let viewed = cx.read(|cx| viewer.read(cx).scope().id().clone());
    assert!(cx.read(|cx| Settings::in_scope(cx, &viewed).is_some()));
    assert!(cx.read(|cx| chat::by_id(&viewed, &chat_id, cx).is_some()));
    crate::wait_until(cx, |cx| {
        chat::by_id(remote.read(cx).scope().id(), &chat_id, cx).is_some()
    });

    let pipe = foreground.block_test(joiner()).unwrap();
    let (mut stalled, welcome) = foreground.block_test(subscribe_from(pipe, &local.workspace));
    assert_eq!(welcome, Welcome::Version(Version::current()));
    let first: Frame = foreground.block_test(stalled.recv()).unwrap();
    let joined_ticket = first.ticket;
    let connection = host
        .read(|cx| host_connection(&joined_ticket, &local, Some("joiner"), cx))
        .unwrap();
    for endpoint in ["stranger", "owner"] {
        assert!(
            host.read(|cx| host_connection(&joined_ticket, &local, Some(endpoint), cx))
                .is_none()
        );
    }
    let owner_ticket = cx.read(|cx| remote.read(cx).scope().stamp().flatten().unwrap());
    let stolen = foreground.block_test(joiner()).unwrap();
    foreground.block_test(refused_call(
        stolen,
        &local.workspace,
        Some(owner_ticket.clone()),
        "was renewed",
    ));

    assert!(matches!(
        manage_remotely(
            cx,
            Command::Revoke {
                endpoint: "joiner".into()
            }
        ),
        WriteOutcome::Confirmed(devices::Reply::Done)
    ));
    assert_eq!(
        foreground.block_test(connection.lost),
        Some(Access::Revoked)
    );
    let last: Frame = foreground.block_test(stalled.recv()).unwrap();
    assert!(matches!(last.body, Body::Refused(Access::Revoked)));
    assert!(foreground.block_test(stalled.recv::<Frame>()).is_err());
    assert!(
        host.read(|cx| host_connection(&joined_ticket, &local, Some("joiner"), cx))
            .is_none()
    );
    let pipe = foreground.block_test(joiner()).unwrap();
    let (mut stale_relay, welcome) = foreground.block_test(subscribe_from(pipe, &local.workspace));
    assert_eq!(
        welcome,
        Welcome::Refused {
            refused: Access::Revoked
        }
    );
    assert!(foreground.block_test(stale_relay.recv::<Frame>()).is_err());
    let stale = foreground.block_test(joiner()).unwrap();
    foreground.block_test(refused_call(
        stale,
        &local.workspace,
        Some(joined_ticket),
        "revoked",
    ));
    tick(cx, crate::blocking::FRAME);
    cx.read(|cx| {
        assert_eq!(
            viewer.read(cx).state(),
            &LinkState::Refused(Access::Revoked)
        );
        assert!(Settings::in_scope(cx, &viewed).is_none());
        assert!(Workspace::get(cx).projection(&viewed, cx).is_none());
        assert!(Activity::global(cx).read(cx).host_ops(&viewed).is_none());
        assert!(chat::by_id(&viewed, &chat_id, cx).is_none());
        assert!(chat::by_id(remote.read(cx).scope().id(), &chat_id, cx).is_some());
    });
    cx.read(|cx| {
        assert!(
            !remote
                .read(cx)
                .devices()
                .unwrap()
                .paired
                .contains_key("joiner")
        )
    });

    let connection = host
        .read(|cx| host_connection(&owner_ticket, &local, Some("owner"), cx))
        .unwrap();
    assert!(matches!(
        manage_remotely(cx, Command::SetEnabled(false)),
        WriteOutcome::Confirmed(devices::Reply::Done)
    ));
    assert_eq!(foreground.block_test(connection.lost), Some(Access::Off));
    cx.run_until_parked();
    cx.read(|cx| {
        let remote = remote.read(cx);
        assert_eq!(remote.state(), &LinkState::Refused(Access::Off));
        assert!(remote.scope().stamp().is_none());
    });

    let core = host.read(|cx| crate::core(cx).clone());
    let mut restarted = cx.new_app();
    restarted.update(|cx| crate::init(core, cx));
    crate::wait_until(&mut restarted, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let devices::Reply::List(devices) = manage(&restarted, Command::List).unwrap() else {
        panic!("expected device roster");
    };
    assert!(!devices.enabled);
    assert!(devices.paired.contains_key("owner"));
    assert_eq!(
        restarted.read(|cx| devices::access(cx, "joiner")),
        Err(Access::Revoked)
    );
}

#[gpui::test]
fn expired_and_denied_knocks_cannot_be_approved(cx: &mut TestAppContext) {
    let _host = crate::boot(cx);
    let open = device_pipe(cx, "laptop");
    let foreground = cx.foreground_executor();
    manage(cx, Command::SetEnabled(true)).unwrap();
    let unused = invite(cx);
    let pending = join(cx, &open, invite(cx)).unwrap();
    let old = pending.knock.id.clone();
    tick(cx, Duration::from_secs(300));
    assert!(join(cx, &open, unused).is_err());
    assert!(
        foreground
            .block_test(pending.wait(std::future::ready(true)))
            .is_err()
    );
    assert!(manage(cx, Command::Approve { knock: old.clone() }).is_err());

    let code = invite(cx);
    let pending = join(cx, &open, code.clone()).unwrap();
    let denied = pending.knock.id.clone();
    manage(
        cx,
        Command::Deny {
            knock: denied.clone(),
        },
    )
    .unwrap();
    assert!(
        foreground
            .block_test(pending.wait(std::future::ready(true)))
            .is_err()
    );
    assert!(join(cx, &open, code).is_err());
    let fresh = join(cx, &open, invite(cx)).unwrap();
    assert!(manage(cx, Command::Approve { knock: denied }).is_err());
    assert!(manage(cx, Command::Approve { knock: old }).is_err());
    manage(
        cx,
        Command::Approve {
            knock: fresh.knock.id.clone(),
        },
    )
    .unwrap();
    foreground
        .block_test(fresh.wait(std::future::ready(true)))
        .unwrap();
}

#[gpui::test]
fn a_slow_reader_gets_only_what_changed_after_acknowledging(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let sandbox = Sandbox::new();
    sandbox.git(sandbox.dir.path(), &["init", "-q", "repo"]);
    let path = sandbox.path("repo");
    sandbox.commit(&path, "f", "content", "initial");
    let path = path.display().to_string();
    sandbox
        .state
        .add_folder(None, sandbox.dir.path().display().to_string())
        .unwrap();
    host.update(|cx| crate::init(Arc::new(sandbox.state), cx));
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let local = host.read(|cx| Workspace::get(cx).local_id().clone());
    let (mut reader, writer) = Pipe::pair();
    let _server = host.update(|cx| serve_local(cx, writer));
    let foreground = cx.foreground_executor();
    let first = foreground.block_test(async {
        reader
            .send(&Request::Subscribe {
                workspace: local.workspace.clone(),
                version: Version::current(),
            })
            .await
            .unwrap();
        assert_eq!(
            reader.recv::<Welcome>().await.unwrap(),
            Welcome::Version(Version::current())
        );
        let Frame {
            ticket,
            seq: 0,
            body: Body::Snapshot(_),
            ..
        } = reader.recv().await.unwrap()
        else {
            panic!("expected first snapshot");
        };
        ticket
    });
    for n in 0..64 {
        host.update(|cx| {
            Workspace::global(cx).update(cx, |workspace, cx| {
                workspace.project_status(&local, &path, Err(n.to_string()), cx);
            });
        });
    }
    cx.run_until_parked();
    assert!(matches!(
        reader.rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    foreground.block_test(reader.send(&0u64)).unwrap();
    tick(cx, crate::blocking::FRAME);
    let frame = foreground.block_test(reader.recv()).unwrap();
    let Frame {
        ticket,
        seq: 1,
        body: Body::Update(patch),
        ..
    } = frame
    else {
        panic!("expected an update");
    };
    assert_eq!(ticket, first);
    assert_eq!(patch.statuses.get(&path), Some(&Some(Err("63".into()))));
    assert!(patch.listing.is_none() && patch.settings.is_none());
    assert!(matches!(
        reader.rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
}

#[gpui::test]
fn messages_go_in_parts_and_whole_to_an_older_client(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _dir = crate::boot(&mut host);
    crate::wait_until(&mut host, crate::settings::loaded);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let foreground = cx.foreground_executor();
    for level in [0, 1] {
        let (mut reader, writer) = Pipe::pair();
        let _server = host.update(|cx| serve_local(cx, writer));
        let version = Version {
            level,
            ..Version::current()
        };
        foreground.block_test(async {
            reader
                .send(&Request::Subscribe {
                    workspace: workspace.clone(),
                    version,
                })
                .await
                .unwrap();
            reader.recv::<Welcome>().await.unwrap();
            let first: Frame = reader.recv().await.unwrap();
            assert!(matches!(first.body, Body::Snapshot(_)));
            reader.send(&0u64).await.unwrap();
        });
        host.update(|cx| inbox::join(cx, &format!("agent-{level}"), Some("parts".into())));
        let (whole, parts) = foreground.block_test(async {
            loop {
                let frame: Frame = reader.recv().await.unwrap();
                reader.send(&frame.seq).await.unwrap();
                if let Body::Update(patch) = frame.body
                    && (patch.messages.is_some() || !patch.mail.is_empty())
                {
                    return (patch.messages.is_some(), !patch.mail.is_empty());
                }
            }
        });
        assert_eq!((whole, parts), (level == 0, level == 1));
    }
}

#[gpui::test]
fn retry_wakes_a_down_remote_and_resets_attempts_on_reconnect(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let scope = cx.read(|cx| remote.read(cx).scope().id().clone());
    cx.read(|cx| {
        assert_eq!(Remote::get(&scope, cx), Some(remote.clone()));
        assert!(Remote::all(cx).contains(&remote));
    });
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut feed,
        &ticket("boot", 1),
        snapshot("v1", 1, REPO),
    ));
    cx.read(|cx| assert_eq!(remote.read(cx).attempt(), 0));

    tick(cx, SILENCE);
    tick(cx, DOWN_AFTER - SILENCE);
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));

    while pipes.try_recv().is_ok() {}
    cx.read(|cx| remote.read(cx).retry());
    cx.run_until_parked();
    cx.read(|cx| {
        assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting);
        assert!(remote.read(cx).attempt() >= 1);
    });
    let mut fresh = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut fresh,
        &ticket("boot", 2),
        snapshot("v2", 2, REPO),
    ));
    cx.read(|cx| {
        assert_eq!(remote.read(cx).state(), &LinkState::Online);
        assert_eq!(remote.read(cx).attempt(), 0);
    });
}

#[gpui::test]
fn admit_tcp_checks_access_own_ports_cap_and_revoke_fires_lost(cx: &mut TestAppContext) {
    let _host = crate::boot(cx);
    let foreground = cx.foreground_executor();
    let pair = |endpoint: &str| {
        let open = device_pipe(cx, endpoint);
        let code = invite(cx);
        let pairing = join(cx, &open, code).unwrap();
        manage(
            cx,
            Command::Approve {
                knock: pairing.knock.id.clone(),
            },
        )
        .unwrap();
        foreground
            .block_test(pairing.wait(std::future::ready(true)))
            .unwrap();
    };

    assert!(cx.update(|cx| admit_tcp(cx, "owner", 8080)).is_err());
    manage(cx, Command::SetEnabled(true)).unwrap();
    assert!(cx.update(|cx| admit_tcp(cx, "stranger", 8080)).is_err());

    pair("owner");
    pair("joiner");

    assert!(cx.update(|cx| admit_tcp(cx, "joiner", 0)).is_err());
    {
        let _own = detached_core::os::ports::register_own(43210);
        assert!(cx.update(|cx| admit_tcp(cx, "joiner", 43210)).is_err());
    }
    assert!(cx.update(|cx| admit_tcp(cx, "joiner", 43210)).is_ok());

    let mut capped: Vec<_> = (0..MAX_TCP_TUNNELS_PER_PEER)
        .map(|_| cx.update(|cx| admit_tcp(cx, "joiner", 8080)).unwrap())
        .collect();
    assert!(cx.update(|cx| admit_tcp(cx, "joiner", 8080)).is_err());
    capped.pop();
    let extra = cx.update(|cx| admit_tcp(cx, "joiner", 8080)).unwrap();
    drop(extra);
    drop(capped);

    let lost_a = cx.update(|cx| admit_tcp(cx, "joiner", 8080)).unwrap();
    let lost_b = cx.update(|cx| admit_tcp(cx, "joiner", 8081)).unwrap();
    let mut owner_lost = cx.update(|cx| admit_tcp(cx, "owner", 8080)).unwrap();

    manage(
        cx,
        Command::Revoke {
            endpoint: "joiner".into(),
        },
    )
    .unwrap();
    foreground.block_test(lost_a);
    foreground.block_test(lost_b);
    assert!(cx.update(|cx| admit_tcp(cx, "joiner", 8080)).is_err());
    assert!((&mut owner_lost).now_or_never().is_none());

    manage(cx, Command::SetEnabled(false)).unwrap();
    foreground.block_test(owner_lost);
    assert!(cx.update(|cx| admit_tcp(cx, "owner", 8080)).is_err());
}

#[gpui::test]
fn dropping_app_during_manage_resolves_to_unknown(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host_dir = crate::boot(&mut host);
    let mut client = cx.new_app();
    let _client_dir = crate::boot(&mut client);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let (tx, mut pipes) = mpsc::unbounded();
    let remote = client.update(|cx| {
        Remote::connect(
            "host".into(),
            workspace,
            move || {
                let (c, h) = Pipe::pair();
                tx.unbounded_send(h).unwrap();
                std::future::ready(Ok(c))
            },
            cx,
        )
    });
    let foreground = cx.foreground_executor();
    let pipe = foreground.block_test(pipes.next()).unwrap();
    let _feed = host.update(|cx| crate::calls::serve_local(cx, pipe));
    crate::wait_until(&mut client, |cx| {
        remote.read(cx).state() == &LinkState::Online
    });
    let task = client.read(|cx| remote.read(cx).manage(Command::Invite, cx));
    client.run_until_parked();
    drop(remote);
    drop(client);
    assert!(matches!(foreground.block_test(task), WriteOutcome::Unknown));
}

#[gpui::test]
fn down_host_backs_off_dials_and_resets_on_retry_and_online(cx: &mut TestAppContext) {
    use std::cell::Cell;

    let _client = crate::boot(cx);
    let dials = Rc::new(Cell::new(0usize));
    let online = Rc::new(Cell::new(false));
    let (tx, mut pipes) = mpsc::unbounded();
    let remote = {
        let (dials, online) = (dials.clone(), online.clone());
        cx.update(|cx| {
            Remote::connect(
                "home".into(),
                "workspace".into(),
                move || {
                    dials.set(dials.get() + 1);
                    if online.get() {
                        let (c, h) = Pipe::pair();
                        tx.unbounded_send(h).unwrap();
                        std::future::ready(Ok(c))
                    } else {
                        std::future::ready(Err(Error::Other("offline".into())))
                    }
                },
                cx,
            )
        })
    };
    let eps = Duration::from_millis(10);
    let expect_after = |cx: &TestAppContext, secs| {
        dials.set(0);
        tick(cx, Duration::from_secs(secs) - eps);
        assert_eq!(dials.get(), 0, "dialed early during {secs}s backoff");
        tick(cx, eps);
        assert_eq!(dials.get(), 1, "expected dial at {secs}s backoff");
    };

    tick(cx, DOWN_AFTER);
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));
    for secs in [1, 2, 4, 8, 16, 30, 30] {
        expect_after(cx, secs);
    }

    dials.set(0);
    tick(cx, RETRY);
    assert_eq!(dials.get(), 0);
    cx.read(|cx| remote.read(cx).retry());
    cx.run_until_parked();
    assert_eq!(dials.get(), 1);
    tick(cx, DOWN_AFTER);
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));
    expect_after(cx, 1);
    expect_after(cx, 2);

    online.set(true);
    tick(cx, Duration::from_secs(4));
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut feed,
        &ticket("boot", 1),
        snapshot("up", 1, REPO),
    ));
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));

    online.set(false);
    drop(feed);
    tick(cx, DOWN_AFTER);
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Down));
    expect_after(cx, 1);
}

#[gpui::test]
fn vanished_worktree_branch_reload_raises_no_remote_activity_error(cx: &mut TestAppContext) {
    use std::path::Path;

    let sb = Sandbox::new();
    for dir in ["repos/a", "repos/b"] {
        let repo = sb.path(dir);
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "f", "x\n", "initial");
    }
    let a = sb.path("repos/a");
    let wt = sb.path("wt-a");
    sb.git(
        &a,
        &[
            "worktree",
            "add",
            "-qb",
            "feat/remote-vanish",
            wt.to_str().unwrap(),
        ],
    );
    let wt_str = detached_core::os::canonical(&wt)
        .unwrap()
        .display()
        .to_string();
    let b_str = detached_core::os::canonical(&sb.path("repos/b"))
        .unwrap()
        .display()
        .to_string();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    let folder = _host_dir.path().join("repos").display().to_string();
    let (ws, _) = detached_core::api::add_folder_in(&state, None, folder).unwrap();
    let set = detached_core::sessions::adopt(&state, &ws, "Remote", std::slice::from_ref(&wt_str))
        .unwrap();

    let mut host = cx.new_app();
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        let w = Workspace::get(cx);
        w.repo(&b_str).is_some() && !crate::invalidate::rescanning(cx)
    });
    let host_scope = host.read(|cx| Workspace::get(cx).local_id().clone());
    host.update(|cx| {
        Workspace::global(cx).update(cx, |w, cx| {
            w.session_saved(&ws, set, true, cx);
            Workspace::sources(cx).update(cx, |s, cx| s.hold_in(&host_scope, &wt_str, cx));
        });
    });

    let (tx, mut rx) = mpsc::unbounded();
    host.update(|cx| {
        crate::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                cx.update(|cx| serve_local(cx, pipe)).detach();
            }
        })
        .detach();
    });

    let _client_dir = crate::boot(cx);
    let remote = cx.update(|cx| {
        Remote::connect(
            "host".into(),
            ws.clone(),
            move || {
                let (client, host_pipe) = Pipe::pair();
                tx.unbounded_send(host_pipe).unwrap();
                std::future::ready(Ok(client))
            },
            cx,
        )
    });
    let remote_scope = cx.read(|cx| remote.read(cx).scope().id().clone());
    crate::wait_until(cx, |cx| {
        remote.read(cx).state() == &LinkState::Online
            && Workspace::get(cx).repo_in(&remote_scope, &wt_str).is_some()
            && Workspace::get(cx).repo_in(&remote_scope, &b_str).is_some()
    });
    cx.update(|cx| {
        crate::repo::Repo::update_in(cx, &remote_scope, &wt_str, |r, cx| r.load_branch_names(cx));
        crate::repo::Repo::update_in(cx, &remote_scope, &b_str, |r, cx| r.load_branch_names(cx));
    });
    crate::wait_until(cx, |cx| {
        crate::repo::Repo::get_in(cx, &remote_scope, &wt_str)
            .is_some_and(|r| r.branch_names.is_some() && !r.branches_loading())
            && crate::repo::Repo::get_in(cx, &remote_scope, &b_str)
                .is_some_and(|r| r.branch_names.is_some() && !r.branches_loading())
    });

    let env = host.read(|cx| crate::core(cx).env());
    detached_core::git::runner::out(
        &env,
        &a,
        &["worktree", "remove", "--force", &wt_str],
        detached_core::git::runner::Kind::Write,
    )
    .unwrap();
    assert!(!Path::new(&wt_str).exists());

    let before = cx.read(|cx| {
        crate::repo::Repo::get_in(cx, &remote_scope, &wt_str)
            .unwrap()
            .branches_finished()
    });
    host.update(|cx| crate::invalidate::refs(cx, &host_scope, &wt_str));
    // The host's watcher may have told that it is gone by now.
    crate::wait_until(cx, |cx| {
        crate::repo::Repo::get_in(cx, &remote_scope, &wt_str)
            .is_none_or(|r| r.branches_finished() > before && !r.branches_loading())
    });
    crate::wait_until(&mut host, crate::blocking::idle);
    cx.run_until_parked();

    cx.read(|cx| {
        let errors: Vec<_> = Activity::global(cx)
            .read(cx)
            .log
            .iter()
            .filter(|e| e.level != crate::activity::Level::Info)
            .map(|e| e.text.clone())
            .collect();
        assert!(
            errors.is_empty(),
            "unexpected remote Activity errors: {errors:?}"
        );
    });

    // Existing host directories with real git errors must still report to remote Activity.
    std::fs::remove_dir_all(Path::new(&b_str).join(".git")).unwrap();
    assert!(Path::new(&b_str).is_dir());
    host.update(|cx| crate::invalidate::refs(cx, &host_scope, &b_str));
    // Or the host has seen that it is no repository any more.
    crate::wait_until(cx, |cx| {
        let gone = Workspace::get(cx).repo_in(&remote_scope, &b_str).is_none();
        gone || crate::activity::quiet(cx, "")
    });
}

/// A host whose version says nothing of what came after 0.11.0, and its feed.
fn older_host(cx: &TestAppContext) -> (Entity<Remote>, mpsc::UnboundedReceiver<Pipe>, Pipe) {
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let legacy: Version = serde_json::from_value(serde_json::json!({
        "protocol": Version::current().protocol,
        "build": "0.11.0"
    }))
    .unwrap();
    foreground.block_test(async {
        assert!(matches!(
            feed.recv().await.unwrap(),
            Request::Subscribe { .. }
        ));
        feed.send(&Welcome::Version(legacy)).await.unwrap();
        feed.send(&Frame {
            ticket: ticket("boot-old", 1),
            seq: 0,
            body: Body::Snapshot(Box::new(snapshot("ok", 1, REPO))),
            invalidations: BTreeSet::new(),
            device_changes: Vec::new(),
        })
        .await
        .unwrap();
        assert_eq!(feed.recv::<u64>().await.unwrap(), 0);
    });
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));
    (remote, pipes, feed)
}

#[gpui::test]
fn an_older_host_keeps_a_stopped_finish_and_archives_an_ended_chat_when_told(
    cx: &mut TestAppContext,
) {
    use crate::calls::{Call, ChatAction, HistoryEdit};

    let _client = crate::boot(cx);
    let (remote, mut pipes, _feed) = older_host(cx);
    let foreground = cx.foreground_executor();
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let drop = detached_core::sessions::finish::Edit::Drop { id: "1".into() };
    let refused = foreground.block_test(cx.update(|cx| scope.edit_finish(cx, drop)));
    let why = refused.unwrap_err().to_string();
    assert!(why.contains("Update Detached on the host"), "{why}");
    let lost = cx.read(|cx| scope.inspect_worktree(cx, REPO.into(), "/tree".into()));
    assert!(foreground.block_test(lost).unwrap().is_none());

    let said = HistoryEdit {
        provider: "claude".into(),
        repo: REPO.into(),
        id: "said".into(),
        archived: Some(true),
    };
    let ended = cx.update(|cx| scope.end_chat(cx, "chat".into(), Some(said.clone())));
    let mut asked = vec![];
    foreground.block_test(async {
        for _ in 0..2 {
            let mut pipe = pipes.next().await.unwrap();
            let Request::Start { id, call, .. } = pipe.recv().await.unwrap() else {
                panic!("not a call");
            };
            asked.push(call);
            let done = serde_json::json!({"id": id, "reply": "written"});
            pipe.send(&done).await.unwrap();
        }
        ended.await.unwrap();
    });
    assert!(matches!(
        &*asked[0],
        Call::ChatAction { chat, action: ChatAction::End } if chat == "chat"
    ));
    assert!(matches!(&*asked[1], Call::EditChatHistory(edit) if *edit == said));
}

#[gpui::test]
fn older_host_answers_that_it_does_not_know_plugins_for_files(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, _pipes, _feed) = older_host(cx);
    let foreground = cx.foreground_executor();
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let takers = foreground
        .block_test(cx.read(|cx| scope.plugin_files_takers(cx, "a.demo".into())))
        .unwrap_err()
        .to_string();
    let read = foreground
        .block_test(
            cx.read(|cx| scope.plugin_file_read(cx, "demo".into(), "a.demo", String::new(), None)),
        )
        .unwrap_err()
        .to_string();
    let (_q, run_task) =
        cx.read(|cx| scope.plugin_file_run(cx, "demo".into(), "a.demo", String::new(), 1, None));
    let run = foreground.block_test(run_task).unwrap_err().to_string();
    let complete = foreground
        .block_test(cx.read(|cx| {
            scope.plugin_file_complete(cx, "demo".into(), "a.demo", String::new(), 1, 0)
        }))
        .unwrap_err()
        .to_string();
    for msg in [takers, read, run, complete] {
        assert!(msg.contains("does not know plugins for files"), "{msg}");
    }
}

#[gpui::test]
fn revoked_host_stops_redialing_until_retried_while_off_and_unknown_keep_retrying(
    cx: &mut TestAppContext,
) {
    let _client = crate::boot(cx);
    let connect = |host: &str| {
        let dials = Rc::new(Cell::new(0usize));
        let (tx, rx) = mpsc::unbounded();
        let count = dials.clone();
        let remote = cx.update(|cx| {
            Remote::connect(
                host.into(),
                "workspace".into(),
                move || {
                    count.set(count.get() + 1);
                    let (c, h) = Pipe::pair();
                    tx.unbounded_send(h).unwrap();
                    std::future::ready(Ok(c))
                },
                cx,
            )
        });
        (remote, rx, dials)
    };
    let foreground = cx.foreground_executor();

    for (host, access) in [("revoked", Access::Revoked), ("gone", Access::Gone)] {
        let (remote, mut pipes, dials) = connect(host);
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(async {
            assert!(matches!(
                feed.recv().await.unwrap(),
                Request::Subscribe { .. }
            ));
            feed.send(&Welcome::Refused { refused: access })
                .await
                .unwrap();
        });
        drop(feed);
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Refused(access)));
        dials.set(0);
        tick(cx, Duration::from_secs(120));
        assert_eq!(dials.get(), 0, "{access:?} redialed after Welcome::Refused");

        cx.read(|cx| remote.read(cx).retry());
        cx.run_until_parked();
        assert_eq!(dials.get(), 1);
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Connecting));
        if access == Access::Revoked {
            let mut feed = foreground.block_test(pipes.next()).unwrap();
            let live = ticket("boot", 1);
            foreground.block_test(welcome(&mut feed, &live, snapshot("ok", 1, REPO)));
            foreground.block_test(async {
                feed.send(&Frame {
                    ticket: live,
                    seq: 1,
                    body: Body::Refused(Access::Revoked),
                    invalidations: BTreeSet::new(),
                    device_changes: Vec::new(),
                })
                .await
                .unwrap();
            });
            drop(feed);
            cx.run_until_parked();
            cx.read(|cx| {
                assert_eq!(
                    remote.read(cx).state(),
                    &LinkState::Refused(Access::Revoked)
                )
            });
            dials.set(0);
            tick(cx, Duration::from_secs(120));
            assert_eq!(dials.get(), 0, "revoked host redialed after Body::Refused");
            cx.read(|cx| remote.read(cx).retry());
            cx.run_until_parked();
            assert_eq!(dials.get(), 1);
            cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Reconnecting));
        }
    }

    for (host, access) in [("off", Access::Off), ("unknown", Access::Unknown)] {
        let (remote, mut pipes, dials) = connect(host);
        let mut feed = foreground.block_test(pipes.next()).unwrap();
        foreground.block_test(async {
            assert!(matches!(
                feed.recv().await.unwrap(),
                Request::Subscribe { .. }
            ));
            feed.send(&Welcome::Refused { refused: access })
                .await
                .unwrap();
        });
        drop(feed);
        cx.run_until_parked();
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Refused(access)));
        dials.set(0);
        tick(cx, Duration::from_secs(60));
        assert!(dials.get() >= 1, "{access:?} stopped retrying");
    }
}

#[gpui::test]
fn missions_of_uses_kept_record_when_call_fails_before_feed_drops(cx: &mut TestAppContext) {
    use detached_core::sessions::ledger::{Line, Record, forget};

    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut feed,
        &ticket("boot", 1),
        snapshot("v", 1, REPO),
    ));
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let saved = Record {
        at: 1_700_000_000,
        lines: vec![Line {
            id: "m1".into(),
            workspace: "workspace".into(),
            name: "Billing".into(),
            repos: vec!["api".into()],
            created: 1_700_000_000_000,
            archived: None,
            deleted: None,
            spent: Default::default(),
        }],
        kept: false,
    };
    let expected = Record {
        kept: true,
        ..saved.clone()
    };
    cx.read(|cx| saved.keep(crate::core(cx), "host").unwrap());

    // Call pipe breaks before the feed drops.
    let broken = cx.read(|cx| crate::session::missions_of(&scope, cx));
    drop(foreground.block_test(pipes.next()).unwrap());
    assert!(scope.is_connected());
    assert_eq!(foreground.block_test(broken).unwrap(), expected);

    // Non-link call failure before the feed drops also falls back to the kept record.
    let failed = cx.read(|cx| crate::session::missions_of(&scope, cx));
    let mut call = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(async {
        let Request::Start { id, .. } = call.recv().await.unwrap() else {
            panic!("expected a call");
        };
        let reply = serde_json::json!({
            "id": id,
            "reply": {"refused": "transport reset"}
        });
        call.send(&reply).await.unwrap();
    });
    assert!(scope.is_connected());
    assert_eq!(foreground.block_test(failed).unwrap(), expected);

    // Without a kept record, refusals and broken pipes report their actual reason.
    cx.read(|cx| forget(crate::core(cx), "host").unwrap());
    let refused = cx.read(|cx| crate::session::missions_of(&scope, cx));
    let mut call = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(async {
        let Request::Start { id, .. } = call.recv().await.unwrap() else {
            panic!("expected a call");
        };
        let reply = serde_json::json!({
            "id": id,
            "reply": {"refused": "This version of Detached does not do that."}
        });
        call.send(&reply).await.unwrap();
    });
    let err = foreground.block_test(refused).unwrap_err().to_string();
    assert!(err.contains("does not do that"), "{err}");

    let broken = cx.read(|cx| crate::session::missions_of(&scope, cx));
    drop(foreground.block_test(pipes.next()).unwrap());
    let err = foreground.block_test(broken).unwrap_err().to_string();
    assert!(!err.contains("Update Detached"), "{err}");
}

#[gpui::test]
fn missing_workspace_refuses_new_clients_with_gone_and_keeps_older_behavior(
    cx: &mut TestAppContext,
) {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("api");
    sb.state
        .add_folder(None, repo.display().to_string())
        .unwrap();
    let extra = sb.state.save_workspace("Extra".into(), None).unwrap();
    let Sandbox {
        dir: _host_dir,
        state,
    } = sb;
    let state = Arc::new(state);
    let mut host = cx.new_app();
    host.update(|cx| crate::init(state.clone(), cx));
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let foreground = cx.foreground_executor();

    let open_sub = |host: &TestAppContext, workspace: &str, version: Version| {
        let (mut reader, writer) = Pipe::pair();
        let server = host.update(|cx| serve_local(cx, writer));
        let welcome = foreground.block_test(async {
            reader
                .send(&Request::Subscribe {
                    workspace: workspace.into(),
                    version,
                })
                .await
                .unwrap();
            reader.recv::<Welcome>().await.unwrap()
        });
        (reader, server, welcome)
    };
    let old_version = Version {
        level: 2,
        ..Version::current()
    };

    // Subscribed clients get snapshots first; only level >= 3 receives Access::Gone on deletion.
    let (mut live_new, _serve_new, w_new) = open_sub(&host, &extra, Version::current());
    let (mut live_old, _serve_old, w_old) = open_sub(&host, &extra, old_version.clone());
    assert_eq!(w_new, Welcome::Version(Version::current()));
    assert_eq!(w_old, Welcome::Version(Version::current()));
    foreground.block_test(async {
        for pipe in [&mut live_new, &mut live_old] {
            let snap: Frame = pipe.recv().await.unwrap();
            assert!(matches!(snap.body, Body::Snapshot(_)));
            pipe.send(&0u64).await.unwrap();
        }
    });

    state.remove_workspace(extra.clone()).unwrap();
    host.update(crate::settings::refresh);
    crate::wait_until(&mut host, |cx| {
        Settings::get(cx).workspaces.iter().all(|w| w.id != extra)
    });
    let gone: Frame = foreground.block_test(live_new.recv()).unwrap();
    assert!(matches!(gone.body, Body::Refused(Access::Gone)));
    tick(&host, crate::blocking::FRAME);
    let old_next: Frame = foreground.block_test(live_old.recv()).unwrap();
    assert!(!matches!(old_next.body, Body::Refused(_)));

    // Subscribing after deletion: level >= 3 gets Access::Gone; level 2 gets Welcome::Version.
    let (_, _s1, welcome) = open_sub(&host, &extra, Version::current());
    assert_eq!(
        welcome,
        Welcome::Refused {
            refused: Access::Gone
        }
    );
    let (_, _s2, welcome) = open_sub(&host, &extra, old_version);
    assert_eq!(welcome, Welcome::Version(Version::current()));

    // A live empty-workspace feed delivers the first created workspace instead of Access::Gone.
    let empty_sb = Sandbox::new();
    let Sandbox {
        dir: _empty_dir,
        state: empty_state,
    } = empty_sb;
    let empty_state = Arc::new(empty_state);
    let mut empty_host = cx.new_app();
    empty_host.update(|cx| crate::init(empty_state.clone(), cx));
    crate::wait_until(&mut empty_host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let (mut live_empty, _s_empty, w_empty) = open_sub(&empty_host, "", Version::current());
    assert_eq!(w_empty, Welcome::Version(Version::current()));
    foreground.block_test(async {
        let snap: Frame = live_empty.recv().await.unwrap();
        assert!(matches!(snap.body, Body::Snapshot(_)));
        live_empty.send(&0u64).await.unwrap();
    });
    empty_state.save_workspace("First".into(), None).unwrap();
    empty_host.update(crate::settings::refresh);
    crate::wait_until(&mut empty_host, |cx| {
        !Settings::get(cx).workspaces.is_empty()
    });
    tick(&empty_host, crate::blocking::FRAME);
    let next: Frame = foreground.block_test(live_empty.recv()).unwrap();
    assert!(matches!(next.body, Body::Update(_)));
    let (_, _s_gone, w_gone) = open_sub(&empty_host, "", Version::current());
    assert_eq!(
        w_gone,
        Welcome::Refused {
            refused: Access::Gone
        }
    );
}

#[gpui::test]
fn an_incompatible_host_is_tried_again_after_ten_minutes(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor().clone();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let older = Version {
        protocol: Version::current().protocol - 1,
        ..Version::current()
    };
    foreground.block_test(async {
        assert!(matches!(
            feed.recv().await.unwrap(),
            Request::Subscribe { .. }
        ));
        feed.send(&Welcome::Version(older.clone())).await.unwrap();
        assert!(feed.recv::<u64>().await.is_err());
    });
    crate::wait_until(cx, |cx| {
        matches!(remote.read(cx).state(), LinkState::Incompatible { .. })
    });
    assert!(pipes.try_recv().is_err());

    cx.executor()
        .advance_clock(std::time::Duration::from_secs(10 * 60));
    cx.run_until_parked();
    let mut retry = pipes
        .try_recv()
        .expect("incompatible host should retry periodically");
    foreground.block_test(async {
        assert!(matches!(
            retry.recv().await.unwrap(),
            Request::Subscribe { .. }
        ));
        retry
            .send(&Welcome::Version(Version::current()))
            .await
            .unwrap();
        retry
            .send(&Frame {
                ticket: ticket("updated", 1),
                seq: 0,
                body: Body::Snapshot(Box::new(snapshot("updated", 1, REPO))),
                invalidations: BTreeSet::new(),
                device_changes: Vec::new(),
            })
            .await
            .unwrap();
        assert_eq!(retry.recv::<u64>().await.unwrap(), 0);
    });
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
}

#[gpui::test]
fn cancel_in_reports_refused_and_unknown_host_cancel(cx: &mut TestAppContext) {
    use crate::activity::{Level, Op};
    use crate::calls::Call;

    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let mut snap = snapshot("", 1, REPO);
    Arc::make_mut(&mut snap.rest).ops.push(Op {
        id: 7,
        tag: None,
        repo: REPO.into(),
        label: "Fetch".into(),
        line: String::new(),
        recent: Vec::new(),
    });
    foreground.block_test(welcome(&mut feed, &ticket("boot-1", 1), snap));
    let scope = cx.read(|cx| remote.read(cx).scope().clone());

    cx.update(|cx| Activity::cancel_in(&scope, 7, cx));
    foreground.block_test(async {
        let mut pipe = pipes.next().await.unwrap();
        let Request::Start { id, call, .. } = pipe.recv().await.unwrap() else {
            panic!("not a call");
        };
        assert!(matches!(*call, Call::CancelOp { op: 7 }));
        let refused = serde_json::json!({"id": id, "reply": {"refused": "stop refused"}});
        pipe.send(&refused).await.unwrap();
    });
    cx.run_until_parked();
    let notices = |cx: &TestAppContext| -> Vec<(Level, String)> {
        cx.read(|cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .map(|n| (n.level, n.title.clone()))
                .collect()
        })
    };
    assert_eq!(notices(cx), [(Level::Error, "stop refused".into())]);

    cx.update(|cx| Activity::cancel_in(&scope, 7, cx));
    foreground.block_test(async {
        let mut pipe = pipes.next().await.unwrap();
        let Request::Start { call, .. } = pipe.recv().await.unwrap() else {
            panic!("not a call");
        };
        assert!(matches!(*call, Call::CancelOp { op: 7 }));
        drop(pipe);
    });
    cx.run_until_parked();
    let got = notices(cx);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[1].0, Level::Error);
    assert!(got[1].1.to_lowercase().contains("confirm"), "{:?}", got[1]);
}

fn seed_quiet_council(sb: &Sandbox) -> String {
    use detached_core::adapters::{BLOCK, CLAUDE, Config};
    use detached_core::council::marks::{self, Mark};

    let repo = sb.clone_pair("repo");
    sb.commit(&repo, "README.md", "hi\n", "init");
    sb.git(&repo, &["switch", "-qc", "feat"]);
    sb.commit(&repo, "a.txt", "let x = 1\n", "feat");
    sb.git(&repo, &["switch", "-q", "main"]);
    let repo_str = repo.display().to_string();
    sb.state.add_folder(None, repo_str.clone()).unwrap();
    let fake = detached_core::testutil::claude::fake();
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli: [(CLAUDE.id.into(), fake.display().to_string())].into(),
                codex: false,
                ..Config::default()
            },
        )
        .unwrap();
    sb.state
        .set_block(
            marks::BLOCK,
            marks::Council {
                repos: vec![Mark {
                    name: repo_str.clone(),
                    ..Mark::default()
                }],
                ..marks::Council::default()
            },
        )
        .unwrap();
    let (modes, roles) = (
        sb.state.config_dir.join("modes"),
        sb.state.config_dir.join("roles"),
    );
    std::fs::create_dir_all(&modes).unwrap();
    std::fs::create_dir_all(&roles).unwrap();
    std::fs::write(
        modes.join("quiet.md"),
        "+++\ngraph = [\"find\", \"verify\"]\nmerge = \"sonnet\"\nverifiers = [\"sonnet\"]\n\
         block = [\"major\"]\n[[seat]]\nrole = \"waiter\"\nmodel = \"opus\"\n+++\nReview.\n",
    )
    .unwrap();
    std::fs::write(
        roles.join("waiter.md"),
        "+++\nlenses = [\"bugs\"]\n+++\nfake: wait never\n",
    )
    .unwrap();
    repo_str
}

#[gpui::test]
fn streaming_chat_chunks_do_not_recapture_unchanged_subsystems(cx: &mut TestAppContext) {
    use detached_core::council::run::Start;
    use detached_core::sessions::MAIN;

    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let repo_str = seed_quiet_council(&sb);
    let Sandbox { dir: _dir, state } = sb;
    host.update(|cx| {
        crate::init(Arc::new(state), cx);
        council::set_reach(cx, || true);
    });
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let local = host.read(|cx| Workspace::get(cx).local_id().clone());
    let run = host.update(|cx| {
        let start = Start {
            repo: repo_str.clone(),
            branch: "feat".into(),
            base: "main".into(),
            mode: "quiet".into(),
            ..Default::default()
        };
        council::start_in(local.clone(), start, cx)
    });
    crate::wait_until(&mut host, |cx| {
        let c = run.read(cx);
        c.phase == council::Phase::Running
            && c.live.iter().any(|l| l.status == council::Status::Running)
    });
    let chat = host.update(|cx| {
        let c = chat::local(
            local.workspace.clone(),
            MAIN.into(),
            repo_str,
            0,
            vec![],
            cx,
        );
        assert!(c.update(cx, |c, cx| c.send("fake: say hi; wait never", cx)));
        c
    });
    crate::wait_until(&mut host, |cx| {
        chat.read(cx).current().is_some_and(|s| {
            s.read(cx)
                .items
                .iter()
                .any(|i| matches!(i, crate::session::Item::Text(_)))
        })
    });
    let session = host.read(|cx| chat.read(cx).current().unwrap().clone());
    cx.run_until_parked();

    let (mut reader, writer) = Pipe::pair();
    let _server = host.update(|cx| serve_local(cx, writer));
    let foreground = cx.foreground_executor();
    foreground.block_test(async {
        let sub = Request::Subscribe {
            workspace: local.workspace.clone(),
            version: Version::current(),
        };
        reader.send(&sub).await.unwrap();
        assert_eq!(
            reader.recv::<Welcome>().await.unwrap(),
            Welcome::Version(Version::current())
        );
        let first: Frame = reader.recv().await.unwrap();
        assert!(matches!(first.body, Body::Snapshot(_)));
        reader.send(&first.seq).await.unwrap();
    });

    for chunk in [" one", " two", " three"] {
        host.update(|cx| {
            session.update(cx, |s, cx| {
                match s.items.last_mut() {
                    Some(crate::session::Item::Text(text)) => text.push_str(chunk),
                    _ => s.items.push(crate::session::Item::Text(chunk.into())),
                }
                cx.notify();
            });
        });
        tick(cx, crate::blocking::FRAME);
        let frame: Frame = foreground.block_test(reader.recv()).unwrap();
        foreground.block_test(reader.send(&frame.seq)).unwrap();
        let Body::Update(patch) = frame.body else {
            panic!("expected an update");
        };
        assert!(!patch.transcripts.is_empty(), "chat delta must stream");
        assert!(
            patch.councils.is_empty(),
            "streaming chat chunk re-captured unchanged councils"
        );
    }

    host.update(|cx| {
        run.update(cx, |c, cx| c.cancel(cx));
        chat.update(cx, |c, cx| c.end(cx));
    });
    crate::wait_until(&mut host, |cx| {
        matches!(
            run.read(cx).phase,
            council::Phase::Ended | council::Phase::Failed(_)
        )
    });
}

fn slow_pair(bytes_per_sec: usize, executor: gpui::BackgroundExecutor) -> (Pipe, Pipe) {
    let (client, client_back) = Pipe::pair();
    let (host_back, host) = Pipe::pair();
    for (mut rx, mut tx) in [
        (client_back.rx, host_back.tx),
        (host_back.rx, client_back.tx),
    ] {
        let timer = executor.clone();
        executor
            .spawn(async move {
                while let Some(frame) = rx.next().await {
                    let ms = (frame.len() as u64 * 1000) / bytes_per_sec as u64;
                    if ms > 0 {
                        timer.timer(Duration::from_millis(ms)).await;
                    }
                    if tx.send(frame).await.is_err() {
                        break;
                    }
                }
            })
            .detach();
    }
    (client, host)
}

fn boot_slow_host(
    cx: &mut TestAppContext,
) -> (
    TestAppContext,
    tempfile::TempDir,
    ScopeId,
    Entity<chat::Chat>,
) {
    use detached_core::adapters::{BLOCK, CLAUDE, Config};
    use detached_core::sessions::MAIN;

    let mut host = cx.new_app();
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    sb.commit(&repo, "README.md", "hi\n", "init");
    let repo_str = repo.display().to_string();
    sb.state.add_folder(None, repo_str.clone()).unwrap();
    let fake = detached_core::testutil::claude::fake();
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli: [(CLAUDE.id.into(), fake.display().to_string())].into(),
                codex: false,
                ..Config::default()
            },
        )
        .unwrap();
    let Sandbox { dir, state } = sb;
    host.update(|cx| crate::init(Arc::new(state), cx));
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let local = host.read(|cx| Workspace::get(cx).local_id().clone());
    manage(&host, Command::SetEnabled(true)).unwrap();
    let fast_owner = device_pipe(&host, "owner");
    let pairing = join(cx, &fast_owner, invite(&host)).unwrap();
    manage(
        &host,
        Command::Approve {
            knock: pairing.knock.id.clone(),
        },
    )
    .unwrap();
    cx.foreground_executor()
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();
    let chat = host.update(|cx| {
        let c = chat::local(
            local.workspace.clone(),
            MAIN.into(),
            repo_str,
            0,
            vec![],
            cx,
        );
        assert!(c.update(cx, |c, cx| c.send("fake: say hi", cx)));
        c
    });
    crate::wait_until(&mut host, |cx| {
        !chat.read(cx).busy(cx)
            && chat
                .read(cx)
                .current()
                .is_some_and(|s| !s.read(cx).items.is_empty())
    });
    (host, dir, local, chat)
}

#[gpui::test]
fn a_slow_link_carries_a_big_snapshot_and_a_large_prompt(cx: &mut TestAppContext) {
    use detached_core::backend::{Part, Prompt};

    use crate::calls::ChatAction;

    let _client = crate::boot(cx);
    let (host, _dir, local, chat) = boot_slow_host(cx);
    let foreground = cx.foreground_executor().clone();
    let chat_id = host.update(|cx| {
        let session = chat.read(cx).current().unwrap().clone();
        session.update(cx, |s, cx| {
            s.items
                .push(crate::session::Item::Text("x".repeat(2 * 1024 * 1024)));
            cx.notify();
        });
        chat.read(cx).id().to_owned()
    });
    cx.run_until_parked();

    let bg = host.read(|cx| cx.background_executor().clone());
    let (tx, mut rx) = mpsc::unbounded();
    host.update(|cx| {
        crate::spawn(cx, async move |cx| {
            while let Some(pipe) = rx.next().await {
                cx.update(|cx| crate::calls::serve(cx, pipe, "owner".into()))
                    .detach();
            }
        })
        .detach();
    });
    let slow_owner = {
        let bg = bg.clone();
        move || {
            let (client, server) = slow_pair(80 * 1024, bg.clone());
            std::future::ready(
                tx.unbounded_send(server)
                    .map(|_| client)
                    .map_err(|_| closed()),
            )
        }
    };
    let remote =
        cx.update(|cx| Remote::connect("home".into(), local.workspace.clone(), slow_owner, cx));
    for _ in 0..40 {
        tick(cx, Duration::from_secs(1));
        if cx.read(|cx| remote.read(cx).state() == &LinkState::Online) {
            break;
        }
    }
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));
    for _ in 0..15 {
        tick(cx, Duration::from_secs(1));
    }
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));

    let prompt = Prompt {
        text: "fake: say ok".into(),
        parts: vec![Part::Image {
            mime: "image/png".into(),
            data: vec![0x5a; 5 * 1024 * 1024],
        }],
        ..Prompt::default()
    };
    let scope = cx.read(|cx| remote.read(cx).scope().clone());
    let mut send = cx
        .read(|cx| {
            scope.chat_action(
                cx,
                chat_id,
                ChatAction::Prompt {
                    receipt: "big-image".into(),
                    prompt,
                    waits: false,
                },
            )
        })
        .fuse();
    let mut outcome = None;
    for _ in 0..120 {
        if let Some(done) = (&mut send).now_or_never() {
            outcome = Some(done);
            break;
        }
        tick(cx, Duration::from_secs(1));
    }
    assert!(matches!(outcome, Some(WriteOutcome::Confirmed(()))));

    // An unpaired stranger still times out after OPEN_TIMEOUT.
    let (mut client, server_pipe) = slow_pair(80 * 1024, bg);
    let served = host
        .read(|cx| crate::calls::serve(cx, server_pipe, "stranger".into()))
        .fuse();
    foreground
        .block_test(client.tx.send(vec![b'a'; 1024 * 1024]))
        .unwrap();
    for _ in 0..6 {
        tick(cx, Duration::from_secs(1));
    }
    assert!(served.now_or_never().is_some_and(|r| r.is_err()));

    host.update(|cx| chat.update(cx, |c, cx| c.end(cx)));
}

#[gpui::test]
fn a_slow_first_snapshot_page_gets_silence_not_dial(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(async {
        assert!(matches!(
            feed.recv().await.unwrap(),
            Request::Subscribe { .. }
        ));
        feed.send(&Welcome::Version(Version::current()))
            .await
            .unwrap();
    });
    for _ in 0..6 {
        tick(cx, Duration::from_secs(1));
    }
    foreground.block_test(async {
        feed.send(&Frame {
            ticket: ticket("slow-first", 1),
            seq: 0,
            body: Body::Snapshot(Box::new(snapshot("ok", 1, REPO))),
            invalidations: BTreeSet::new(),
            device_changes: Vec::new(),
        })
        .await
        .unwrap();
        assert_eq!(feed.recv::<u64>().await.unwrap(), 0);
    });
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));
}

#[gpui::test]
fn unknown_invalidations_from_a_newer_host_do_not_drop_the_link(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    foreground.block_test(welcome(
        &mut feed,
        &ticket("boot", 1),
        snapshot("ok", 1, REPO),
    ));
    let reads = Rc::new(Cell::new(0));
    let _held = cx.update(|cx| {
        let scope = remote.read(cx).scope().clone();
        let reads = reads.clone();
        let watched = resource::named(
            cx,
            scope,
            "turns".into(),
            Policy {
                fresh_for: None,
                poll: None,
            },
            vec![On::Turns],
            move |_, _| {
                reads.set(reads.get() + 1);
                Task::ready(Ok(()))
            },
        );
        Interest::new(watched, cx)
    });
    cx.run_until_parked();
    let before = reads.get();

    let frame = serde_json::json!({
        "ticket": { "boot": "boot", "stream": 1 },
        "seq": 1,
        "body": "Pulse",
        "invalidations": ["Turns", "FutureEvent", { "FutureArg": "x" }],
    });
    foreground.block_test(async {
        feed.send(&frame).await.unwrap();
        assert_eq!(feed.recv::<u64>().await.unwrap(), 1);
    });
    cx.run_until_parked();
    assert_eq!(reads.get(), before + 1);
    cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));
}

#[gpui::test]
fn disconnecting_clears_online_devices_while_keeping_paired_list(cx: &mut TestAppContext) {
    let _client = crate::boot(cx);
    let (remote, mut pipes) = mock(cx);
    let foreground = cx.foreground_executor();
    let mut feed = foreground.block_test(pipes.next()).unwrap();
    let mut snap = snapshot("ok", 1, REPO);
    snap.rest = Arc::new(Rest {
        devices: Some(devices::Devices {
            enabled: true,
            revision: 1,
            paired: [("peer-1".into(), "Laptop".into())].into(),
            pending: vec![],
            last_seen: [("peer-1".into(), 100)].into(),
            online: ["peer-1".into()].into(),
        }),
        ..Rest::default()
    });
    foreground.block_test(welcome(&mut feed, &ticket("boot-a", 1), snap));
    cx.read(|cx| {
        let d = remote.read(cx).devices().unwrap();
        assert!(d.online.contains("peer-1"));
    });
    drop(feed);
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Reconnecting);
    cx.read(|cx| {
        let d = remote.read(cx).devices().unwrap();
        assert!(d.online.is_empty(), "stale online devices: {:?}", d.online);
        assert_eq!(d.paired.get("peer-1").map(String::as_str), Some("Laptop"));
        assert_eq!(d.last_seen.get("peer-1"), Some(&100));
    });
}

#[gpui::test]
fn peer_last_seen_persists_on_disconnect_without_bumping_revision(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host_dir = crate::boot(&mut host);
    let _client_dir = crate::boot(cx);
    let owner = device_pipe(&host, "owner");
    manage(&host, Command::SetEnabled(true)).unwrap();
    let pairing = join(cx, &owner, invite(&host)).unwrap();
    manage(
        &host,
        Command::Approve {
            knock: pairing.knock.id.clone(),
        },
    )
    .unwrap();
    cx.foreground_executor()
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();

    let core = host.read(|cx| crate::core(cx).clone());
    let path = core.data_dir.join("remote-devices.json");
    let mut raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let revision = raw["revision"].as_u64().unwrap();
    raw["last_seen"]["owner"] = serde_json::json!(1_000);
    std::fs::write(&path, serde_json::to_vec(&raw).unwrap()).unwrap();
    drop(host);

    let mut host = cx.new_app();
    host.update(|cx| crate::init(core.clone(), cx));
    crate::wait_until(&mut host, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let devices::Reply::List(before) = manage(&host, Command::List).unwrap() else {
        panic!("expected device roster");
    };
    assert_eq!(before.last_seen.get("owner"), Some(&1_000));
    assert_eq!(before.revision, revision);

    // Connecting updates in-memory presence without rewriting the file on disk.
    host.update(|cx| devices::peer_connected(cx, "owner"));
    crate::wait_until(&mut host, crate::blocking::idle);
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(on_disk["last_seen"]["owner"], 1_000);
    assert_eq!(on_disk["revision"], revision);

    // Disconnecting persists the updated timestamp without changing the roster revision.
    host.update(|cx| devices::peer_disconnected(cx, "owner"));
    crate::wait_until(&mut host, |_| {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap())
            .ok()
            .and_then(|v| v["last_seen"]["owner"].as_i64())
            .is_some_and(|ts| ts > 1_000)
    });
    drop(host);

    let mut restarted = cx.new_app();
    restarted.update(|cx| crate::init(core, cx));
    crate::wait_until(&mut restarted, |cx| {
        crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
    });
    let devices::Reply::List(after) = manage(&restarted, Command::List).unwrap() else {
        panic!("expected device roster");
    };
    assert!(
        after.last_seen.get("owner").copied().unwrap_or(0) > 1_000,
        "{:?}",
        after.last_seen
    );
    assert_eq!(after.revision, revision);
}

#[gpui::test]
fn noisy_updates_from_another_workspace_do_not_starve_the_heartbeat(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host_dir = crate::boot(&mut host);
    let _client_dir = crate::boot(cx);
    let workspace = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let remote =
        host.read(|host| cx.update(|cx| Remote::loopback("home".into(), workspace, host, cx)));
    crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

    // Ring the host feed faster than FRAME with unchanged state past SILENCE.
    let step = crate::blocking::FRAME / 2;
    let steps = (SILENCE + Duration::from_secs(1)).as_millis() / step.as_millis();
    for _ in 0..steps {
        host.update(|cx| Activity::global(cx).update(cx, |_, cx| cx.notify()));
        tick(cx, step);
        cx.read(|cx| assert_eq!(remote.read(cx).state(), &LinkState::Online));
    }
}

#[gpui::test]
fn self_authored_device_changes_are_not_echoed_back_to_the_actor(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let mut watcher = cx.new_app();
    let _host = crate::boot(&mut host);
    let _owner = crate::boot(cx);
    let _watcher = crate::boot(&mut watcher);
    let ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
    let foreground = cx.foreground_executor().clone();
    manage(&host, Command::SetEnabled(true)).unwrap();

    let pair_named = |app: &TestAppContext, endpoint: &str, name: &str| {
        let open = device_pipe(&host, endpoint);
        let code = invite(&host);
        let pipe = foreground.block_test(open()).unwrap();
        let name = name.to_owned();
        let task = app.update(|cx| cx.spawn(async move |cx| knock(pipe, code, name, cx).await));
        let pairing = foreground.block_test(task).unwrap();
        let knock = pairing.knock.id.clone();
        manage(&host, Command::Approve { knock }).unwrap();
        foreground
            .block_test(pairing.wait(std::future::ready(true)))
            .unwrap();
        open
    };
    let owner_pipe = pair_named(cx, "owner", "Owner");
    let watcher_pipe = pair_named(&watcher, "watcher", "Watcher");
    let joiner_pipe = device_pipe(&host, "joiner");

    let owner = cx.update(|cx| Remote::connect("home".into(), ws.clone(), owner_pipe, cx));
    let peer = watcher.update(|cx| Remote::connect("home".into(), ws, watcher_pipe, cx));
    crate::wait_until(cx, |cx| owner.read(cx).state() == &LinkState::Online);
    crate::wait_until(&mut watcher, |cx| {
        peer.read(cx).state() == &LinkState::Online
    });

    let run = |app: &TestAppContext, command| {
        foreground.block_test(app.read(|cx| owner.read(cx).manage(command, cx)))
    };
    let WriteOutcome::Confirmed(devices::Reply::Invite(inv)) = run(cx, Command::Invite) else {
        panic!("expected invitation");
    };
    let pairing = join(cx, &joiner_pipe, inv.code).unwrap();
    let knock = pairing.knock.id.clone();
    let reply = run(cx, Command::Approve { knock });
    assert!(matches!(
        reply,
        WriteOutcome::Confirmed(devices::Reply::Done)
    ));
    foreground
        .block_test(pairing.wait(std::future::ready(true)))
        .unwrap();
    tick(cx, crate::blocking::FRAME);
    crate::wait_until(cx, |cx| {
        owner
            .read(cx)
            .devices()
            .is_some_and(|d| d.paired.contains_key("joiner"))
    });
    crate::wait_until(&mut watcher, |cx| {
        peer.read(cx)
            .devices()
            .is_some_and(|d| d.paired.contains_key("joiner"))
    });
    let count = |app: &TestAppContext, title: &str| {
        app.read(|cx| {
            Activity::global(cx)
                .read(cx)
                .notices
                .iter()
                .filter(|n| n.title == title)
                .count()
        })
    };
    assert_eq!(count(cx, "New device paired: Laptop"), 0);
    assert_eq!(count(&watcher, "New device paired: Laptop"), 1);

    let reply = run(
        cx,
        Command::Revoke {
            endpoint: "joiner".into(),
        },
    );
    assert!(matches!(
        reply,
        WriteOutcome::Confirmed(devices::Reply::Done)
    ));
    tick(cx, crate::blocking::FRAME);
    crate::wait_until(cx, |cx| {
        owner
            .read(cx)
            .devices()
            .is_some_and(|d| !d.paired.contains_key("joiner"))
    });
    crate::wait_until(&mut watcher, |cx| {
        peer.read(cx)
            .devices()
            .is_some_and(|d| !d.paired.contains_key("joiner"))
    });
    assert_eq!(count(cx, "Device revoked: Laptop"), 0);
    assert_eq!(count(&watcher, "Device revoked: Laptop"), 1);
    assert_eq!(count(&watcher, "New device paired: Laptop"), 0);

    // Revocations made on the host itself still announce to connected peers.
    manage(
        &host,
        Command::Revoke {
            endpoint: "watcher".into(),
        },
    )
    .unwrap();
    tick(cx, crate::blocking::FRAME);
    crate::wait_until(cx, |cx| {
        owner
            .read(cx)
            .devices()
            .is_some_and(|d| !d.paired.contains_key("watcher"))
    });
    assert_eq!(count(cx, "Device revoked: Watcher"), 1);
}
