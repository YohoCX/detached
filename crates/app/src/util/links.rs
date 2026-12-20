//! Single policy-checked entry point for opening external URLs and local file links.

use detached_core::links::{self, LinkKind, LinkTarget};
use detached_core::os;
use gpui_kit::App;
use kernel::activity::{self, Level, Notice};
use kernel::blocking;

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
