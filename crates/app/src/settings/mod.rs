//! The Settings layer: a modal over the window with the pages features register, listed by group.

mod agents;
mod api;
mod cli;
mod env;
mod remote;
mod sharing;
mod skills;
mod updates;
mod worktrees;

use std::collections::HashMap;

use kernel::calls::ScopeId;
use kernel::workspace::Workspace;

pub use api::*;
pub use remote::open_network_check as open_remote_network_check;

use gpui_kit::base::{POPUP_PRIORITY, TestSupportExt};
use gpui_kit::{
    AnyView, App, AppContext, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    FontWeight, Global, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Pixels,
    Point, Render, Role, ScrollHandle, StatefulInteractiveElement, Styled, Subscription, Window,
    WindowId, anchored, deferred, div, point, prelude::FluentBuilder, px,
};

use crate::actions::Registration;
use crate::ui::{self, Edge, Icon, page, radius, text, theme};
use crate::{keymap, shell};

#[derive(Clone)]
struct Page {
    id: &'static str,
    title: &'static str,
    group: Group,
    view: View,
}

/// The pages in the order they were registered.
#[derive(Default)]
struct Pages(Vec<Page>);

impl Global for Pages {}

/// Asks for the layer at a page, opening it if needed.
struct Open(&'static str, Option<WindowId>, Option<sharing::ItemFocus>);

struct Close(Option<WindowId>);

struct Opener;

impl EventEmitter<Open> for Opener {}

impl EventEmitter<Close> for Opener {}

struct GlobalOpener(Entity<Opener>);

impl Global for GlobalOpener {}

pub fn register(cx: &mut App) -> Vec<Registration> {
    let opener = cx.new(|_| Opener);
    cx.set_global(GlobalOpener(opener));
    shell::overlay(cx, layer);
    register_page(
        cx,
        "appearance",
        "Appearance",
        Group::App,
        ui::appearance::page,
    );
    register_page(cx, "keymap", "Keymap", Group::App, keymap::page);
    register_page(cx, "updates", "Updates", Group::App, updates::page);
    register_page(cx, "agents", "Agents", Group::App, agents::page);
    register_page(cx, "remote", "Remote", Group::App, remote::page);
    register_page(cx, "cli", "Command line", Group::App, cli::page);
    register_page(cx, "env", "Env profiles", Group::App, env::page);
    register_page(cx, "sharing", "Sharing", Group::Repo, sharing::page);
    register_page(cx, "skills", "Skills", Group::Repo, skills::page);
    register_page(cx, "worktrees", "Worktrees", Group::Repo, worktrees::page);
    ui::appearance::register(cx)
}

/// Holds the dialog while it is open; it takes no room.
fn layer(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let id = window.window_handle().window_id();
        let opener = cx.global::<GlobalOpener>().0.clone();
        let _open = cx.subscribe_in(
            &opener,
            window,
            move |host: &mut Host, _, e: &Open, window, cx| {
                if e.1.is_some_and(|target| target != id) {
                    return;
                }
                if let Some((dialog, _)) = &host.dialog {
                    return dialog.update(cx, |d, cx| {
                        d.show(e.0, cx);
                        if let Some(entry) = e.2.clone() {
                            d.focus_sharing(entry, cx);
                        }
                    });
                }
                let key = (
                    Workspace::get(cx).scope().id().clone(),
                    crate::dock::bound_repo(cx),
                );
                let drafts = host.drafts.remove(&key).unwrap_or_default();
                let dialog = cx.new(|cx| Dialog::new(e.0, key, drafts, window, cx));
                if let Some(entry) = e.2.clone() {
                    dialog.update(cx, |d, cx| d.focus_sharing(entry, cx));
                }
                let closed = cx.subscribe(&dialog, |host: &mut Host, _, _: &DismissEvent, cx| {
                    host.close(cx);
                });
                host.dialog = Some((dialog, closed));
                cx.notify();
            },
        );
        let _close = cx.subscribe(&opener, move |host: &mut Host, _, e: &Close, cx| {
            if e.0.is_none_or(|target| target == id) {
                host.close(cx);
            }
        });
        Host {
            dialog: None,
            drafts: HashMap::new(),
            _open,
            _close,
        }
    })
    .into()
}

type DraftContext = (ScopeId, Option<String>);
type Drafts = HashMap<&'static str, AnyView>;

struct Host {
    drafts: HashMap<DraftContext, Drafts>,
    dialog: Option<(Entity<Dialog>, Subscription)>,
    _open: Subscription,
    _close: Subscription,
}

impl Host {
    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some((dialog, _)) = self.dialog.take() {
            let dialog = dialog.read(cx);
            let drafts = dialog
                .pages
                .iter()
                .filter(|(p, _)| {
                    matches!(
                        p.id,
                        "accounts" | "git" | "chat" | "agents" | "env" | "files" | "sharing"
                    )
                })
                .map(|(p, view)| (p.id, view.clone()))
                .collect();
            self.drafts.insert(dialog.context.clone(), drafts);
            cx.notify();
        }
    }
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .children(self.dialog.as_ref().map(|d| d.0.clone()))
    }
}

struct Dialog {
    context: DraftContext,
    focus: FocusHandle,
    scroll: ScrollHandle,
    offsets: HashMap<&'static str, Point<Pixels>>,
    page: &'static str,
    /// By group, each page's view made when the dialog opened.
    pages: Vec<(Page, AnyView)>,
}

impl EventEmitter<DismissEvent> for Dialog {}

impl Dialog {
    fn new(
        id: &'static str,
        context: DraftContext,
        mut drafts: Drafts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut pages = cx.default_global::<Pages>().0.clone();
        pages.sort_by_key(|p| p.group);
        let pages: Vec<_> = pages
            .into_iter()
            .map(|p| {
                let view = drafts.remove(p.id).unwrap_or_else(|| (p.view)(window, cx));
                (p, view)
            })
            .collect();
        let known = pages.iter().find(|p| p.0.id == id);
        Dialog {
            context,
            focus,
            scroll: ScrollHandle::new(),
            offsets: HashMap::new(),
            page: known.or(pages.first()).map_or(id, |p| p.0.id),
            pages,
        }
    }

    fn show(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if id != self.page && self.pages.iter().any(|p| p.0.id == id) {
            self.offsets.insert(self.page, self.scroll.offset());
            self.page = id;
            self.scroll
                .set_offset(self.offsets.get(id).copied().unwrap_or_default());
            cx.notify();
        }
    }

    fn focus_sharing(&mut self, entry: sharing::ItemFocus, cx: &mut Context<Self>) {
        if let Some((_, view)) = self.pages.iter().find(|p| p.0.id == "sharing")
            && let Ok(page) = view.clone().downcast::<sharing::Page>()
        {
            self.scroll.set_offset(point(px(0.), px(0.)));
            page.update(cx, |p, cx| p.focus_item(entry, cx));
        }
    }

    fn nav(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let mut nav = div()
            .id("settings.nav")
            .overflow_y_scroll()
            .size_full()
            .flex()
            .flex_col()
            .gap(ui::space::XXS)
            .py(ui::space::XL)
            .px(ui::space::MD)
            .child(
                div()
                    .px(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(text::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Settings"),
            );
        let mut group = None;
        for (p, _) in &self.pages {
            if group != Some(p.group) {
                let title = p.group.title();
                let id = ("settings.group", p.group as usize);
                let top = if group.is_some() {
                    ui::space::XL
                } else {
                    ui::space::XS
                };
                group = Some(p.group);
                nav = nav.child(
                    page::heading(title, cx)
                        .id(id)
                        .test_support()
                        .aria_label(title)
                        .pt(top)
                        .pb(ui::space::XS)
                        .px(ui::space::MD),
                );
            }
            let (id, title, on) = (p.id, p.title, self.page == p.id);
            nav = nav.child(
                ui::row(format!("settings.nav.{id}"), on, cx)
                    .test_support()
                    .flex_none()
                    .h(ui::theme::control::height())
                    .role(Role::Tab)
                    .aria_label(title)
                    .aria_selected(on)
                    .when(on, |r| r.font_weight(FontWeight::SEMIBOLD))
                    .on_click(cx.listener(move |this, _, _, cx| this.show(id, cx)))
                    .child(title),
            );
        }
        ui::pane("settings.nav", Edge::Right, 200., 160., 320.)
            .bg(t.header_bg)
            .border_r_1()
            .border_color(t.line)
            .child(nav)
    }
}

fn dismiss(cx: &Context<Dialog>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<> {
    let this = cx.weak_entity();
    move |_, _, cx| {
        this.update(cx, |_, cx| cx.emit(DismissEvent)).ok();
    }
}

impl Render for Dialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let vp = window.viewport_size();
        let w = px(980.).min(vp.width * 0.92);
        let shown = self.pages.iter().find(|p| p.0.id == self.page);
        let page = div()
            .id("settings.body")
            .test_support()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .size_full()
            .pt(ui::space::XXL)
            .pr(ui::space::PAGE + ui::space::XXL)
            .pb(ui::space::PAGE + ui::space::MD)
            .pl(ui::space::PAGE)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .max_w(px(660.))
                    .children(shown.map(|p| p.1.clone())),
            );
        let close = ui::titled(ui::icon_button("settings.close", Icon::Close, cx), "Close")
            .test_support()
            .absolute()
            .top(px(14.))
            .right(px(14.))
            .on_click(dismiss(cx));
        let content = div().relative().flex_1().min_w_0().child(page).child(close);
        let scrim = div()
            .id("settings.scrim")
            .test_support()
            .absolute()
            .size_full()
            .occlude()
            .bg(t.scrim)
            .on_click(dismiss(cx));
        let dialog = ui::glass(div(), cx)
            .id("settings")
            .test_support()
            .track_focus(&self.focus)
            .role(Role::Dialog)
            .aria_label("Settings")
            .absolute()
            .top(vp.height * 0.08)
            .left((vp.width - w) / 2.)
            .w(w)
            .h(vp.height * 0.84)
            .bg(t.panel_bg)
            .flex()
            .overflow_hidden()
            .rounded(radius::DIALOG)
            .occlude()
            .on_key_down(cx.listener(|_, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" {
                    cx.emit(DismissEvent);
                }
            }))
            .child(self.nav(cx))
            .child(content);
        let all = div().w(vp.width).h(vp.height).child(scrim).child(dialog);
        // After the top bar's popups at their priority; its own selects nest, so they draw over it.
        deferred(anchored().position(point(px(0.), px(0.))).child(all))
            .with_priority(POPUP_PRIORITY)
    }
}
