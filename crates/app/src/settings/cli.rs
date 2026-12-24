//! The row of `detached-cli`, which puts it on PATH.

use std::path::PathBuf;

use detached_core::error::{Error, Result};
use detached_core::owner;
use gpui_kit::{App, AppContext, Context, Entity, IntoElement, Render, Window};
use kernel::blocking;
use kit::Tone;
use kit::controls::button;
use kit::patterns::setting;

pub(super) struct Cli {
    said: Option<Result<String>>,
    target: Result<PathBuf>,
    busy: bool,
}

pub(super) fn cli(cx: &mut App) -> Entity<Cli> {
    let target =
        app_folder().and_then(|dir| owner::install_path(&dir, &kernel::core(cx).env_now()));
    cx.new(|_| Cli {
        said: None,
        target,
        busy: false,
    })
}

fn app_folder() -> Result<PathBuf> {
    std::env::current_exe()?
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| Error::Other("No app folder.".into()))
}

impl Cli {
    fn install(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.said = None;
        let core = kernel::core(cx).clone();
        let installing = blocking::run(cx, move || owner::install(&app_folder()?, &core.env()));
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let said = installing.await;
            this.update(cx, |this, cx| {
                this.said = Some(said);
                this.busy = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Cli {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let row = setting("settings.cli", "Command line");
        let row = match (&self.said, &self.target) {
            (Some(Ok(text)), _) => row.says(
                "settings.cli.said",
                format!("{text} Run detached-cli --version to verify."),
            ),
            (Some(Err(e)), _) => row.says("settings.cli.said", e.to_string()).tone(Tone::Bad),
            (None, Ok(path)) => row.about(format!(
                "detached-cli, for scripts and agents, goes to {}",
                crate::util::shorten_home(&path.to_string_lossy())
            )),
            (None, Err(e)) => row.about(e.to_string()).tone(Tone::Bad),
        };
        let install = button("settings.cli.install", "Install to PATH")
            .busy(self.busy)
            .disabled(self.target.is_err())
            .on_click(cx.listener(|this, _, _, cx| this.install(cx)));
        row.control(install)
    }
}
