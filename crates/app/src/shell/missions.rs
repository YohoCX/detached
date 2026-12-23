//! The missions in the menu, by what they need.

use detached_core::sessions::{MAIN, Stage, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    WeakEntity, Window, div,
};
use kernel::calls::EditSession;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{On, column, tiny};
use kit::controls::{
    FieldEvent, FieldState, Menu, State, context_menu, field, item, mark, menu, tip,
};
use kit::patterns::list_row;
use kit::tokens::{height, space};

use super::{Shell, data};
use crate::{actions, chat, dock, pages, repos, sessions, util};

const GROUPS: [State; 4] = [State::Waiting, State::Running, State::Ready, State::Quiet];

/// Where a mission's name is edited.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spot {
    Menu,
    Head,
}

pub(super) struct Renaming {
    pub id: String,
    pub spot: Spot,
    name: Entity<FieldState>,
    _sub: Subscription,
}

impl Shell {
    pub(super) fn rename(
        &mut self,
        id: &str,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sessions = Workspace::get(cx).sessions();
        let Some(was) = sessions.iter().find(|s| s.id == id).map(|s| s.name.clone()) else {
            return;
        };
        let name = cx.new(|cx| FieldState::new(window, cx));
        name.update(cx, |field, cx| {
            field.set_value(was, window, cx);
            field.focus(window, cx);
            field.select_all(window, cx);
        });
        let _sub = cx.subscribe_in(&name, window, |this, _, e: &FieldEvent, window, cx| {
            match e {
                FieldEvent::PressEnter { .. } => this.save_name(window, cx),
                FieldEvent::Blur => this.renaming = None,
                _ => return,
            }
            cx.notify();
        });
        self.renaming = Some(Renaming {
            id: id.into(),
            spot,
            name,
            _sub,
        });
        cx.notify();
    }

    fn save_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.renaming.take() else {
            return;
        };
        window.focus(&self.focus, cx);
        let name = edit.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            return;
        }
        let scope = Workspace::get(cx).scope().clone();
        let work = scope.edit_session(cx, EditSession::Rename { id: edit.id, name });
        cx.spawn(async move |_, cx| {
            if let Err(e) = work.await {
                cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
            }
        })
        .detach();
    }

    pub(super) fn name_field(
        &self,
        id: &str,
        spot: Spot,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let edit = self.renaming.as_ref()?;
        (edit.id == id && edit.spot == spot).then(|| {
            div()
                .w_full()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.renaming = None;
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                }))
                .child(field("mission.name", &edit.name, "Name of the mission"))
        })
    }
}

pub(super) fn rename_current(window: &mut Window, cx: &mut App) {
    super::enter_session(window, cx);
    let id = Workspace::get(cx).session_id().to_string();
    if let Some(shell) = super::shell(window, cx) {
        shell.update(cx, |shell, cx| shell.rename(&id, Spot::Head, window, cx));
    }
}

fn state(signal: Tone) -> State {
    match signal {
        Tone::Waits | Tone::Bad => State::Waiting,
        Tone::Runs => State::Running,
        Tone::Good => State::Ready,
        _ => State::Quiet,
    }
}

pub(super) fn mark_of(id: &str, cx: &App) -> State {
    let sets = Workspace::get(cx).sessions();
    state(data::session_signal(cx, sets.iter().find(|set| set.id == id)).signal)
}

pub(super) fn groups(
    shell: &Shell,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let sets: Vec<_> = Workspace::get(cx)
        .sessions()
        .iter()
        .filter(|set| set.visible())
        .cloned()
        .collect();
    // Without a repository they still hold the files left open.
    let checkouts = !Workspace::get(cx).repos().is_empty() || dock::has_files(MAIN, cx);
    let checkouts = checkouts.then_some(None);
    let on_mission = pages::is_open(pages::MISSION, window, cx);
    let picked = on_mission.then(|| Workspace::get(cx).session_id().to_string());
    let mut found: [Vec<AnyElement>; 4] = Default::default();
    for set in sets.iter().map(Some).chain(checkouts) {
        let meta = data::session_signal(cx, set);
        let at = state(meta.signal);
        let row = mission(shell, set, at, meta, picked.as_deref(), cx);
        found[GROUPS.iter().position(|g| *g == at).unwrap_or(3)].push(row);
    }
    let groups = GROUPS.into_iter().zip(found);
    let groups = groups.filter(|(_, rows)| !rows.is_empty());
    column()
        .id("sessions.rows")
        .test_support()
        .role(gpui_kit::Role::List)
        .aria_label("Missions")
        .relative()
        .gap(space::LG)
        .child(kit::basis::anchor("missions"))
        .children(groups.map(|(state, rows)| group(state, rows)))
}

fn group(state: State, rows: Vec<AnyElement>) -> Div {
    column()
        .gap_0()
        .child(
            div()
                .flex_none()
                .h(height::words())
                .mb(space::XS)
                .px(space::SM)
                .child(tiny(state.word()).faint()),
        )
        .children(rows)
}

fn mission(
    shell: &Shell,
    set: Option<&Workset>,
    at: State,
    meta: data::SessionRowMeta,
    picked: Option<&str>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let (id, name) = set.map_or((MAIN, "Main checkouts"), |set| (&set.id, &set.name));
    if let Some(name) = shell.name_field(id, Spot::Menu, cx) {
        return name.into_any_element();
    }
    let since = data::touched(id, cx).map(|at| util::age((util::now() - at / 1000).max(0)));
    let row = list_row(
        SharedString::from(format!("sessions.row.{id}")),
        name.to_string(),
    )
    .on(On::Ground)
    .leading(mark(at))
    .picked(picked == Some(id))
    .unread(matches!(at, State::Waiting | State::Ready));
    let row = match since {
        Some(since) => row.aside(since),
        None => row,
    };
    let tasks = set.and_then(|set| kernel::workset::tasks::progress(cx, &set.id));
    let about = tasks
        .map(|(done, total)| format!("{done} of {total} tasks done"))
        .into_iter()
        .chain(meta.work)
        .chain([meta.repositories])
        .collect::<Vec<_>>()
        .join("\n");
    let open = id.to_string();
    let row = row.on_click(move |_, window, cx| {
        sessions::resume(&open, window, cx);
    });
    let words = SharedString::from(format!("{name}\n{about}"));
    let row = div()
        .id(SharedString::from(format!("sessions.about.{id}")))
        .test_support()
        .aria_label(SharedString::from(about))
        .tooltip(tip(words))
        .child(row);
    let shell = cx.entity().downgrade();
    let about = set.cloned();
    context_menu(
        SharedString::from(format!("sessions.menu.{id}")),
        row,
        move |cx| match &about {
            Some(set) => acts(set, Spot::Menu, shell.clone(), cx),
            None => main_acts(),
        },
    )
    .into_any_element()
}

pub(super) fn main_acts() -> Menu {
    menu()
        .item(item("chat", "New chat").on_click(|window, cx| {
            sessions::select(MAIN, window, cx);
            chat::new_session_chat(cx);
        }))
        .item(item("repo", "New mission here").on_click(|window, cx| {
            sessions::select(MAIN, window, cx);
            chat::new_mission_here(window, cx);
        }))
        .line()
        .item(item("room", "Repositories").on_click(|window, cx| {
            sessions::select(MAIN, window, cx);
            sessions::open_mission(window, cx);
        }))
        .item(item("add-repositories", "Add repositories…").on_click(repos::open_add))
        .item(
            item("adopt", "Make a mission of worktrees…")
                .on_click(|window, cx| actions::dispatch(window, cx, "session.adopt")),
        )
}

/// What is done with a whole mission, for its row and for the `…` of its head.
pub(super) fn acts(set: &Workset, spot: Spot, shell: WeakEntity<Shell>, cx: &App) -> Menu {
    let with = |act: fn(&mut Window, &mut App)| {
        let id = set.id.clone();
        move |window: &mut Window, cx: &mut App| {
            sessions::select(&id, window, cx);
            act(window, cx);
        }
    };
    let rename = set.id.clone();
    let finish = set.id.clone();
    let delete = set.clone();
    let mut acts = menu()
        .item(item("rename", "Rename").on_click(move |window, cx| {
            _ = shell.update(cx, |shell, cx| shell.rename(&rename, spot, window, cx));
        }))
        .item(item("add", "Add a repository…").on_click(with(sessions::provision::add)));
    if set.members.iter().any(|member| member.claims_path()) {
        let set = set.clone();
        acts = acts.item(
            item("worktrees", "Remove worktrees…").on_click(move |_, cx| {
                let scope = Workspace::get(cx).scope().clone();
                sessions::provision::cleanup(scope, set.clone(), cx);
            }),
        );
    }
    if set.members.len() > 1 {
        let without = set.members.iter().fold(menu(), |menu, member| {
            let repo = member.repo.clone();
            let name = Workspace::get(cx).name_of(&repo).to_owned();
            let id = SharedString::from(format!("without-{repo}"));
            let of = set.id.clone();
            let less = move |window: &mut Window, cx: &mut App| {
                sessions::select(&of, window, cx);
                sessions::provision::remove_member(repo.clone(), cx);
            };
            menu.item(item(id, name).on_click(less))
        });
        acts = acts.item(item("without", "Take out a repository").inside(without));
    }
    let broken = |m: &detached_core::sessions::Member| !m.state.usable();
    if set
        .members
        .iter()
        .any(|m| broken(m) || m.stage != Stage::Ready)
    {
        let gone = set.members.iter().filter(|m| broken(m));
        let gone: Vec<_> = gone.map(|m| m.repo.clone()).collect();
        if !gone.is_empty() {
            let id = set.id.clone();
            acts = acts.item(item("drop", "Drop the missing repositories").on_click(
                move |_, cx| {
                    sessions::provision::drop_members_now(id.clone(), gone.clone(), cx);
                },
            ));
        }
        let set = set.clone();
        acts = acts.item(
            item("details", "Worktree details…").on_click(move |window, cx| {
                sessions::provision::recover(set.clone(), window, cx);
            }),
        );
    }
    acts.line()
        .item(item("finish", "Finish…").on_click(move |window, cx| {
            sessions::open_finish(&finish, window, cx);
        }))
        .item(item("archive", "Archive…").on_click(with(sessions::provision::archive)))
        .item(
            item("delete", "Delete…")
                .danger()
                .on_click(move |_, cx| sessions::ask_delete(&delete, cx)),
        )
}
