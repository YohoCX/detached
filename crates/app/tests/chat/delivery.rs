use super::*;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui_kit::{Entity, Global, Task, Window};
use kernel::calls::{Call, ChatAction, Pipe, WriteOutcome, serve_local};
use kernel::chat::Chat;
use kernel::remote::{LinkState, Remote};
use kernel::workspace::Workspace;
use std::{cell::RefCell, rc::Rc, sync::Arc};

struct HostPipeServer {
    _accept: Task<()>,
}

impl Global for HostPipeServer {}

struct HostChat {
    app: TestApp,
    host: TestAppContext,
    chat: Entity<Chat>,
    remote: Entity<Remote>,
    next: Rc<RefCell<Option<oneshot::Sender<Pipe>>>>,
    _dir: tempfile::TempDir,
}

impl HostChat {
    fn open(cx: &mut TestAppContext) -> Self {
        let host = cx.new_app();
        let sb = Sandbox::new();
        let repo = repo(&sb, "host")
            .canonicalize()
            .unwrap()
            .display()
            .to_string();
        sb.state.add_folder(None, repo.clone()).unwrap();
        claude(&sb, &detached_core::testutil::claude::fake());
        let workspace = sb.state.get_settings().workspaces[0].id.clone();
        let owner = detached_core::sessions::MAIN;
        let Sandbox { dir, state } = sb;
        let (pipes, mut waiting) = mpsc::unbounded();
        let chat = host.update(|cx| {
            kernel::init(Arc::new(state), cx);
            let accept = kernel::spawn(cx, async move |cx| {
                while let Some(pipe) = waiting.next().await {
                    cx.update(|cx| serve_local(cx, pipe)).detach();
                }
            });
            cx.set_global(HostPipeServer { _accept: accept });
            kernel::chat::local(workspace.clone(), owner.into(), repo.clone(), 0, vec![], cx)
        });
        let mut app = open_app(cx);
        let next = Rc::new(RefCell::new(None::<oneshot::Sender<Pipe>>));
        let intercept = next.clone();
        let remote = app.update(|_, cx| {
            Remote::connect(
                "Home".into(),
                workspace,
                move || {
                    if let Some(hold) = intercept.borrow_mut().take() {
                        let (client, pipe) = Pipe::pair();
                        assert!(hold.send(pipe).is_ok());
                        std::future::ready(Ok(client))
                    } else {
                        std::future::ready(open_test_pipe(&pipes))
                    }
                },
                cx,
            )
        });
        wait_until(&mut app, |app| {
            app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
        });
        app.update(|_, cx| {
            let scope = remote.read(cx).scope().id().clone();
            Workspace::global(cx).update(cx, |w, cx| {
                w.show_in_scope(scope, owner.into(), Doc::Chat { repo, n: 0 }, false, cx)
            });
        });
        app.click("chat.composer");
        Self {
            app,
            host,
            chat,
            remote,
            next,
            _dir: dir,
        }
    }

    fn count(&self, text: &str) -> usize {
        self.host.read(|cx| {
            self.chat
                .read(cx)
                .feed(cx)
                .filter(|(_, i)| matches!(i, Item::User(t) if t == text))
                .count()
        })
    }

    fn hold_request(&self) -> oneshot::Receiver<Pipe> {
        let (tx, rx) = oneshot::channel();
        assert!(self.next.replace(Some(tx)).is_none());
        rx
    }
}

fn status_row(w: &Window, status: &str) -> Option<usize> {
    (0..64).find(|&i| {
        w.try_find(("chat.delivery", i))
            .is_some_and(|e| e.label() == Some(status))
    })
}

fn wait_status(app: &mut VisualTestContext, status: &str) -> usize {
    let mut row = None;
    wait_until(app, |app| {
        app.update(|w, cx| {
            w.render_frame(cx);
            row = status_row(w, status);
            row.is_some()
        })
    });
    row.unwrap()
}

#[gpui_kit::test]
fn enter_and_send_show_the_prompt_and_file_in_the_first_frame(cx: &mut TestAppContext) {
    let mut f = HostChat::open(cx);
    let file = f.app.sb.path("brief.txt");
    std::fs::write(&file, "attached").unwrap();
    for (n, message) in ["say first", "say second"].into_iter().enumerate() {
        f.app.input(message);
        paste_files(&mut f.app, &[&file]);
        wait_until(&mut f.app, |app| {
            label(app, "chat.attached.0").is_some_and(|name| name.ends_with("8 B"))
        });
        f.app.update(|w, cx| {
            if n == 0 {
                w.press("enter", cx);
            } else {
                w.click("chat.send", cx);
            }
            w.render_frame(cx);
            let row =
                status_row(w, "Sending…").expect("first frame, before the executor runs the write");
            assert_eq!(
                w.find(("chat.item", row)).label(),
                Some(format!("You: {message}\nbrief.txt").as_str())
            );
            assert!(w.try_find("chat.attached.0").is_none());
            let input = w
                .within("chat.composer")
                .find_all_by_role(Role::MultilineTextInput)
                .pop()
                .unwrap();
            assert!(input.value().is_none_or(str::is_empty));
            assert_eq!(input.focused(), Some(true));
            w.press("enter", cx);
        });
        let attachment = format!("Attached: File {} · brief.txt", n + 1);
        wait_until(&mut f.app, |app| {
            app.update(|w, cx| {
                w.render_frame(cx);
                (0usize..64).any(|i| {
                    w.try_find(("chat.item", i))
                        .is_some_and(|e| e.label() == Some(attachment.as_str()))
                        && w.try_find(("chat.delivery", i))
                            .is_some_and(|e| e.label() == Some("Sent"))
                })
            })
        });
        assert_eq!(f.count(message), 1);
        assert_eq!(
            items(&mut f.app)
                .iter()
                .filter(|s| **s == format!("You: {message}"))
                .count(),
            1
        );
    }
}

#[gpui_kit::test]
fn an_identical_next_draft_survives_the_reply_and_mirror(cx: &mut TestAppContext) {
    let mut f = HostChat::open(cx);
    let message = "say again";
    f.app.input(message);
    f.app.update(|w, cx| {
        w.press("enter", cx);
        w.input(message, cx);
        w.press("enter", cx);
        w.render_frame(cx);
        assert_eq!(w.find("chat.send").disabled(), Some(true));
    });
    wait_status(&mut f.app, "Sent");
    assert_eq!(composer(&mut f.app).value(), Some(message));
    assert_eq!(f.count(message), 1);
    assert_eq!(f.app.find("chat.send").unwrap().disabled(), None);
}

#[gpui_kit::test]
fn a_returned_queued_prompt_and_the_next_draft_keep_their_own_files(cx: &mut TestAppContext) {
    let mut f = HostChat::open(cx);
    f.host
        .update(|cx| f.chat.update(cx, |c, cx| assert!(c.send(HANG, cx))));
    working(&mut f.app);
    // The turn never takes this one, so the next stays queued behind it.
    f.host
        .update(|cx| f.chat.update(cx, |c, cx| assert!(c.send("in flight", cx))));
    let first = f.app.sb.path("first.txt");
    let next = f.app.sb.path("next.txt");
    std::fs::write(&first, "one").unwrap();
    std::fs::write(&next, "two").unwrap();
    f.app.input("first prompt");
    paste_files(&mut f.app, &[&first]);
    wait_until(&mut f.app, |app| {
        label(app, "chat.attached.0").is_some_and(|s| s.ends_with("3 B"))
    });
    f.app.click("chat.send");
    f.app.input("next draft");
    paste_files(&mut f.app, &[&next]);
    let queued = wait_status(&mut f.app, "Queued") + 1;
    wait_until(&mut f.app, |app| {
        label(app, ("chat.item", queued)).is_some_and(|l| l.contains("first.txt"))
    });
    assert_eq!(f.app.find("chat.send").unwrap().disabled(), Some(true));
    f.host
        .update(|cx| f.chat.update(cx, |c, cx| c.unqueue(1, false, cx)));
    let refused = wait_status(&mut f.app, "Refused");
    assert_eq!(composer(&mut f.app).value(), Some("next draft"));
    f.app.click(("chat.restoreDraft", refused));
    assert_eq!(composer(&mut f.app).value(), Some("first prompt"));
    assert!(
        label(&mut f.app, "chat.attached.0")
            .unwrap()
            .contains("first.txt")
    );
    let saved = wait_status(&mut f.app, "Saved draft");
    f.app.click(("chat.restoreDraft", saved));
    assert_eq!(composer(&mut f.app).value(), Some("next draft"));
    wait_until(&mut f.app, |app| {
        label(app, "chat.attached.0").is_some_and(|s| s.contains("next.txt") && s.ends_with("3 B"))
    });
    f.host.update(|cx| kernel::chat::close(&f.chat, cx));
}

#[gpui_kit::test]
fn a_host_refusal_leaves_the_next_draft_in_the_focused_editor(cx: &mut TestAppContext) {
    let mut f = HostChat::open(cx);
    f.app.input("first prompt");
    let request = f.hold_request();
    f.app.click("chat.send");
    f.app.input("next draft");
    let pipe = f.app.foreground_executor().block_test(request).unwrap();
    f.host.update(|cx| {
        f.chat.update(cx, |chat, cx| {
            chat.terminal = true;
            cx.notify();
        })
    });
    let _write = f.host.update(|cx| serve_local(cx, pipe));
    let i = wait_status(&mut f.app, "Refused");
    let input = composer(&mut f.app);
    assert_eq!(input.value(), Some("next draft"));
    assert_eq!(input.focused(), Some(true));
    assert!(f.app.find(("chat.restoreDraft", i)).is_some());
    assert_eq!(f.count("first prompt"), 0);

    for _ in 0..3 {
        f.app.press("secondary-=");
    }
    wait_until(&mut f.app, |app| app.settings(|s| s.text_size()) == 130);
    assert!(ui::theme::control::height() > px(30.));
    f.app.simulate_resize(size(px(420.), px(760.)));
    let bubble = f.app.find(("chat.item", i)).unwrap().bounds();
    let reason = f.app.find(("chat.delivery.reason", i)).unwrap().bounds();
    let status = f.app.find(("chat.delivery", i)).unwrap().bounds();
    let restore = f.app.find(("chat.restoreDraft", i)).unwrap().bounds();
    assert!(
        reason.bottom() <= status.top() + px(1.),
        "refusal reason sits on its own line above status/actions: {reason:?} vs {status:?}"
    );
    assert!(
        reason.right() <= bubble.right() + px(1.),
        "refusal reason stays inside bubble: {reason:?} vs {bubble:?}"
    );
    assert!(
        (restore.size.height - ui::theme::control::height()).abs() <= px(1.),
        "delivery button stays single-line: {restore:?}"
    );
    assert!(
        restore.right() <= bubble.right() + px(1.),
        "delivery button stays inside bubble: {restore:?} vs {bubble:?}"
    );
}

#[gpui_kit::test]
fn lost_request_and_lost_reply_reconcile_one_receipt_on_reconnect(cx: &mut TestAppContext) {
    let mut f = HostChat::open(cx);
    let message = "say delivered";
    let executor = f.app.foreground_executor().clone();
    let file = f.app.sb.path("brief.txt");
    std::fs::write(&file, "retry attachment").unwrap();
    f.app.input(message);
    paste_files(&mut f.app, &[&file]);
    wait_until(&mut f.app, |app| {
        label(app, "chat.attached.0").is_some_and(|name| name.ends_with("16 B"))
    });
    let first = f.hold_request();
    f.app.press("enter");
    let mut pipe = executor.block_test(first).unwrap();
    let read_call = |frame: &[u8]| {
        let mut request: serde_json::Value = serde_json::from_slice(&frame[4..]).unwrap();
        serde_json::from_value(request["start"]["call"].take()).unwrap()
    };
    let read_prompt = |frame: &[u8]| {
        let call = read_call(frame);
        let Call::ChatAction {
            chat,
            action: ChatAction::Prompt {
                receipt, prompt, ..
            },
        } = call
        else {
            panic!("expected the chat prompt, got {}", json!(call));
        };
        (chat, receipt, prompt)
    };
    let first = read_prompt(&executor.block_test(pipe.rx.next()).unwrap());
    drop(pipe);
    let retry = wait_status(&mut f.app, "Delivery unconfirmed");
    assert_eq!(f.count(message), 0);
    f.app.input("next phrase");
    let lookup = f.hold_request();
    f.app.click(("chat.retry", retry));
    let mut lookup = executor.block_test(lookup).unwrap();
    let request = executor.block_test(lookup.rx.next()).unwrap();
    let Call::PromptReceipt { chat, receipt } = read_call(&request) else {
        panic!("Retry should first check whether the host has the receipt");
    };
    assert_eq!((&chat, &receipt), (&first.0, &first.1));
    let (mut upstream, host) = Pipe::pair();
    let _lookup = f.host.update(|cx| serve_local(cx, host));
    upstream.tx.try_send(request).unwrap();
    let absent = executor.block_test(upstream.rx.next()).unwrap();
    let reply: serde_json::Value = serde_json::from_slice(&absent[4..]).unwrap();
    assert_eq!(reply["reply"], json!({"promptReceipt": null}));

    let second = f.hold_request();
    lookup.tx.try_send(absent).unwrap();
    let mut client = executor.block_test(second).unwrap();
    let request = executor.block_test(client.rx.next()).unwrap();
    let (id, receipt, prompt) = read_prompt(&request);
    assert_eq!((&id, &receipt, &prompt), (&first.0, &first.1, &first.2));

    let (mut upstream, host) = Pipe::pair();
    upstream.tx.try_send(request).unwrap();
    let _write = f.host.update(|cx| serve_local(cx, host));
    let ack = executor.block_test(upstream.rx.next()).unwrap();
    let ack: serde_json::Value = serde_json::from_slice(&ack[4..]).unwrap();
    assert_eq!(ack["reply"], "accepted");
    let written = executor.block_test(upstream.rx.next()).unwrap();
    let written: serde_json::Value = serde_json::from_slice(&written[4..]).unwrap();
    assert_eq!(written["reply"], "written");
    drop(client);
    let old = f.app.update(|_, cx| f.remote.read(cx).scope().clone());
    drop(f.remote);
    f.app.update(|_, _| {});
    assert!(!old.is_connected());
    let ws = old.id().workspace.clone();
    let remote = f.host.read(|server| {
        f.app
            .update(|_, cx| Remote::loopback("Home".into(), ws, server, cx))
    });
    wait_until(&mut f.app, |app| {
        app.update(|_, cx| remote.read(cx).state() == &LinkState::Online)
    });
    let sent = wait_status(&mut f.app, "Sent");
    assert!(f.app.find(("chat.retry", sent)).is_none());
    let replay = f.app.update(|_, cx| {
        remote.read(cx).scope().chat_action(
            cx,
            id,
            ChatAction::Prompt {
                receipt: receipt.clone(),
                prompt,
                waits: false,
            },
        )
    });
    assert!(matches!(
        executor.block_test(replay),
        WriteOutcome::Confirmed(())
    ));
    let attachment = f.host.read(|cx| {
        let chat = f.chat.read(cx);
        assert_eq!(
            chat.prompt_state(&receipt, cx),
            Some(kernel::session::PromptState::Sent)
        );
        assert_eq!(
            chat.feed(cx)
                .filter(|(_, i)| matches!(i, Item::User(t) if t == message))
                .count(),
            1
        );
        let chips: Vec<_> = chat
            .feed(cx)
            .filter_map(|(_, item)| match item {
                Item::Attached(chips) => Some(chips),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(chips.len(), 1);
        assert_eq!(chips[0].name, "File 1 · brief.txt");
        chips[0].saved.clone().unwrap()
    });
    wait_until(&mut f.app, |_| attachment.is_file());
    assert_eq!(
        std::fs::read_to_string(attachment).unwrap(),
        "retry attachment"
    );
    assert_eq!(
        items(&mut f.app)
            .iter()
            .filter(|s| s.as_str() == "You: say delivered")
            .count(),
        1
    );
    assert_eq!(composer(&mut f.app).value(), Some("next phrase"));
    f.host.update(|cx| kernel::chat::close(&f.chat, cx));
}

#[gpui_kit::test]
fn a_client_request_after_the_fixture_host_closes_returns_an_error(cx: &mut TestAppContext) {
    let HostChat {
        mut app,
        host,
        remote,
        _dir,
        ..
    } = HostChat::open(cx);
    let scope = app.update(|_, cx| remote.read(cx).scope().clone());
    assert!(scope.is_connected());
    drop(host);
    let request = app.update(|_, cx| scope.remote_info(cx));
    assert!(app.foreground_executor().block_test(request).is_err());
}

#[gpui_kit::test]
fn delivery_row_omits_control_min_height_when_there_are_no_actions(cx: &mut TestAppContext) {
    let mut f = HostChat::open(cx);
    f.app.input("in flight");
    let _hold = f.hold_request();
    f.app.click("chat.send");
    let i = wait_status(&mut f.app, "Sending…");
    let bubble = f.app.find(("chat.item", i)).unwrap().bounds();
    let status = f.app.find(("chat.delivery", i)).unwrap().bounds();
    let bottom_pad = bubble.bottom() - status.bottom();
    assert!(
        (bottom_pad - ui::space::MD).abs() <= px(1.5),
        "status-only delivery footer omits control min-height padding: {bottom_pad:?} vs {:?}",
        ui::space::MD
    );
    f.host.update(|cx| kernel::chat::close(&f.chat, cx));
}
