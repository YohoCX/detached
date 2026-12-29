//! The Keys page of Settings: a click on a row records new keys, and which of them a terminal keeps.

use std::collections::BTreeMap;

use detached_core::error::Result;
use detached_core::settings::Keymap;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    Keystroke, Modifiers, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::blocking;
use kit::Tone;
use kit::basis::{column, on_escape, ring_inside, row, small};
use kit::controls::{Button, FieldEvent, FieldState, button, keys, search};
use kit::patterns::{ListRow, empty, list_row, said, setting, settings, settings_page};
use kit::tokens::{height, radius, space};

use super::chord::{conflict, disjoint_scopes, format_recorded, key_name, strokes};
use super::terminal::{reaches_terminal, toggle_terminal_keys};
use super::{
    Bound, Chord, DoubleShift, Keys, MAC, Platform, Query, bind_config, bindings_for, chord_for,
    format, keys_for, parse,
};
use crate::actions::{self, Action};
use crate::util::shorten_home;

/// The Keymap page of Settings.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx: &mut Context<Page>| {
        let query =
            cx.new(|cx| FieldState::new(window, cx).placeholder("Search by name or by its keys"));
        let _query = cx.subscribe(&query, |page: &mut Page, _, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
                if page.editing.is_some() {
                    page.cancel_edit();
                    page.return_focus = None;
                }
                cx.notify();
            }
        });
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |e, window, cx| {
            let took = this.update(cx, |page, cx| page.record(&e.keystroke, window, cx));
            if matches!(took, Ok(true)) {
                cx.stop_propagation();
            }
        });
        Page {
            query,
            recorder_focus: cx.focus_handle(),
            capture: cx.focus_handle().tab_stop(true),
            return_focus: None,
            editing: None,
            recorded: Vec::new(),
            shift: DoubleShift::default(),
            saving: false,
            error: None,
            taken: vec![],
            _keys: keys,
            _query,
        }
    })
    .into()
}

struct Page {
    query: Entity<FieldState>,
    recorder_focus: FocusHandle,
    capture: FocusHandle,
    return_focus: Option<FocusHandle>,
    editing: Option<&'static str>,
    recorded: Vec<String>,
    shift: DoubleShift,
    saving: bool,
    error: Option<String>,
    /// The actions that have the recorded keys now.
    taken: Vec<&'static str>,
    _keys: Subscription,
    _query: Subscription,
}

impl Page {
    fn start(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_none() {
            self.return_focus = window.focused(cx);
        }
        self.editing = Some(id);
        self.recorded.clear();
        self.forgive();
        self.shift.last = None;
        DoubleShift::reset(cx);
        self.capture.focus(window, cx);
        cx.notify();
    }

    fn record(&mut self, k: &Keystroke, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.editing.is_none() || self.saving || !self.capture.is_focused(window) {
            return false;
        }
        let held = Modifiers {
            shift: false,
            ..k.modifiers
        };
        // Once there is something to save, Tab goes on to Save.
        let leaves = match k.key.as_str() {
            "escape" => !k.modifiers.modified(),
            "tab" => !held.modified() && !self.recorded.is_empty(),
            _ => false,
        };
        if leaves {
            return false;
        }
        let now = cx.background_executor().now();
        if self.shift.key(k, now) {
            self.recorded = vec!["Double Shift".into()];
        } else if let Some(key) = key_name(&k.key) {
            let m = k.modifiers;
            let keys = Keys {
                ctrl: m.control,
                alt: m.alt,
                shift: m.shift,
                meta: m.platform,
                label: key.clone(),
                key,
            };
            if self.recorded == ["Double Shift"] {
                self.recorded.clear();
            }
            self.recorded.push(format_recorded(&keys, MAC));
        }
        self.forgive();
        cx.notify();
        true
    }

    fn cancel_edit(&mut self) {
        self.editing = None;
        self.recorded.clear();
        self.forgive();
    }

    fn forgive(&mut self) {
        self.error = None;
        self.taken.clear();
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit();
        let focus = self.return_focus.take();
        if self.recorder_focus.contains_focused(window, cx)
            && let Some(focus) = focus
        {
            focus.focus(window, cx);
        }
        cx.notify();
    }

    fn write_override(
        &mut self,
        id: &'static str,
        current: Keymap,
        chord: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let core = kernel::core(cx).clone();
        let taken = std::mem::take(&mut self.taken);
        let saved = blocking::save(cx, move || {
            let taken = taken.into_iter().map(|other| (other, Some("")));
            let changes: Vec<_> = taken.chain([(id, chord.as_deref())]).collect();
            core.write_keymap_overrides(&current, &changes)
        });
        let done = move |page: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            if page.editing == Some(id) {
                page.finish(window, cx);
            }
        };
        self.shows(saved, done, window, cx);
    }

    fn toggle_terminal(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(bound) = cx.try_global::<Bound>() else {
            return;
        };
        let current = bound.config.clone();
        let next = toggle_terminal_keys(id, bound, MAC);
        let core = kernel::core(cx).clone();
        let saved = blocking::save(cx, move || core.write_keymap_terminal(&current, next));
        self.shows(saved, |_, _, _| (), window, cx);
    }

    /// What became of a write: here, or in a notice once the page is closed.
    fn shows(
        &mut self,
        saved: Task<Result<Keymap>>,
        done: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.saving = true;
        self.error = None;
        cx.notify();
        let window = window.window_handle();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = saved.await;
            cx.update(|cx| {
                if let Ok(keymap) = &result {
                    bind_config(keymap, cx);
                }
                let error = result.err().map(|e| e.to_string());
                let shown = cx.update_window(window, |_, window, cx| {
                    this.update(cx, |page, cx| {
                        page.saving = false;
                        page.error.clone_from(&error);
                        if error.is_none() {
                            done(page, window, cx);
                        }
                        cx.notify();
                    })
                });
                if let Some(error) = error
                    && !matches!(shown, Ok(Ok(())))
                {
                    kernel::activity::say(format!("Your keys were not saved. {error}"), true, cx);
                }
            });
        })
        .detach();
    }

    fn save(&mut self, unbind: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing.filter(|_| !self.saving) else {
            return;
        };
        self.forgive();
        let current = saved_keys(cx);
        let chord = if unbind {
            String::new()
        } else {
            self.recorded.join(" ")
        };
        if !unbind {
            let Some(candidate) = parse(&chord, MAC) else {
                return;
            };
            if MAC
                && ["Cmd+Q", "Cmd+H", "Alt+Cmd+H", "Cmd+M"]
                    .iter()
                    .filter_map(|s| parse(s, MAC))
                    .any(|other| conflict(&candidate, &other))
            {
                self.error = Some("This shortcut is reserved by the macOS menu.".into());
                cx.notify();
                return;
            }
            if let Some(leader) = parse(super::LEADER, MAC)
                && strokes(&candidate) == strokes(&leader)
            {
                self.error = Some(format!(
                    "{} is reserved as the leader key.",
                    format(&leader, MAC)
                ));
                cx.notify();
                return;
            }
            let taken = conflicts(id, &[candidate], &current);
            if !taken.is_empty() {
                self.set_conflicts(taken);
                cx.notify();
                return;
            }
        }
        self.write_override(id, current, Some(chord), window, cx);
    }

    fn set_conflicts(&mut self, taken: Vec<(&'static str, Chord)>) {
        self.error = Some(clashes(&taken));
        self.taken.clear();
        for (other, _) in taken {
            if !self.taken.contains(&other) {
                self.taken.push(other);
            }
        }
    }

    /// Gives the recorded keys, or the default on Reset, to this action, and none to those that had them.
    fn take(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.editing.filter(|_| !self.saving) {
            let chord = (!self.recorded.is_empty()).then(|| self.recorded.join(" "));
            self.write_override(id, saved_keys(cx), chord, window, cx);
        }
    }

    fn reset(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let current = saved_keys(cx);
        if !current.overrides.contains_key(id) {
            return;
        }
        let restored: Vec<_> = bindings_for(&BTreeMap::new(), Platform::CURRENT)
            .into_iter()
            .filter_map(|(action, chord)| (action == id).then_some(chord))
            .collect();
        let taken = conflicts(id, &restored, &current);
        if !taken.is_empty() {
            self.start(id, window, cx);
            self.set_conflicts(taken);
            cx.notify();
            return;
        }
        if self.editing.is_some() {
            self.cancel_edit();
            self.return_focus = None;
        }
        self.write_override(id, current, None, window, cx);
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.editing.is_some() {
            self.cancel_edit();
            self.return_focus = None;
        }
        let core = kernel::core(cx).clone();
        let loaded = blocking::run(cx, move || core.read_keymap());
        self.saving = true;
        cx.notify();
        kernel::spawn_entity(cx, async move |this, cx| {
            let result = loaded.await;
            if let Ok(keymap) = &result {
                cx.update(|cx| bind_config(keymap, cx));
            }
            this.update(cx, |page, cx| {
                page.saving = false;
                page.error = result.err().map(|e| e.error);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn saved_keys(cx: &App) -> Keymap {
    cx.try_global::<Bound>()
        .map_or_else(Keymap::default, |b| b.config.clone())
}

fn conflicts(id: &str, candidates: &[Chord], current: &Keymap) -> Vec<(&'static str, Chord)> {
    let mut taken = bindings_for(&current.overrides, Platform::CURRENT);
    taken.retain(|(other, keys)| {
        *other != id
            && !disjoint_scopes(id, other)
            && candidates.iter().any(|candidate| conflict(candidate, keys))
    });
    taken
}

fn clash(other: &str, keys: &Chord) -> String {
    let title = actions::find(other).map_or(other, |a| a.title);
    format!("{title} has {}", format(keys, MAC))
}

fn clashes(taken: &[(&str, Chord)]) -> String {
    let mut unique: Vec<(&str, &Chord)> = Vec::new();
    for (id, chord) in taken {
        if !unique.iter().any(|(seen, _)| seen == id) {
            unique.push((id, chord));
        }
    }
    match unique.as_slice() {
        [(other, keys)] => clash(other, keys),
        many => {
            let names: Vec<_> = many
                .iter()
                .map(|(id, _)| actions::find(id).map_or(*id, |a| a.title))
                .collect();
            let list = match names.as_slice() {
                [a, b] => format!("{a} and {b}"),
                [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
                _ => String::new(),
            };
            format!("{list} have these keys")
        }
    }
}

fn id(part: &str, action: &str) -> SharedString {
    format!("keymap.{part}.{action}").into()
}

impl Page {
    /// Whether the keys of `a` come to the app from a terminal, or go to its shell.
    fn terminal(&self, a: &Action, cx: &Context<Self>) -> Option<Button> {
        let bound = cx.try_global::<Bound>()?;
        let (name, tip) = if reaches_terminal(a.id, bound, MAC) {
            (
                "terminal",
                "Works in a terminal too. Click to leave these keys to the shell.",
            )
        } else if bound.config.terminal.shell.iter().any(|s| s == a.id) {
            (
                "shell",
                "A terminal gives these keys to its shell. Click to take them back.",
            )
        } else {
            return None;
        };
        let action = a.id;
        let turn = cx.listener(move |page, _, window, cx| page.toggle_terminal(action, window, cx));
        Some(
            button(id("terminal", action), name)
                .quiet()
                .tip(tip)
                .disabled(self.saving)
                .on_click(turn),
        )
    }

    fn row(&self, a: Action, cx: &Context<Self>) -> impl IntoElement + use<> {
        let action = a.id;
        let chord: SharedString = chord_for(action, cx).into();
        let editing = self.editing == Some(action);
        let own = cx
            .try_global::<Bound>()
            .is_some_and(|b| b.config.overrides.contains_key(action));
        let reset = (own && !editing).then(|| {
            button(id("reset", action), "Reset")
                .quiet()
                .disabled(self.saving)
                .on_click(cx.listener(move |page, _, window, cx| page.reset(action, window, cx)))
        });
        let shown = (!chord.is_empty()).then(|| keys(keys_for(action, cx)));
        let line = list_row(id("record", action), a.title).trailing(row().children(shown));
        let line = (reset.into_iter().chain(self.terminal(&a, cx)))
            .fold(line, ListRow::action)
            .on_click(cx.listener(move |page, _, window, cx| {
                if !page.saving {
                    page.start(action, window, cx);
                }
            }));
        column()
            .id(SharedString::from(format!("keymap.{action}")))
            .test_support()
            .aria_label(a.title)
            .aria_description(chord)
            .gap_0()
            .child(line)
            .when(editing, |d| d.child(self.recorder(cx)))
    }

    fn recorder(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let shown = match self.recorded.is_empty() {
            true => small("Press the new keys").dim(),
            false => {
                let keys = self.recorded.join(" ");
                small(parse(&keys, MAC).map_or(keys, |chord| format(&chord, MAC)))
            }
        };
        let act = |id: &'static str, label: &'static str| button(id, label).disabled(self.saving);
        let why = match (self.recorded.is_empty(), self.taken.is_empty()) {
            (true, _) => Some("Press the new keys first"),
            (_, false) => Some("These keys are taken"),
            _ => None,
        };
        let fault = self.error.as_ref();
        let c = kit::colors(cx);
        let this = cx.weak_entity();
        let bar = column()
            .track_focus(&self.recorder_focus)
            .gap(space::XS)
            .px(space::SM)
            .pb(space::SM)
            .child(
                row()
                    .child(
                        row()
                            .id("keymap.capture")
                            .test_support()
                            .track_focus(&self.capture)
                            .focus_visible(move |s| ring_inside(s, c))
                            .aria_label("Record keys")
                            .flex_1()
                            .h(height::control())
                            .px(space::SM)
                            .rounded(radius::ROW)
                            .child(shown),
                    )
                    .child(
                        act("keymap.save", "Save")
                            .grey(why)
                            .main()
                            .on_click(cx.listener(|p, _, window, cx| p.save(false, window, cx))),
                    )
                    .child(
                        act("keymap.unbind", "No keys")
                            .on_click(cx.listener(|p, _, window, cx| p.save(true, window, cx))),
                    )
                    .child(
                        act("keymap.cancel", "Cancel")
                            .quiet()
                            .on_click(cx.listener(|p, _, window, cx| p.finish(window, cx))),
                    ),
            )
            .children(fault.map(|e| {
                let take = (!self.taken.is_empty()).then(|| {
                    act("keymap.take", "Use them here")
                        .on_click(cx.listener(|p, _, window, cx| p.take(window, cx)))
                });
                row()
                    .child(said("keymap.error", e.clone(), Tone::Bad))
                    .children(take)
            }));
        on_escape(bar, move |window, cx| {
            let leaves = this.update(cx, |page, cx| {
                let leaves = !page.saving;
                if leaves {
                    page.finish(window, cx);
                }
                leaves
            });
            leaves.unwrap_or(false)
        })
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use actions::Group::*;
        let query = Query::new(&self.query.read(cx).value());
        let all = actions::all(cx);
        let groups: Vec<_> = [Search, Navigate, Vcs, Diff, View, Plugins]
            .into_iter()
            .filter_map(|group| {
                let rows: Vec<_> = (all.iter().map(|(a, _)| *a))
                    .filter(|a| a.group == group && query.finds(a, cx))
                    .map(|a| self.row(a, cx))
                    .collect();
                let title = match group {
                    Vcs => "Version control".to_string(),
                    group => format!("{group:?}"),
                };
                (!rows.is_empty()).then(|| settings().title(title).children(rows))
            })
            .collect();
        let none = groups.is_empty().then(|| {
            div()
                .id("keymap.empty")
                .test_support()
                .child(empty("No keys found"))
        });
        let file = kernel::core(cx).config_dir.join("keymap.json");
        let own = setting("settings.keymapNote", "Keys file")
            .says("settings.keymapFile", shorten_home(&file.to_string_lossy()))
            .control(
                button("keymap.reload", "Reload")
                    .tip("Read the file again after an edit")
                    .disabled(self.saving)
                    .on_click(cx.listener(|page, _, _, cx| page.reload(cx))),
            );
        let fault = self.error.as_ref().filter(|_| self.editing.is_none());
        settings_page("settings.keymap", "Keys", [])
            .child(
                settings()
                    .child(small("Click a row to record its keys").dim())
                    .child(search("keymap.search", &self.query, "Search keys", cx)),
            )
            .children(fault.map(|e| said("keymap.error", e.clone(), Tone::Bad)))
            .children(none)
            .children(groups)
            .child(settings().child(own))
    }
}
