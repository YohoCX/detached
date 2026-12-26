//! Single policy-checked entry point for opening external URLs and local file links.

use std::rc::Rc;

use detached_core::links::{self, LinkKind, LinkTarget};
use detached_core::os;
use gpui_kit::{App, Global};
use kernel::activity::{self, Level, Notice};
use kernel::blocking;
use kernel::calls::Machine;

/// Opens a hyperlink after checking the link safety policy; refused links explain why in a notice.
pub fn open_link(url: &str, cx: &mut App) {
    open_link_as(url, LinkKind::Hyperlink, cx);
}

/// Opens a link of `kind` after checking the policy; file checks and launches run off the UI thread.
pub fn open_link_as(url: &str, kind: LinkKind, cx: &mut App) {
    let home = url.starts_with("~/").then(os::home_dir).flatten();
    match links::policy(url, home.as_deref()) {
        Ok(LinkTarget::Address(address)) => cx.open_url(&address),
        Ok(LinkTarget::File(path)) => {
            let job = blocking::run(cx, move || links::open_file_as(&path, kind));
            kernel::spawn(cx, async move |cx| {
                if let Err(err) = job.await {
                    cx.update(|cx| refuse_notice(err.to_string(), cx));
                }
            })
            .detach();
        }
        Err(refusal) => refuse_notice(refusal.reason(), cx),
    }
}

type Forwarder = Rc<dyn Fn(&str, &str, &mut App) -> bool>;

struct Forwarded(Forwarder);

impl Global for Forwarded {}

/// `open` gets a host and an address, and answers whether it is the host's own.
pub fn register_forwarded(cx: &mut App, open: impl Fn(&str, &str, &mut App) -> bool + 'static) {
    cx.set_global(Forwarded(Rc::new(open)));
}

/// Opens an address met on `machine`, whose `localhost` goes through a forward.
pub fn open_link_of(machine: &Machine, url: &str, cx: &mut App) {
    let forwarded = cx.try_global::<Forwarded>().map(|f| f.0.clone());
    if let Machine::Host(host) = machine
        && forwarded.is_some_and(|open| open(host, url, cx))
    {
        return;
    }
    open_link(url, cx);
}

fn refuse_notice(reason: String, cx: &mut App) {
    activity::notify(
        Notice {
            level: Level::Warn,
            title: "Link not opened".into(),
            body: Some(reason),
            ..Notice::default()
        },
        cx,
    );
}
