//! The rows of the processes, their menus, and what stands under the open one.

use detached_core::host::Op;
use detached_core::processes::{Agents, Definition, gate};
use detached_core::secrets::Profiles;
use gpui_kit::{
    AnyElement, App, ClickEvent, Context, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kernel::proc::{self as procs, Proc, State};
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, raised, row, small, tiny};
use kit::controls::{Button, Menu, MenuButton, button, dot, item, menu, segmented};
use kit::patterns::list_row;
use kit::tokens::{ICON_SMALL, space};
use kit::{TestSupportExt, Tone};

use super::api::stands;
use super::{Processes, Row, tracked};
use crate::{repos, settings};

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
    let with = def.profile.as_ref().map(|p| {
        let names = profiles.get(p).map(|v| v.join(", ")).unwrap_or_default();
        format!(", with {p}: {names}")
    });
    format!(
        "Start access lets agents run code as you, outside their sandbox: it runs files they \
            can change{}.",
        with.unwrap_or_default()
    )
}

/// Opens what listens on `port`: in the browser here, through a forward from a host.
fn reach(port: u16, machine: &Machine, cx: &mut App) {
    match machine {
        Machine::Local => crate::util::open_link(&format!("http://localhost:{port}"), cx),
        Machine::Host(id) => crate::remote::ports::start(id.clone(), port, port, true, cx),
    }
}

/// A button on a row: a press on it is not one on the row.
fn on_row(button: Button) -> impl IntoElement {
    div()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(button)
}

fn reach_label(port: u16, local: bool) -> String {
    match local {
        true => format!("Open localhost:{port}"),
        false => format!("Forward port {port}"),
    }
}

impl Processes {
    pub(super) fn repo_picker(&self, cx: &mut Context<Self>) -> Option<MenuButton> {
        if self.fixed.is_some() {
            return None;
        }
        let this = cx.weak_entity();
        let pick = move |scope, _: &mut Window, cx: &mut App| {
            this.update(cx, |this, cx| this.set_repo_scope(scope, cx))
                .ok();
        };
        repos::repo_menu("processes.repo", &self.repo_scope, false, pick, cx)
    }

    pub(super) fn list_section(
        &self,
        entries: &[Row],
        ringed: Option<&str>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut items = Vec::with_capacity(entries.len() + 1);
        for entry in entries {
            let picked = self.selected.as_deref() == Some(entry.name.as_str());
            let is_ringed = ringed == Some(entry.name.as_str());
            items.push(self.process_row(entry, picked, is_ringed, cx));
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

    fn process_row(
        &self,
        e: &Row,
        picked: bool,
        ringed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let repo = self.repo.clone().unwrap_or_default();
        let run = procs::get_in(cx, self.scope.id(), &repo, &e.name);
        let run = run.as_ref().map(|p| p.read(cx));
        let running = run.is_some_and(Proc::running);
        let port = running.then(|| self.port_for(&repo, &e.name, cx)).flatten();
        let (tone, state) = match (run, &e.def) {
            (Some(p), _) => stands(&p.state, p.ready),
            (None, Ok(_)) => (Tone::Dim, "Stopped".into()),
            (None, Err(_)) => (Tone::Dim, "Unavailable".into()),
        };
        let lead = match tone {
            Tone::Dim => div().size(ICON_SMALL).into_any_element(),
            tone => tracked(SharedString::from(format!("processes.dot.{}", e.name)))
                .aria_label(state.clone())
                .child(dot(tone, state.clone()))
                .into_any_element(),
        };
        let under = match &e.def {
            Ok(def) => def.command.clone(),
            Err(why) => why.to_string(),
        };
        let machine = self.scope.id().machine.clone();
        let local = machine.is_local();
        let port_id = SharedString::from(format!("processes.port.{}", e.name));
        let listens = port.map(|port| {
            let machine = machine.clone();
            let open = button(port_id, format!(":{port}")).quiet();
            let open = open.tip(reach_label(port, local));
            on_row(open.on_click(move |_, _, cx| reach(port, &machine, cx)))
        });
        let facts = row()
            .flex_none()
            .gap(space::MD)
            .children(listens)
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
        .tip(under.clone())
        .under(under)
        .facts(facts)
        .picked(picked)
        .ringed(ringed)
        .menu(self.row_menu(e, running, port, cx))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            let open = this.selected.as_ref() == Some(&name);
            this.at = Some(name.clone());
            this.selected = (!open).then(|| name.clone());
            (this.form, this.preview) = (None, None);
            window.focus(&this.focus, cx);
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
        Some(on_row(act))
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
        let machine = self.scope.id().machine.clone();
        let local = machine.is_local();
        move |_| {
            let mut m = menu();
            let op_item = |id: &'static str, label: &'static str, icon: Icon, op: Op, off: bool| {
                let (entity, name) = (entity.clone(), name.clone());
                item(id, label)
                    .icon(icon)
                    .grey(off.then_some("busy"))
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
                let machine = machine.clone();
                m = m.item(
                    item("open-browser", reach_label(port, local))
                        .icon(Icon::External)
                        .on_click(move |_, cx| reach(port, &machine, cx)),
                );
            }
            if let Some(def) = def.clone() {
                let edit_entity = entity.clone();
                let del_entity = entity.clone();
                let del_name = name.clone();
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
                        item("delete", "Delete…")
                            .icon(Icon::Trash)
                            .danger()
                            .grey(busy.then_some("busy"))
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
            Err(why) => self.untrusted_detail(e, &why.to_string(), run, window, cx),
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
            format!("{}: {why} Accept or fix it in Sharing.", e.name)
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
                        .on_click(move |_, window, cx| {
                            settings::show_sharing(&repo, window, cx);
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
        let buttons = row()
            .flex_wrap()
            .gap(space::XS)
            .children(running.then(|| {
                button("processes.restart", "Restart")
                    .icon(Icon::Refresh)
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.control_op(restart.clone(), Op::Restart, cx);
                    }))
            }))
            .child(
                button("processes.edit", "Edit")
                    .icon(Icon::Edit)
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                        this.edit(Some(edit.clone()), w, cx);
                    })),
            )
            .child(
                button("processes.delete", "Delete…")
                    .quiet()
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _: &ClickEvent, w, cx| {
                        this.confirm_delete(delete.clone(), w, cx);
                    })),
            );
        raised(cx)
            .id("processes.detail")
            .test_support()
            .aria_label(e.name.clone())
            .w_full()
            .gap(space::MD)
            .my(space::XS)
            .children(
                run.and_then(why)
                    .map(|why| small(why).tone(Tone::Bad).wraps()),
            )
            .children(self.allow(&def.name, cx))
            .child(buttons)
            .child(self.process_log(run, window, cx))
            .child(self.agent_rights(e, def, cx))
            .into_any_element()
    }

    /// The check runs only where agents may work.
    fn allow(&self, name: &str, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let repo = (self.repo.as_ref()).filter(|_| name == gate::NAME)?;
        let this = cx.weak_entity();
        let allowed = move |cx: &mut App| {
            _ = this.update(cx, |this, cx| {
                this.error = None;
                cx.notify();
            });
        };
        let button =
            settings::let_agents_work_in("processes.allow", &self.scope, repo, allowed, cx)?;
        let words = small("Agents may not work here yet").dim().wraps();
        Some(
            row()
                .gap(space::MD)
                .child(div().flex_1().min_w_0().child(words))
                .child(button),
        )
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
            ["Nothing", "Read the log", "Start and stop"],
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
            .child(small("Agents may").dim())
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
                    small("Agents cannot run the check until they may start it.")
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
