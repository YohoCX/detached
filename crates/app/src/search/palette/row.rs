//! How each kind of row reads.

use std::path::{Component, Path, PathBuf};

use gpui_kit::{App, Context, IntoElement, Pixels, Point, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::Icon;
use kit::controls::{State, dot, icon_button, mark};
use kit::patterns::{Found, found, found_group};

use super::history::ChatKey;
use super::items::{chat_role, history_session, session_name};
use super::{Item, Mode, Palette, Row, at_rev, close};
use crate::chat::{self, SessionChat};
use crate::keymap;

/// How a mission is, by its chats.
fn mission_state(id: &str, cx: &App) -> State {
    let chats = chat::chats_of(Workspace::get(cx).scope().id(), id, cx);
    let any = |state| chats.iter().any(|c| c.state(cx) == state);
    if any(chat::State::Waiting) {
        State::Waiting
    } else if any(chat::State::Working) {
        State::Running
    } else {
        State::Quiet
    }
}

fn icon(item: &Item) -> Option<Icon> {
    Some(match item {
        Item::File(_) | Item::Tab(..) => Icon::File,
        Item::Branch { .. } => Icon::Branch,
        Item::Mr { .. } => Icon::Mr,
        Item::Checkout { .. } => Icon::Tree,
        Item::Session(..) => Icon::Home,
        Item::Archived(..) => Icon::Archive,
        Item::Chat(..) => Icon::Chat,
        Item::NewSession { .. } => Icon::Plus,
        Item::ExternalDoc(_) => Icon::Book,
        Item::ExternalDocError(_) => Icon::Warning,
        Item::Recent(tab) => match tab.doc {
            Doc::Chat { .. } => Icon::Chat,
            Doc::Terminal { .. } => Icon::Terminal,
            _ => Icon::File,
        },
        Item::DockApp { icon, .. } => *icon,
        Item::Action(..) | Item::Command(..) | Item::Waiting(..) | Item::Group(_) => return None,
    })
}

/// The repository's name when there is another it could be.
fn of_repo(repo: &str, cx: &App) -> String {
    let w = Workspace::get(cx);
    match w.session_repos().len() {
        0 | 1 => String::new(),
        _ => w.name_of(repo).to_owned(),
    }
}

impl Palette {
    /// Whose it is, or what else tells it from others of its name.
    fn aside(&self, item: &Item, cx: &App) -> String {
        let w = Workspace::get(cx);
        match item {
            Item::File(l) => match &l.rev {
                Some(rev) => at_rev(w.name_of(&l.repo), Some(rev)),
                None => of_repo(&l.repo, cx),
            },
            Item::Branch { repo, .. } | Item::Mr { repo, .. } => of_repo(repo, cx),
            Item::Chat(_, _, chat) if history_session(cx).is_some() => match chat_role(chat) {
                "Earlier chat" => String::new(),
                role => role.into(),
            },
            Item::Chat(_, owner, _) => owner.clone(),
            Item::Recent(tab) => session_name(&tab.session, w).into(),
            Item::ExternalDoc(hit) => hit.collection.clone().unwrap_or_default(),
            _ => String::new(),
        }
    }

    fn chord(&self, item: &Item, number: usize, cx: &App) -> String {
        let action = match item {
            Item::Action(a, _) => Some(a.id),
            Item::DockApp { action, .. } => *action,
            _ => None,
        };
        if let Some(id) = action {
            return keymap::chord_for_context(id, self.from_terminal, cx);
        }
        let jumps = number < 9
            && self.mode == Some(Mode::Session)
            && history_session(cx).is_none()
            && self.input.read(cx).value().trim().is_empty();
        match jumps {
            true if cx.platform_info().is_mac() => format!("⌘{}", number + 1),
            true => format!("Ctrl+{}", number + 1),
            false => String::new(),
        }
    }

    pub(super) fn chat_menu(
        &mut self,
        chat: &SessionChat,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.in_chat_history(cx) {
            return self.open_history_actions(ChatKey::new(chat, cx), window, cx);
        }
        self.return_focus = None;
        close(cx);
        chat.menu(cx).show(at, window, cx);
    }

    /// What stands before the name and what can be done beside it.
    fn dressed(&self, row: Found, i: usize, item: &Item, cx: &mut Context<Self>) -> Found {
        let row = match item {
            Item::Session(id, _) if id != detached_core::sessions::MAIN => {
                row.lead(mark(mission_state(id, cx)))
            }
            Item::Waiting(_, entry) => {
                let (_, _, signal) = crate::waiting::label(entry, cx);
                row.lead(dot(tone(signal), "Needs you"))
            }
            _ => match icon(item) {
                Some(icon) => row.lead(icon),
                None => row,
            },
        };
        match item {
            Item::Checkout { name, path } => {
                let local = Workspace::get(cx).scope().id().is_local();
                let home = local.then(std::env::home_dir).flatten();
                row.place(checkout_detail(name, path, home.as_deref()), &[])
                    .tip(path.clone())
            }
            Item::ExternalDocError(why) => row.tip(why.clone()),
            Item::ExternalDoc(hit) => {
                let hit = hit.clone();
                let attach = icon_button(
                    ("palette.doc.attach", i),
                    Icon::Chat,
                    "Attach to chat (Alt+Enter)",
                );
                row.act(attach.on_click(cx.listener(move |this, _, window, cx| {
                    this.attach_doc(hit.clone(), window, cx);
                })))
            }
            Item::Chat(title, _, chat) => {
                let menu = chat.clone();
                let row = row.tip(title.clone()).on_menu(cx.listener(
                    move |this, e: &gpui_kit::ClickEvent, window, cx| {
                        this.chat_menu(&menu, e.position(), window, cx);
                    },
                ));
                if !self.in_chat_history(cx) {
                    return row;
                }
                let key = ChatKey::new(chat, cx);
                let more = icon_button(
                    ("palette.chat.actions", i),
                    Icon::More,
                    format!("Actions for {} (Shift+F10)", first_line(title)),
                );
                row.act(more.on_click(cx.listener(move |this, _, window, cx| {
                    this.open_history_actions(key.clone(), window, cx);
                })))
            }
            _ => row,
        }
    }

    /// `number` is its place among the rows that can be picked, or among the names.
    pub(super) fn row(
        &self,
        i: usize,
        number: usize,
        row: &Row,
        cx: &mut Context<Self>,
    ) -> gpui_kit::AnyElement {
        let item = &row.item;
        if let Item::Group(name) = item {
            return found_group(("palette.group", number), name.clone(), None).into_any_element();
        }
        let id = match item.selectable() {
            true => ("palette.row", number),
            false => ("palette.fault", number),
        };
        let off = match item {
            Item::Action(_, off) => *off,
            _ => None,
        };
        let line = match item {
            Item::File(l) => {
                let [(name, typed), (dir, dir_typed)] = split(&l.path, &row.indices);
                found(id, name.to_owned(), &typed)
                    .place(dir.trim_end_matches('/').to_owned(), &dir_typed)
                    .says(l.path.clone())
            }
            _ => found(id, first_line(item.text()).to_owned(), &row.indices),
        };
        let line = line
            .aside(self.aside(item, cx))
            .keys(self.chord(item, number, cx))
            .off(off);
        let line = self.dressed(line, number, item, cx);
        if !item.selectable() {
            return line.into_any_element();
        }
        let picked = item.clone();
        line.lit(i == self.sel)
            .on_point(cx.listener(move |this, at: &Point<Pixels>, _, cx| {
                // Rows that scroll under a resting pointer are not chosen.
                if this.mouse.replace(*at) != Some(*at) && this.sel != i {
                    this.sel = i;
                    this.history_selection = None;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.choose_item(picked.clone(), window, cx);
            }))
            .into_any_element()
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn tone(signal: ui::Signal) -> Tone {
    match signal {
        ui::Signal::Fail => Tone::Bad,
        ui::Signal::Ready => Tone::Good,
        ui::Signal::Wait => Tone::Waits,
        ui::Signal::Pulse => Tone::Runs,
        ui::Signal::Neutral => Tone::Dim,
    }
}

/// Shortens a checkout path for the picker row, dropping a trailing copy of `name`.
pub(super) fn checkout_detail(name: &str, path: &str, home: Option<&Path>) -> String {
    let unix = std::path::MAIN_SEPARATOR == '/';
    let win = unix && path.contains('\\');
    let to_path = |s: &str| {
        if unix && s.contains('\\') {
            PathBuf::from(s.replace('\\', "/"))
        } else {
            PathBuf::from(s)
        }
    };
    let mut base = to_path(path);
    let name_path = to_path(name);
    let count = name_path.components().count();
    if count > 0
        && name_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        && base.ends_with(&name_path)
    {
        let mut popped = base.clone();
        if (0..count).all(|_| popped.pop()) && !popped.as_os_str().is_empty() {
            base = popped;
        }
    }
    let mut display = base.to_string_lossy().into_owned();
    if win {
        display = display.replace('/', "\\");
        if matches!(display.as_bytes(), [d, b':'] if d.is_ascii_alphabetic()) {
            display.push('\\');
        }
    }
    crate::util::shorten_path(&display, home)
}

/// The name after the last `/` and the folder up to it, each with its share of the char `indices`.
pub(super) fn split<'a>(path: &'a str, indices: &[usize]) -> [(&'a str, Vec<usize>); 2] {
    let at = path.rfind('/').map_or(0, |b| b + 1);
    let k = path[..at].chars().count();
    let name = indices.iter().filter(|&&i| i >= k).map(|i| i - k).collect();
    let dir = indices.iter().copied().filter(|&i| i < k).collect();
    [(&path[at..], name), (&path[..at], dir)]
}
