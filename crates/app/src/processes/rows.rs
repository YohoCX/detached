//! The rows of the processes, their menus, and what stands under the open one.

use detached_core::host::Op;
use detached_core::processes::{Agents, Definition, gate};
use detached_core::secrets::Profiles;
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::proc::{self as procs, Proc, State};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, code, column, raised, row, small, tiny};
use kit::controls::{Menu, button, dot, item, menu, menu_button, segmented, tip};
use kit::patterns::list_row;
use kit::tokens::{ICON_SMALL, space, width};

use super::{Processes, Row, tracked};
use crate::repos::RepoScope;

fn repo_place(repo: &RepoInfo, cx: &App) -> Option<String> {
    let branch = Repo::get(cx, &repo.path)
        .and_then(Repo::status)
        .and_then(|s| s.branch.clone());
    match (branch, repo.read_only) {
        (Some(b), true) => Some(format!("{b} · Read only")),
        (None, true) => Some("Read only".into()),
        (b, false) => b,
    }
}

fn proc_failed(p: &Proc) -> bool {
    matches!(p.state, State::Failed(_)) || matches!(p.state, State::Exited(Some(c)) if c != 0)
}

fn row_dot(run: Option<&Proc>) -> Option<(Tone, &'static str)> {
    let p = run?;
    if p.running() {
        Some((Tone::Runs, "Running"))
    } else if proc_failed(p) {
        Some((Tone::Bad, "Failed"))
    } else {
        None
    }
}

fn row_state(p: &Proc) -> String {
    match &p.state {
        State::Stopped | State::Exited(None) => "Stopped".into(),
        State::Starting => "Starting".into(),
        State::Running if p.ready => "Running · ready".into(),
        State::Running => "Running".into(),
        State::Exited(Some(0)) => "Exited with 0".into(),
        State::Exited(Some(c)) => format!("Exited with {c}"),
        State::Failed(_) => "Failed".into(),
    }
}

/// Why it is not running, where its state alone does not say it.
fn why(p: &Proc) -> Option<String> {
    match &p.state {
        State::Failed(e) => Some(format!("Failed: {e}")),
        State::Exited(None) => Some("Stopped by a signal".into()),
        _ => None,
    }
}

/// What letting agents start a process means.
fn warning(e: &Row, profiles: &Profiles) -> String {
    let Ok(def) = &e.def else {
        return String::new();
    };
    let with = match &def.profile {
        Some(p) => format!(
            "with the env profile {p}: {}",
            profiles
                .get(p)
                .map_or("no variables".into(), |v| v.join(", "))
        ),
        None => "with no env profile".into(),
    };
    format!(
        "Start access lets agents run code as you: `{}` runs repo files an agent can edit, \
            outside its sandbox, {with}. Each start by an agent shows in its chat and in Events.",
        def.command
    )
}

impl Processes {
    pub(super) fn repo_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.fixed.is_some() {
            return None;
        }
        let workspace = Workspace::get(cx);
        if workspace.session_repos().len() < 2 {
            return None;
        }
        let label: SharedString = self
            .repo
            .as_deref()
            .map(|p| workspace.name_of(p).to_owned())
            .unwrap_or_else(|| "Repository".to_owned())
            .into();
        let (current, entity) = (self.repo.clone(), cx.entity());
        Some(
            menu_button(button("processes.repo", label).quiet().opens(), move |cx| {
                let w = Workspace::get(cx);
                let mut m = menu();
                for (i, repo) in w.session_repos().iter().enumerate() {
                    let (path, entity) = (repo.path.clone(), entity.clone());
                    let mut entry = item(("menu.item", i), repo.name.clone())
                        .checked(current.as_deref() == Some(repo.path.as_str()))
                        .on_click(move |_, cx| {
                            let scope = RepoScope::Pinned(path.clone());
                            entity.update(cx, |this, cx| this.set_repo_scope(scope, cx));
                        });
                    if let Some(place) = repo_place(repo, cx) {
                        entry = entry.place(place);
                    }
                    m = m.item(entry);
                }
                m
            })
            .into_any_element(),
        )
    }

    pub(super) fn list_section(
        &self,
        entries: &[Row],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items = Vec::with_capacity(entries.len() + 1);
        for entry in entries {
            let picked = self.selected.as_deref() == Some(entry.name.as_str());
            items.push(self.process_row(entry, picked, cx));
            if picked {
                items.push(self.detail(entry, window, cx));
            }
        }
        column()
            .w_full()
            .gap(space::XS)
            .children(items)
            .into_any_element()
    }

    fn process_row(&self, e: &Row, picked: bool, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.repo.clone().unwrap_or_default();
        let run = procs::get_in(cx, self.scope.id(), &repo, &e.name);
        let run = run.as_ref().map(|p| p.read(cx));
        let running = run.is_some_and(Proc::running);
        let port = running.then(|| self.port_for(&repo, &e.name, cx)).flatten();
        let lead = match row_dot(run) {
            Some((tone, word)) => tracked(SharedString::from(format!("processes.dot.{}", e.name)))
                .aria_label(word)
                .child(dot(tone, word))
                .into_any_element(),
            None => div().size(ICON_SMALL).into_any_element(),
        };
        let under = match &e.def {
            Ok(def) => def.command.clone(),
            Err(why) => why.clone(),
        };
        let state = match (port, run, &e.def) {
            (Some(port), ..) => format!("Running · port {port}"),
            (None, Some(p), _) => row_state(p),
            (None, None, Ok(_)) => "Stopped".into(),
            (None, None, Err(_)) => "Unavailable".into(),
        };
        let facts = row()
            .flex_none()
            .gap(space::MD)
            .child(
                tracked(SharedString::from(format!("processes.state.{}", e.name)))
                    .aria_label(state.clone())
                    .child(tiny(state).dim()),
            )
            .children(self.row_button(e, running, cx));
        let name = e.name.clone();
        list_row(
            SharedString::from(format!("processes.row.{name}")),
            name.clone(),
        )
        .leading(lead)
        .under(under)
        .facts(facts)
        .picked(picked)
        .menu(self.row_menu(e, running, port, cx))
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            let open = this.selected.as_ref() == Some(&name);
            this.selected = (!open).then(|| name.clone());
            (this.form, this.preview) = (None, None);
            cx.notify();
        }))
        .into_any_element()
    }

    /// Start or Stop; none when it neither runs nor can.
    fn row_button(
        &self,
        e: &Row,
        running: bool,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let (id, word, op) = match running {
            true => ("stop", "Stop", Op::Stop),
            false if e.def.is_ok() => ("start", "Start", Op::Start),
            false => return None,
        };
        let name = e.name.clone();
        let act = button(SharedString::from(format!("processes.{id}.{name}")), word)
            .disabled(self.busy)
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.selected = Some(name.clone());
                this.control_op(name.clone(), op, cx);
            }));
        // A press on it is not one on the row.
        let place = div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(place.child(act))
    }

    fn row_menu(
        &self,
        e: &Row,
        running: bool,
        port: Option<u16>,
        cx: &Context<Self>,
    ) -> impl Fn(&mut App) -> Menu + 'static {
        let entity = cx.entity();
        let name = e.name.clone();
        let def = e.def.as_ref().ok().cloned();
        let busy = self.busy;
        let local = self.scope.id().is_local();
        move |_| {
            let mut m = menu();
            let op_item = |id: &'static str, label: &'static str, icon: Icon, op: Op, off: bool| {
                let (entity, name) = (entity.clone(), name.clone());
                item(id, label)
                    .icon(icon)
                    .disabled(off)
                    .on_click(move |_, cx| {
                        entity.update(cx, |this, cx| this.control_op(name.clone(), op, cx));
                    })
            };
            if running {
                m = m.item(op_item("stop", "Stop", Icon::Stop, Op::Stop, busy));
                if def.is_some() {
                    m = m.item(op_item(
                        "restart",
                        "Restart",
                        Icon::Refresh,
                        Op::Restart,
                        busy,
                    ));
                }
            } else if def.is_some() {
                m = m.item(op_item("start", "Start", Icon::Chevron, Op::Start, busy));
            }
            if let Some(port) = port {
                let open = if local {
                    item("open-browser", format!("Open in browser (:{port})"))
                        .icon(Icon::External)
                        .on_click(move |_, cx| {
                            crate::util::open_link(&format!("http://localhost:{port}"), cx);
                        })
                } else {
                    item("open-browser", format!("Forward port :{port}…"))
                        .icon(Icon::External)
                        .on_click(|w, cx| crate::actions::dispatch(w, cx, "ports.open"))
                };
                m = m.item(open);
            }
            if let Some(def) = def.clone() {
                let edit_entity = entity.clone();
                let del_entity = entity.clone();
                let del_name = name.clone();
                let del_label = if running {
                    "Stop & delete…"
                } else {
                    "Delete…"
                };
                m = m
                    .line()
                    .item(
                        item("edit", "Edit")
                            .icon(Icon::Edit)
                            .on_click(move |w, cx| {
                                edit_entity
                                    .update(cx, |this, cx| this.edit(Some(def.clone()), w, cx));
                            }),
                    )
                    .item(
                        item("delete", del_label)
                            .icon(Icon::Trash)
                            .danger()
                            .disabled(busy)
                            .on_click(move |w, cx| {
                                del_entity.update(cx, |this, cx| {
                                    this.confirm_delete(del_name.clone(), w, cx);
                                });
                            }),
                    );
            }
            m
        }
    }

    fn detail(&self, e: &Row, window: &Window, cx: &Context<Self>) -> AnyElement {
        let repo = self.repo.as_deref().unwrap_or_default();
        let run = procs::get_in(cx, self.scope.id(), repo, &e.name).map(|p| p.read(cx));
        match &e.def {
            Ok(def) => self.defined_detail(e, def, run, window, cx),
            Err(why) => self.untrusted_detail(e, why, run, window, cx),
        }
    }

    fn untrusted_detail(
        &self,
        e: &Row,
        why: &str,
        run: Option<&Proc>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let repo = self.repo.clone().unwrap_or_default();
        let said = if e.name == gate::NAME {
            format!("The check cannot run. {why}")
        } else {
            format!("{}: {why} Accept or fix it on the Sharing page.", e.name)
        };
        let can_share = self.scope.id() == Workspace::get(cx).scope().id();
        raised(cx)
            .w_full()
            .gap(space::SM)
            .my(space::XS)
            .child(
                tracked("processes.untrusted")
                    .aria_label(said.clone())
                    .child(small(said).wraps()),
            )
            .child(
                row().child(
                    button("processes.sharing", "Open Sharing")
                        .disabled(!can_share)
                        .on_click(move |_, _, cx| {
                            crate::settings::open_repo(cx, "sharing", repo.clone());
                        }),
                ),
            )
            .child(self.process_log(run, window, cx))
            .into_any_element()
    }

    fn defined_detail(
        &self,
        e: &Row,
        def: &Definition,
        run: Option<&Proc>,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let running = run.is_some_and(Proc::running);
        let (restart, delete, edit) = (def.name.clone(), def.name.clone(), def.clone());
        let delete_label = match running {
            true => "Stop & delete…",
            false => "Delete…",
        };
        let buttons = row()
            .gap(space::XS)
            .child(
                button("processes.restart", "Restart")
                    .icon(Icon::Refresh)
                    .disabled(!running || self.busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.control_op(restart.clone(), Op::Restart, cx);
                    })),
            )
            .child(
                button("processes.edit", "Edit")
                    .icon(Icon::Edit)
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                        this.edit(Some(edit.clone()), w, cx);
                    })),
            )
            .child(
                button("processes.delete", delete_label)
                    .quiet()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                        this.confirm_delete(delete.clone(), w, cx);
                    })),
            );
        let command = tracked("processes.detail")
            .aria_label(e.name.clone())
            .child(code(def.command.clone()).wraps());
        raised(cx)
            .w_full()
            .gap(space::MD)
            .my(space::XS)
            .child(command)
            .children(
                run.and_then(why)
                    .map(|why| small(why).tone(Tone::Bad).wraps()),
            )
            .child(buttons)
            .child(self.agent_rights(e, def, cx))
            .child(self.process_log(run, window, cx))
            .into_any_element()
    }

    fn agent_rights(&self, e: &Row, def: &Definition, cx: &Context<Self>) -> AnyElement {
        let level = def.agents;
        let picked = match level {
            Agents::Off => 0,
            Agents::Read => 1,
            Agents::Start => 2,
        };
        let save_def = def.clone();
        let this = cx.weak_entity();
        let agents = segmented(
            "processes.agents",
            "Agent access",
            ["Agents: off", "Read its log", "Start, stop and restart"],
        )
        .picked(picked)
        .on_pick(move |ix, _, cx| {
            let agents = match ix {
                1 => Agents::Read,
                2 => Agents::Start,
                _ => Agents::Off,
            };
            let def = Definition {
                agents,
                ..save_def.clone()
            };
            this.update(cx, |this, cx| this.save(def, cx)).ok();
        });
        let warn = warning(e, &self.profiles(cx));
        let warn_tone = if level == Agents::Start {
            Tone::Waits
        } else {
            Tone::Dim
        };
        column()
            .w_full()
            .gap(space::SM)
            .child(
                div()
                    .id("processes.agents.scroll")
                    .w_full()
                    .min_w_0()
                    .overflow_x_scroll()
                    .child(agents),
            )
            .when(e.name == gate::NAME && level != Agents::Start, |d| {
                d.child(
                    small("Agents cannot run the check: it needs Start access.")
                        .dim()
                        .wraps(),
                )
            })
            .child(
                tracked("processes.warning")
                    .aria_label(warn.clone())
                    .child(tiny(warn).tone(warn_tone).wraps()),
            )
            .into_any_element()
    }
}
