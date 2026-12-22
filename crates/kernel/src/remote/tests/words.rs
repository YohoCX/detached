use std::future::ready;

use detached_core::remote::{InviteStatus, fingerprint_for, shared_words};
use futures::SinkExt;

use super::*;
use crate::calls::encode;
use crate::remote::HostInfo;

fn paired(host: &TestAppContext, endpoint: &str) -> bool {
    host.read(|cx| devices::snapshot(cx).unwrap().paired.contains_key(endpoint))
}

fn home(cx: &mut TestAppContext) {
    let info = |_: &gpui::App| HostInfo {
        endpoint_id: Some("home".into()),
        ..HostInfo::default()
    };
    cx.update(|cx| crate::remote::serve_info(info, cx));
    manage(cx, Command::SetEnabled(true)).unwrap();
}

fn approve(host: &TestAppContext, knock: &devices::Knock) -> Result<devices::Reply> {
    let knock = knock.id.clone();
    manage(host, Command::Approve { knock })
}

#[gpui::test]
fn access_that_is_off_is_said_and_one_yes_lets_the_code_be_made(cx: &mut TestAppContext) {
    let _host = crate::boot(cx);
    let open = device_pipe(cx, "laptop");
    let Err(off) = manage(cx, Command::Invite) else {
        panic!("a code was made with access off");
    };
    assert_eq!(off.to_string(), "Remote access is off");
    let Err(off) = join(cx, &open, "code".into()) else {
        panic!("a device got in with access off");
    };
    assert_eq!(off.to_string(), "Remote access is off");
    manage(cx, Command::SetEnabled(true)).unwrap();
    assert!(join(cx, &open, invite(cx)).is_ok());
}

#[gpui::test]
fn a_device_is_in_once_both_sides_read_the_same_words(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host = crate::boot(&mut host);
    let _client = crate::boot(cx);
    let (first, second) = (device_pipe(&host, "first"), device_pipe(&host, "second"));
    home(&mut host);
    let foreground = cx.foreground_executor().clone();

    let pairing = join(cx, &first, invite(&host)).unwrap();
    assert_eq!(pairing.knock.words(), shared_words("home", "first"));
    approve(&host, &pairing.knock).unwrap();
    assert!(!paired(&host, "first"), "the device has not answered yet");
    foreground.block_test(pairing.wait(ready(true))).unwrap();
    assert!(paired(&host, "first"));

    let pairing = join(cx, &second, invite(&host)).unwrap();
    let knock = pairing.knock.clone();
    let waits = cx.spawn(async move |_| pairing.wait(ready(true)).await);
    cx.run_until_parked();
    assert!(!paired(&host, "second"), "the host has not answered yet");
    approve(&host, &knock).unwrap();
    foreground.block_test(waits).unwrap();
    assert!(paired(&host, "second"));
}

#[gpui::test]
fn words_that_differ_connect_nothing_and_end_the_code(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host = crate::boot(&mut host);
    let _client = crate::boot(cx);
    let open = device_pipe(&host, "laptop");
    home(&mut host);
    let foreground = cx.foreground_executor().clone();

    let code = invite(&host);
    let pairing = join(cx, &open, code.clone()).unwrap();
    let knock = pairing.knock.clone();
    approve(&host, &knock).unwrap();
    let told = foreground.block_test(pairing.wait(ready(false)));
    assert_eq!(told.unwrap_err().to_string(), devices::DIFFER);
    assert!(!paired(&host, "laptop"));
    assert!(approve(&host, &knock).is_err());
    let status = host.read(|cx| devices::invite_status(cx, &code)).unwrap();
    assert_eq!(status, InviteStatus::Refused(devices::DIFFER.into()));
    assert!(join(cx, &open, code).is_err(), "the code is spent");

    let pairing = join(cx, &open, invite(&host)).unwrap();
    let knock = pairing.knock.id.clone();
    manage(&host, Command::Deny { knock }).unwrap();
    let told = foreground.block_test(pairing.wait(ready(true)));
    assert_eq!(told.unwrap_err().to_string(), "Pairing denied");
    assert!(!paired(&host, "laptop"));
}

/// What 0.10 sends and answers, without a word on comparing.
#[gpui::test]
fn a_device_or_a_host_of_0_10_still_pairs_by_its_own_words(cx: &mut TestAppContext) {
    let mut host = cx.new_app();
    let _host = crate::boot(&mut host);
    let _client = crate::boot(cx);
    let open = device_pipe(&host, "laptop");
    home(&mut host);
    let foreground = cx.foreground_executor().clone();

    let mut pipe = foreground.block_test(open()).unwrap();
    let old = serde_json::json!({"knock": {
        "version": Version::current(), "code": invite(&host), "name": "Laptop",
    }});
    let knock = foreground.block_test(async {
        pipe.tx.send(encode(&old).unwrap()).await.unwrap();
        let knock: std::result::Result<devices::Knock, String> = pipe.recv().await.unwrap();
        knock.unwrap()
    });
    assert_eq!(knock.words(), fingerprint_for("laptop"));
    approve(&host, &knock).unwrap();
    assert!(paired(&host, "laptop"));
    let done: std::result::Result<(), String> = foreground.block_test(pipe.recv()).unwrap();
    done.unwrap();

    let (ours, mut theirs) = Pipe::pair();
    let old = serde_json::json!({"Ok": {
        "id": "1", "endpoint": "laptop", "name": "Laptop",
        "expires_at": {"secs_since_epoch": 0, "nanos_since_epoch": 0},
    }});
    let server = cx.spawn(async move |_| {
        let _: serde_json::Value = theirs.recv().await.unwrap();
        theirs.tx.send(encode(&old).unwrap()).await.unwrap();
        theirs.send(&Ok::<(), String>(())).await.unwrap();
        theirs
    });
    let task = cx.update(|cx| {
        cx.spawn(async move |cx| {
            let pairing = knock_(ours, cx).await?;
            assert!(!pairing.knock.host.is_some());
            pairing.wait(std::future::pending()).await
        })
    });
    foreground.block_test(task).unwrap();
    drop(foreground.block_test(server));
}

async fn knock_(pipe: Pipe, cx: &gpui::AsyncApp) -> Result<Pairing> {
    super::knock(pipe, "code".into(), "Laptop".into(), cx).await
}
