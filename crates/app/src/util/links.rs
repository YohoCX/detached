//! Single policy-checked entry point for opening external URLs and local file links.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use detached_core::error::Result;
use detached_core::links::{self, LinkKind, LinkTarget};
use detached_core::os;
use detached_core::owner::DisplayEnv;
use gpui_kit::{App, Global, Task};
use kernel::activity::{self, Level, Notice};
use kernel::blocking;
use kernel::calls::Machine;

/// Opens a hyperlink after checking the link safety policy; refused links explain why in a notice.
pub fn open_link(url: &str, cx: &mut App) {
    open_link_as(url, LinkKind::Hyperlink, cx);
}

/// Opens a link of `kind` after checking the policy; file checks and launches run off the UI thread.
pub fn open_link_as(url: &str, kind: LinkKind, cx: &mut App) {
    let home = (url.starts_with("~/") || (cfg!(windows) && url.starts_with(r"~\")))
        .then(os::home_dir)
        .flatten();
    match links::policy(url, home.as_deref()) {
        Ok(LinkTarget::Address(address)) => cx.open_url(&address),
        Ok(LinkTarget::File(path)) => {
            let job = outside(
                path,
                move |path, on| links::open_file_as(path, kind, on),
                cx,
            );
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

type Runner = Arc<dyn Fn(&Path) -> Result<()> + Send + Sync>;

struct RevealRunner(Runner);

impl Global for RevealRunner {}

/// Test hook that gets every file `outside` would give to another program.
pub fn set_reveal_runner(
    runner: impl Fn(&Path) -> Result<()> + Send + Sync + 'static,
    cx: &mut App,
) {
    cx.set_global(RevealRunner(Arc::new(runner)));
}

/// Gives the file at `path` to another program with `open`, which gets the display the app shows
/// on, off the UI thread.
pub(crate) fn outside(
    path: PathBuf,
    open: impl FnOnce(&Path, Option<&DisplayEnv>) -> Result<()> + Send + 'static,
    cx: &App,
) -> Task<Result<()>> {
    let runner = cx.try_global::<RevealRunner>().map(|r| r.0.clone());
    let core = kernel::core(cx).clone();
    blocking::run(cx, move || match runner {
        Some(run) => run(&path),
        None => open(&path, core.display().as_ref()),
    })
}

/// The OS-specific label for `file.reveal`.
pub const REVEAL_LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Show in Folder"
};

/// Shows the file at `path` in the file manager.
pub(crate) fn reveal(path: PathBuf, cx: &mut App) {
    notice_failure(outside(path, os::reveal_path, cx), cx);
}

/// Opens `folder` in the file manager.
pub(crate) fn open_folder(folder: PathBuf, cx: &mut App) {
    notice_failure(outside(folder, os::open_path, cx), cx);
}

pub(crate) fn notice_failure<T: 'static>(done: Task<Result<T>>, cx: &mut App) {
    kernel::spawn(cx, async move |cx| {
        if let Err(e) = done.await {
            cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
        }
    })
    .detach();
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
