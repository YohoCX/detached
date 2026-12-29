//! The page of the ports programs listen on, one machine at a time, and of those forwarded here.

use std::rc::Rc;

use detached_remote::PathKind;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, ClipboardItem, Context, Entity, FocusHandle,
    Focusable, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{Machine, Scope, ScopeId};
use kernel::ports::{self as kports, Owner, Port};
use kernel::remote::{LinkState, Remote};
use kernel::resource::{Interest, Known};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, filter_keys, list_keys, on_escape, row, small, tiny};
use kit::controls::{
    Button, FieldEvent, FieldState, button, dot, field, icon_button, search, select,
};
use kit::fmt::count;
use kit::fuzzy;
use kit::patterns::{banner, empty, list_row, page, said};
use kit::tokens::{DOT, space, width};

use super::line::{Line, combined};
use super::{Forwards, first_forwarded_host, for_host, host_count, start, stop};
use crate::pages::{self, Page, PageSpec, Place};
use crate::remote::{Hosts, host_for, hosts};
use crate::util;
use crate::util::{LOCAL_NAME, names_in};

pub(in crate::remote) fn register(cx: &mut App) {
    pages::register(
        cx,
        PageSpec {
            id: pages::PORTS.into(),
            title: "Ports".into(),
            icon: Icon::Share,
            place: Place::More(80),
            badge: None,
            view: |page, window, cx| {
                let machine = match &page.of {
                    Some(id) if id.is_empty() => Machine::Local,
                    Some(id) => Machine::Host(id.to_string()),
                    None => Workspace::get(cx).scope().id().machine.clone(),
                };
                cx.new(|cx| Ports::new(machine, window, cx)).into()
            },
            whole: false,
            floats: true,
        },
    );
    pages::focuses(cx, pages::PORTS, pages::focus_for::<Ports>);
    crate::seen::on::<Ports>(Ports::set_seen, cx);
}

fn page_for(machine: Machine, cx: &App) -> Page {
    if machine == Workspace::get(cx).scope().id().machine {
        return Page::new(pages::PORTS);
    }
    match machine {
        Machine::Host(id) => Page::of(pages::PORTS, id),
        Machine::Local => Page::of(pages::PORTS, ""),
    }
}

/// The ports of the machine the window works on.
pub(in crate::remote) fn open(window: &mut Window, cx: &mut App) {
    let machine = Workspace::get(cx).scope().id().machine.clone();
    pages::over(page_for(machine, cx), window, cx);
}

/// Those of a machine that has some forwarded.
pub(super) fn open_forwarded(window: &mut Window, cx: &mut App) {
    let active = Workspace::get(cx).scope().id().machine.clone();
    let machine = match &active {
        Machine::Host(id) if host_count(id, cx) > 0 => active,
        _ => first_forwarded_host(cx).map_or(active, Machine::Host),
    };
    open_for(machine, window, cx);
}

pub fn open_for(machine: Machine, window: &mut Window, cx: &mut App) {
    crate::settings::close_in(window, cx);
    let page = page_for(machine, cx);
    match pages::floating(window, cx).is_some_and(|p| p.id == pages::PORTS) {
        true => pages::replace_over(page, window, cx),
        false => pages::open_page(page, window, cx),
    }
    // Whoever opens it still gives the focus back to where it was.
    window.defer(cx, |window, cx| {
        let view = match pages::floating_view::<Ports>(pages::PORTS, window, cx) {
            Some(view) => Some(view),
            None => pages::view(window, cx).and_then(|v: AnyView| v.downcast().ok()),
        };
        if let Some(view) = view {
            window.focus(&view.read(cx).focus.clone(), cx);
        }
    });
}

/// The form that asks for the port on this computer.
struct Edit {
    port: u16,
    local: Entity<FieldState>,
    fault: Option<&'static str>,
    _entered: Subscription,
}

struct Ports {
    machine: Machine,
    listening: Option<(ScopeId, Interest<Vec<Port>>)>,
    /// Those of programs that were not started from here stand in the list too.
    others: bool,
    query: Entity<FieldState>,
    picked: Option<u16>,
    edit: Option<Edit>,
    focus: FocusHandle,
    seen: bool,
    _subs: [Subscription; 4],
}

impl Ports {
    fn new(machine: Machine, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| FieldState::new(window, cx).placeholder("Filter"));
        let typed = |this: &mut Self,
                     _: &Entity<_>,
                     e: &FieldEvent,
                     window: &mut Window,
                     cx: &mut Context<Self>| match e {
            FieldEvent::PressEnter { .. } => window.focus(&this.focus, cx),
            FieldEvent::Change => cx.notify(),
            _ => {}
        };
        let (forwards, hosts) = (Forwards::global(cx), Hosts::global(cx));
        let mut this = Self {
            machine,
            listening: None,
            others: false,
            _subs: [
                cx.observe(&forwards, |_, _, cx| cx.notify()),
                cx.observe(&hosts, |this, _, cx| this.follow(cx)),
                Workspace::observe(cx, Self::follow),
                cx.subscribe_in(&query, window, typed),
            ],
            query,
            picked: None,
            edit: None,
            focus: cx.focus_handle().tab_stop(true),
            seen: true,
        };
        this.follow(cx);
        this
    }

    fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.follow(cx);
        }
        if let Some((_, listening)) = &mut self.listening {
            listening.hold(seen, cx);
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let scope = scope_of(&self.machine, cx);
        if self.listening.as_ref().map(|(at, _)| at) != scope.as_ref().map(Scope::id) {
            self.listening =
                scope.map(|s| (s.id().clone(), Interest::view(kports::listening(cx, s), cx)));
        }
        cx.notify();
    }

    fn host(&self) -> Option<&str> {
        match &self.machine {
            Machine::Local => None,
            Machine::Host(id) => Some(id),
        }
    }

    /// Why nothing can be asked of the machine now.
    fn away(&self, cx: &App) -> Option<String> {
        let id = scope_id(&self.machine)?;
        match host_for(&id, cx) {
            Some(host) if host.state == LinkState::Online => None,
            Some(host) => Some(format!("Ports show once {} is connected.", host.name)),
            None => Some("This machine is no longer connected.".into()),
        }
    }

    /// The lines to show, and how many of other programs are left out. A filter looks in all.
    fn lines(&self, cx: &App) -> (Vec<Line>, usize) {
        let ports = match self.away(cx).is_some() {
            true => vec![],
            false => self
                .listening
                .as_ref()
                .and_then(|(_, l)| l.read(cx).value.clone())
                .unwrap_or_default(),
        };
        let forwards = self.host().map(|id| for_host(id, cx));
        let typed = self.query.read(cx).text().to_string();
        let repos = ports.iter().filter_map(|p| match &p.owner {
            Owner::Process { repo, .. } => Some(repo.as_str()),
            _ => None,
        });
        let id = scope_id(&self.machine);
        let names = match &id {
            Some(id) => names_in(id, repos, cx),
            None => names_in(Workspace::get(cx).local_id(), repos, cx),
        };
        let mut lines = combined(ports, forwards, &names);
        lines.retain(|line| fuzzy::among(&typed, &line.words().each_ref().map(|s| s.as_str())));
        let found = lines.len();
        lines.retain(|line| self.others || !typed.is_empty() || line.own());
        let left = found - lines.len();
        (lines, left)
    }

    /// The picked line, the first one until something is picked.
    fn at(&self, lines: &[Line]) -> usize {
        let at = |port| lines.iter().position(|l| l.port == port);
        self.picked.and_then(at).unwrap_or_default()
    }

    fn act(&mut self, act: Act, line: &Line, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host().map(str::to_owned);
        let port = line.port;
        match (act, host) {
            (Act::Open, _) => {
                if let Some(url) = line.url() {
                    util::open_link(&url, cx);
                }
            }
            (Act::Copy, _) => {
                let said = match line.url() {
                    Some(url) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                        format!("Copied {url}")
                    }
                    None => format!("Forward :{port} first to copy its URL."),
                };
                kernel::activity::say(said, false, cx);
            }
            (Act::Forward | Act::Retry, Some(host)) => {
                start(host, port, line.local(), false, cx);
            }
            (Act::Stop, Some(host)) => stop(&host, port, cx),
            (Act::Edit, Some(_)) if !line.shut() && self.away(cx).is_none() => {
                self.edit(line, window, cx)
            }
            _ => {}
        }
    }

    fn edit(&mut self, line: &Line, window: &mut Window, cx: &mut Context<Self>) {
        let now = line.local().to_string();
        let local = cx.new(|cx| FieldState::new(window, cx).default_value(now));
        local.update(cx, |s, cx| {
            s.focus(window, cx);
            s.select_all(window, cx);
        });
        let entered = cx.subscribe_in(&local, window, |this, _, e: &FieldEvent, window, cx| {
            if matches!(e, FieldEvent::PressEnter { .. }) {
                this.save(window, cx);
            }
        });
        self.picked = Some(line.port);
        self.edit = Some(Edit {
            port: line.port,
            local,
            fault: None,
            _entered: entered,
        });
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.host().map(str::to_owned);
        let (Some(edit), Some(host)) = (&mut self.edit, host) else {
            return;
        };
        let typed = edit.local.read(cx).text().to_string();
        match typed.trim().parse::<u16>() {
            Ok(local) if local != 0 => {
                start(host, edit.port, local, false, cx);
                self.leave(window, cx);
            }
            _ => edit.fault = Some("A port is a number between 1 and 65535"),
        }
        cx.notify();
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn refresh(&self, cx: &mut Context<Self>) {
        if let Some((_, listening)) = &self.listening {
            listening.refresh(cx);
        }
    }

    fn on_key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let editing = self.edit.as_ref();
        if e.keystroke.key == "escape"
            && editing.is_some_and(|e| e.local.focus_handle(cx).is_focused(window))
        {
            cx.stop_propagation();
            return self.leave(window, cx);
        }
        if e.keystroke.modifiers.modified() || !self.focus.is_focused(window) {
            return;
        }
        let (lines, _) = self.lines(cx);
        let at = self.at(&lines);
        let act = match e.keystroke.key.as_str() {
            "r" => {
                self.refresh(cx);
                None
            }
            "c" => Some(Act::Copy),
            "e" => Some(Act::Edit),
            "x" => Some(Act::Stop),
            _ => return,
        };
        cx.stop_propagation();
        if let Some((act, line)) = act.zip(lines.get(at)) {
            self.act(act, line, window, cx);
        }
    }

    fn pick(&mut self, port: Option<u16>, cx: &mut Context<Self>) {
        if self.picked != port {
            self.edit = None;
        }
        self.picked = port;
        cx.notify();
    }

    fn button(&self, act: Act, words: &'static str, line: &Line, cx: &Context<Self>) -> Button {
        let (id, key) = act.id();
        let line = line.clone();
        button(id, words)
            .tip(format!("Key {key}"))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.act(act, &line, window, cx);
            }))
    }

    /// What is known of the picked port and what can be done with it.
    fn detail(&self, line: &Line, cx: &Context<Self>) -> AnyElement {
        let on_host = self.host().is_some();
        let main = line
            .main()
            .map(|(act, words)| self.button(act, words, line, cx).main());
        let copy = line
            .url()
            .is_some()
            .then(|| self.button(Act::Copy, "Copy URL", line, cx).quiet());
        let forwarded = line.forward.is_some();
        let edit = (on_host && !line.shut() && self.away(cx).is_none()).then(|| {
            let words = match forwarded {
                true => "Another local port…",
                false => "Forward to another port…",
            };
            self.button(Act::Edit, words, line, cx).quiet()
        });
        let stop = forwarded.then(|| self.button(Act::Stop, "Stop", line, cx).quiet());
        let facts = line
            .facts()
            .into_iter()
            .map(|(text, tone)| small(text).tone(tone).wraps());
        let form = self.edit.as_ref().filter(|e| e.port == line.port);
        column()
            .id("ports.detail")
            .test_support()
            .w_full()
            .pl(DOT + space::SM)
            .pb(space::SM)
            .children(facts)
            .child(
                row()
                    .flex_wrap()
                    .children(main)
                    .children(copy)
                    .children(edit)
                    .children(stop),
            )
            .children(form.map(|form| self.form(form, cx)))
            .into_any_element()
    }

    fn form(&self, form: &Edit, cx: &Context<Self>) -> impl IntoElement + use<> {
        let cancel = cx.listener(|this, _: &ClickEvent, window, cx| this.leave(window, cx));
        let save = cx.listener(|this, _: &ClickEvent, window, cx| this.save(window, cx));
        column().child(tiny("Port on this computer").dim()).child(
            row()
                .items_start()
                .child(
                    div().w(width::letters(20)).child(
                        field("ports.edit.input", &form.local, "Port on this computer")
                            .fault(form.fault),
                    ),
                )
                .child(
                    button("ports.edit.cancel", "Cancel")
                        .quiet()
                        .on_click(cancel),
                )
                .child(button("ports.edit.save", "Forward").main().on_click(save)),
        )
    }

    fn line(
        &self,
        n: usize,
        line: &Line,
        picked: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let (tone, state) = line.state();
        let (port, owner) = (line.port, line.owner());
        let says = [line.title(), owner.clone(), state.clone()];
        let says = says.into_iter().filter(|s| !s.is_empty());
        let says = says.collect::<Vec<_>>().join(", ");
        let mark = match state.is_empty() {
            true => div().size(DOT).into_any_element(),
            false => dot(tone, state.clone()).into_any_element(),
        };
        list_row(("ports.row", n), line.title())
            .says(says)
            .leading(mark)
            .beside(owner)
            .facts(row().min_w_0().children(line.cells().map(|cell| {
                let words = tiny(cell).dim();
                div().w(width::letters(16)).min_w_0().child(words)
            })))
            .aside(state)
            .picked(picked)
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.pick(Some(port), cx);
            }))
    }

    fn list(&self, cx: &Context<Self>) -> AnyElement {
        let quiet = |words: String| empty(words).id("ports.empty").into_any_element();
        let away = self.away(cx);
        let (lines, left) = self.lines(cx);
        let at = self.at(&lines);
        let typed = self.query.read(cx).text().len() > 0;
        let mut rows = vec![];
        if let Some(note) = away {
            if lines.is_empty() {
                return quiet(match typed {
                    true => "No port like this.".into(),
                    false => note,
                });
            }
            rows.push(said("ports.away", note, Tone::Dim).into_any_element());
        } else if lines.is_empty() {
            match self.listening.as_ref().map(|(_, l)| l.read(cx).known()) {
                None | Some(Known::Reading) => rows.push(quiet("Looking for ports…".into())),
                Some(Known::Failed(_)) => {}
                Some(Known::Is(..)) => rows.push(quiet(match typed {
                    true => "No port like this.".into(),
                    false => "Nothing started from here listens on a port.".into(),
                })),
            }
        }
        for (n, line) in lines.iter().enumerate() {
            rows.push(self.line(n, line, n == at, cx).into_any_element());
            if n == at {
                rows.push(self.detail(line, cx));
            }
        }
        let words = match left {
            0 => "Hide the ports of other programs".into(),
            n => format!(
                "Show {}",
                count(n, "port of another program", "ports of other programs")
            ),
        };
        let others = button("ports.others", words).quiet().on_click(cx.listener(
            |this, _: &ClickEvent, _, cx| {
                this.others ^= true;
                cx.notify();
            },
        ));
        let others = (left > 0 || self.others && !typed).then(|| row().child(others));
        column()
            .gap(space::XS)
            .children(rows)
            .children(others)
            .into_any_element()
    }

    /// Which machine, when there is more than this one.
    fn machines(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let hosts = hosts(cx);
        let (ids, names): (Vec<_>, Vec<SharedString>) =
            std::iter::once((Machine::Local, LOCAL_NAME.into()))
                .chain(
                    hosts
                        .into_iter()
                        .map(|h| (Machine::Host(h.id), h.name.into())),
                )
                .unzip();
        let at = ids.iter().position(|id| *id == self.machine);
        (ids.len() > 1).then(|| {
            select("ports.machine", "Machine", names)
                .picked(at)
                .on_pick(move |n, window, cx| open_for(ids[n].clone(), window, cx))
        })
    }

    fn relayed(&self, cx: &App) -> bool {
        scope_id(&self.machine)
            .and_then(|id| host_for(&id, cx)?.path)
            .is_some_and(|p| p.kind == PathKind::Relayed)
    }
}

impl Focusable for Ports {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Ports {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let refresh = icon_button("ports.refresh", Icon::Refresh, "Look again")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx)));
        let error = self
            .listening
            .as_ref()
            .and_then(|(_, l)| l.read(cx).error.clone())
            .filter(|_| self.away(cx).is_none());
        let lines = Rc::new(self.lines(cx).0);
        let cur = self.at(&lines);
        let total = lines.len();
        let go_lines = lines.clone();
        let go = cx.processor(move |this, to: usize, window, cx| {
            this.pick(go_lines.get(to).map(|l| l.port), cx);
            window.focus(&this.focus, cx);
        });
        let run = cx.processor(move |this, to: usize, window, cx| {
            if let Some(line) = lines.get(to)
                && let Some((act, _)) = line.main()
            {
                this.act(act, line, window, cx);
            }
        });
        let list = list_keys(cur, total, &self.focus, go)
            .on_run(run)
            .filter(&self.query)
            .reserved("cexr")
            .on(column()
                .id("ports.list")
                .test_support()
                .role(Role::List)
                .aria_label("Ports")
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .child(self.list(cx)));
        let view = page("ports", "Ports")
            .when_some(self.machines(cx), |p, machines| p.action(machines))
            .action(refresh)
            .child(search("ports.filter", &self.query, "Filter the ports", cx))
            .when(self.relayed(cx), |p| {
                let slow = "It is reached through a relay, so its ports are slower";
                p.child(said("ports.relay", slow, Tone::Dim))
            })
            .children(error.map(|e| {
                banner("ports.failed", e).tone(Tone::Bad).button(
                    button("ports.failed.retry", "Try again")
                        .quiet()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.refresh(cx))),
                )
            }))
            .child(list);
        let root = filter_keys(div().size_full().child(view), &self.query, &self.focus);
        let this = cx.weak_entity();
        on_escape(root, move |window, cx| {
            this.update(cx, |this, cx| {
                if this
                    .edit
                    .as_ref()
                    .is_some_and(|e| e.local.focus_handle(cx).is_focused(window))
                {
                    this.leave(window, cx);
                    return true;
                }
                false
            })
            .unwrap_or(false)
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Act {
    Open,
    Forward,
    Retry,
    Copy,
    Edit,
    Stop,
}

impl Act {
    /// Its button's id and the key that does the same.
    fn id(self) -> (&'static str, &'static str) {
        match self {
            Self::Open => ("ports.action.open", "Enter"),
            Self::Forward => ("ports.action.forward", "Enter"),
            Self::Retry => ("ports.action.retry", "Enter"),
            Self::Copy => ("ports.action.copy", "C"),
            Self::Edit => ("ports.action.edit", "E"),
            Self::Stop => ("ports.action.stop", "X"),
        }
    }
}

fn scope_id(machine: &Machine) -> Option<ScopeId> {
    matches!(machine, Machine::Host(_)).then(|| ScopeId {
        machine: machine.clone(),
        workspace: String::new(),
    })
}

fn scope_of(machine: &Machine, cx: &App) -> Option<Scope> {
    let workspace = Workspace::get(cx);
    let Some(id) = scope_id(machine) else {
        return Some(Scope::local(workspace.local_id().workspace.clone()));
    };
    let host = host_for(&id, cx)?;
    let active = workspace.scope();
    if active.id().machine == *machine && Remote::get(active.id(), cx).is_some() {
        return Some(active.clone());
    }
    Some(host.remote.read(cx).scope().clone())
}
