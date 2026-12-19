//! The Command line page: `detached-cli` and its Install to PATH.

use detached_core::error::{Error, Result};
use detached_core::{os, owner};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, ClickEvent, Context, IntoElement, ParentElement, Render, Role,
    StatefulInteractiveElement, Styled, Window, prelude::FluentBuilder,
};
use kernel::blocking;
use std::path::PathBuf;

use ui::key_hints::HintClick;
use ui::page::{card, item, labeled, layout};
use ui::{self, text, theme};

pub fn page(_: &mut Window, cx: &mut App) -> AnyView {
    let target =
        app_folder().and_then(|dir| owner::install_path(&dir, &kernel::core(cx).env_now()));
    let device = os::host_name().map_or_else(
        || "this computer".into(),
        |name| format!("this computer ({name})"),
    );
    cx.new(|_| Page {
        said: None,
        target,
        device,
        busy: false,
    })
    .into()
}

fn app_folder() -> Result<PathBuf> {
    std::env::current_exe()?
        .parent()
        .map(PathBuf::from)
        .ok_or_else(|| Error::Other("No app folder.".into()))
}

struct Page {
    said: Option<Result<String>>,
    target: Result<PathBuf>,
    device: String,
    busy: bool,
}

impl Page {
    fn install(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.target.is_err() {
            return;
        }
        self.busy = true;
        self.said = None;
        let core = kernel::core(cx).clone();
        let installing = blocking::run(cx, move || owner::install(&app_folder()?, &core.env()));
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let said = installing.await;
            let _ = this.update(cx, |this, cx| {
                this.said = Some(said);
                this.busy = false;
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let said = self.said.as_ref().map(|r| match r {
            Ok(text) => (
                format!("{text} Run detached-cli --version to verify."),
                false,
            ),
            Err(e) => (e.to_string(), true),
        });
        let detail = match &self.target {
            Ok(path) => format!("Target on {}: {}", self.device, path.display()),
            Err(error) => format!("Target on {}: {error}", self.device),
        };
        let label = if self.busy {
            "Installing…"
        } else {
            "Install to PATH"
        };
        let enabled = !self.busy && self.target.is_ok();
        let install_btn = ui::primary_button("settings.cli.install", label, cx)
            .justify_center()
            .min_w(ui::theme::settings::cli_install_min())
            .role(Role::Button)
            .aria_label(label)
            .map(|b| match enabled {
                true => {
                    b.on_hint_click(cx.listener(|this, _: &ClickEvent, _, cx| this.install(cx)))
                }
                false => b.opacity(0.5),
            });
        let install = item("detached-cli", Some(detail.into()), cx)
            .child(ui::disabled(install_btn, !enabled).test_support());
        let said = said.map(|(text, error)| {
            let t = theme(cx);
            item(
                labeled("settings.cli.said", text)
                    .text_size(text::small())
                    .text_color(if error { t.error } else { t.muted }),
                None,
                cx,
            )
        });
        let about = "A command for scripts and agents in Detached's terminal tabs.";
        layout("settings.cli", "Command line", about, None, cx).child(card(
            None,
            None,
            std::iter::once(install).chain(said),
            cx,
        ))
    }
}
