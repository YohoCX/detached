//! Process repository sections, rows, hover controls, row menus and inline detail.

use detached_core::host::Op;
use detached_core::processes::{Agents, Definition, gate};
use detached_core::secrets::Profiles;
use detached_core::types::RepoInfo;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::proc::{self as procs, Proc, State};
use kernel::repo::Repo;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, code, column, raised, row, small, tiny};
use kit::controls::{
    Menu, button, context_menu, dot, icon_button, item, menu, menu_button, segmented, tip,
};
use kit::patterns::{ListRow, list_row, section};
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

/// A run's state in words for the detail header.
fn summary(p: &Proc) -> String {
    match &p.state {
        State::Stopped => "Stopped".into(),
        State::Starting => "Starting".into(),
        State::Running if p.ready => "Running · ready".into(),
        State::Running => "Running".into(),
        State::Exited(Some(0)) => "Exited with 0".into(),
        State::Exited(Some(c)) => format!("Exited with {c}"),
        State::Exited(None) => "Stopped by a signal".into(),
        State::Failed(e) => format!("Failed: {e}"),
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
        let repo_name = self.repo.as_deref().map_or_else(
            || "Processes".to_owned(),
            |r| Workspace::get(cx).name_of(r).to_owned(),
        );
        let head = section("processes.list", repo_name)
            .icon(Icon::Repo)
            .count(entries.len());
        let mut items = Vec::with_capacity(entries.len() + 1);
        for (ix, entry) in entries.iter().enumerate() {
            let picked = self.selected.as_deref() == Some(entry.name.as_str());
            items.push(self.process_row(ix, entry, picked, cx));
            if picked {
                items.push(self.detail(entry, window, cx));
            }
        }
        column()
            .w_full()
            .gap_0()
            .child(head)
            .children(items)
            .into_any_element()
    }

    fn process_row(&self, ix: usize, e: &Row, picked: bool, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.repo.clone().unwrap_or_default();
        let run = procs::get_in(cx, self.scope.id(), &repo, &e.name);
        let run_ref = run.as_ref().map(|p| p.read(cx));
        let running = run_ref.is_some_and(Proc::running);
        let port = running.then(|| self.port_for(&repo, &e.name, cx)).flatten();
        let lead = match row_dot(run_ref) {
            Some((tone, word)) => tracked(SharedString::from(format!("processes.dot.{}", e.name)))
                .aria_label(word)
                .child(dot(tone, word))
                .into_any_element(),
            None => div().size(ICON_SMALL).into_any_element(),
        };
        let command = match &e.def {
            Ok(def) => (!def.command.is_empty()).then(|| def.command.clone()),
            Err(why) => Some(why.clone()),
        };
        let right = match (port, run_ref, &e.def) {
            (Some(port), _, _) => format!("port {port}"),
            (None, Some(p), _) => row_state(p),
            (None, None, Ok(_)) => "Stopped".into(),
            (None, None, Err(_)) => "Unavailable".into(),
        };
        let right_tone = if picked { Tone::Dim } else { Tone::Faint };
        let click_name = e.name.clone();
        let mut item_row = list_row(
            SharedString::from(format!("processes.row.{}", e.name)),
            e.name.clone(),
        )
        .leading(lead)
        .trailing(
            div()
                .min_w_0()
                .max_w(width::letters(16))
                .child(tiny(right).tone(right_tone)),
        )
        .picked(picked)
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.selected = if this.selected.as_deref() == Some(click_name.as_str()) {
                None
            } else {
                Some(click_name.clone())
            };
            this.form = None;
            this.preview = None;
            cx.notify();
        }));
        if let Some(cmd) = command {
            item_row = item_row.under(cmd);
        }
        item_row = self.attach_row_actions(item_row, ix, e, running, cx);
        let make_menu = self.row_menu(e, running, port, cx);
        context_menu(
            SharedString::from(format!("processes.menu.{}", e.name)),
            item_row,
            make_menu,
        )
        .w_full()
        .into_any_element()
    }

    fn attach_row_actions(
        &self,
        mut item_row: ListRow,
        ix: usize,
        e: &Row,
        running: bool,
        cx: &mut Context<Self>,
    ) -> ListRow {
        let valid = e.def.is_ok();
        let name = e.name.clone();
        if running {
            let stop_name = name.clone();
            item_row = item_row.action(
                icon_button(("processes.row.stop", ix), Icon::Stop, "Stop")
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.control_op(stop_name.clone(), Op::Stop, cx);
                    })),
            );
            if valid {
                item_row = item_row.action(
                    icon_button(("processes.row.restart", ix), Icon::Refresh, "Restart")
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.control_op(name.clone(), Op::Restart, cx);
                        })),
                );
            }
        } else if valid {
            item_row = item_row
                .action(
                    icon_button(("processes.row.start", ix), Icon::Chevron, "Start")
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.control_op(name.clone(), Op::Start, cx);
                        })),
                )
                .action(
                    icon_button(("processes.row.restart", ix), Icon::Refresh, "Restart")
                        .disabled(true),
                );
        }
        item_row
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
        let running = run.is_some_and(Proc::running);
        let name = e.name.clone();
        let repo = self.repo.clone().unwrap_or_default();
        let said = if e.name == gate::NAME {
            format!("Gate unavailable. {why}")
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
                row()
                    .flex_wrap()
                    .gap(space::XS)
                    .when(running, |r| {
                        r.child(
                            button("processes.stop", "Stop")
                                .icon(Icon::Stop)
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.control_op(name.clone(), Op::Stop, cx);
                                })),
                        )
                    })
                    .child(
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
        let said = run.map_or_else(|| "Stopped".into(), summary);
        let name = def.name.clone();
        let this = cx.weak_entity();
        let op_click = |op: Op| {
            let (this, name) = (this.clone(), name.clone());
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.control_op(name.clone(), op, cx))
                    .ok();
            }
        };
        let delete_name = name.clone();
        let (delete_label, delete_tip) = if running {
            ("Stop & delete…", format!("Stop and delete {name}…"))
        } else {
            ("Delete…", format!("Delete {name}…"))
        };
        let edit_def = def.clone();
        let buttons = row()
            .flex_wrap()
            .gap(space::XS)
            .child(if running {
                button("processes.stop", "Stop")
                    .icon(Icon::Stop)
                    .disabled(self.busy)
                    .on_click(op_click(Op::Stop))
            } else {
                button("processes.start", "Start")
                    .main()
                    .icon(Icon::Chevron)
                    .disabled(self.busy)
                    .on_click(op_click(Op::Start))
            })
            .child(
                button("processes.restart", "Restart")
                    .icon(Icon::Refresh)
                    .disabled(!running || self.busy)
                    .on_click(op_click(Op::Restart)),
            )
            .child(
                button("processes.edit", "Edit")
                    .quiet()
                    .icon(Icon::Edit)
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                        this.edit(Some(edit_def.clone()), w, cx);
                    })),
            )
            .child(
                button("processes.delete", delete_label)
                    .bad()
                    .icon(Icon::Trash)
                    .tip(delete_tip)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                        this.confirm_delete(delete_name.clone(), w, cx);
                    })),
            );
        raised(cx)
            .w_full()
            .gap(space::SM)
            .my(space::XS)
            .child(
                row()
                    .min_w_0()
                    .overflow_hidden()
                    .child(
                        tracked("processes.detail.name")
                            .min_w_0()
                            .max_w(width::tag())
                            .tooltip(tip(e.name.clone()))
                            .aria_label(e.name.clone())
                            .child(small(e.name.clone()).strong()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(code(def.command.clone()).dim()),
                    )
                    .child(
                        tracked("processes.state")
                            .flex_none()
                            .max_w(width::tag())
                            .tooltip(tip(said.clone()))
                            .aria_label(said.clone())
                            .child(tiny(said).dim()),
                    ),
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
                    small("Gate is unavailable to agents. It needs Start access to check.")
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
