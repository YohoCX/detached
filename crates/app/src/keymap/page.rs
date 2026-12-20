//! The Keymap page of Settings: recording, conflict checks and terminal passthrough toggles.

use std::collections::BTreeMap;

use detached_core::settings::Keymap;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyView, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    Keystroke, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use kernel::blocking;

use super::chord::{conflict, disjoint_scopes, format_recorded, key_name, matches_chord, strokes};
use super::terminal::{reaches_terminal, toggle_terminal_keys};
use super::{
    Bound, DoubleShift, Keys, MAC, Platform, bind_config, bindings_for, chord_for, format, parse,
};
use crate::actions;
use ui::key_hints::HintClick;
use ui::page::{button, card, item, layout, path};
use ui::{self, radius, space, text, theme, theme::mono};

/// The Keymap page of Settings.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx: &mut Context<Page>| {
        let query = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Filter by action, id, or shortcut…")
        });
        let _query = cx.subscribe(&query, |page: &mut Page, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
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
            capture: cx.focus_handle(),
            return_focus: None,
            editing: None,
            recorded: Vec::new(),
            shift: DoubleShift::default(),
            saving: false,
            error: None,
            _keys: keys,
            _query,
        }
    })
    .into()
}

struct Page {
    query: Entity<InputState>,
    capture: FocusHandle,
    return_focus: Option<FocusHandle>,
    editing: Option<&'static str>,
    recorded: Vec<String>,
    shift: DoubleShift,
    saving: bool,
    error: Option<String>,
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
        self.error = None;
        self.shift.last = None;
        DoubleShift::reset(cx);
        self.capture.focus(window, cx);
        cx.notify();
    }

    fn record(&mut self, k: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing.is_none() || self.saving || !self.capture.is_focused(window) {
            return false;
        }
        if k.key.eq_ignore_ascii_case("escape") && !k.modifiers.modified() {
            self.finish(window, cx);
            return true;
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
        self.error = None;
        cx.notify();
        true
    }

    fn cancel_edit(&mut self) {
        self.editing = None;
        self.recorded.clear();
        self.error = None;
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_edit();
        if let Some(focus) = self.return_focus.take() {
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
        let saved = blocking::run(cx, move || {
            core.write_keymap_override(&current, id, chord.as_deref())
        });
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
                let _ = cx.update_window(window, |_, window, cx| {
                    let _ = this.update(cx, |page, cx| {
                        page.saving = false;
                        match result {
                            Ok(_) if page.editing == Some(id) => page.finish(window, cx),
                            Ok(_) => page.error = None,
                            Err(error) => page.error = Some(error.to_string()),
                        }
                        cx.notify();
                    });
                });
            });
        })
        .detach();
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
        let saved = blocking::run(cx, move || core.write_keymap_terminal(&current, next));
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
                let _ = cx.update_window(window, |_, _, cx| {
                    let _ = this.update(cx, |page, cx| {
                        page.saving = false;
                        page.error = result.err().map(|e| e.to_string());
                        cx.notify();
                    });
                });
            });
        })
        .detach();
    }

    fn save(&mut self, unbind: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.editing.filter(|_| !self.saving) else {
            return;
        };
        let current = cx
            .try_global::<Bound>()
            .map_or_else(Keymap::default, |b| b.config.clone());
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
            if let Some((other, other_chord)) = bindings_for(&current.overrides, Platform::CURRENT)
                .into_iter()
                .find(|(other, keys)| {
                    *other != id && !disjoint_scopes(id, other) && conflict(&candidate, keys)
                })
            {
                let title = actions::find(other).map_or(other, |a| a.title);
                self.error = Some(format!(
                    "Conflicts with {title} ({})",
                    format(&other_chord, MAC)
                ));
                cx.notify();
                return;
            }
        }
        self.write_override(id, current, Some(chord), window, cx);
    }

    fn reset(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        if self.editing.is_some() {
            self.cancel_edit();
            self.return_focus = None;
        }
        let current = cx
            .try_global::<Bound>()
            .map_or_else(Keymap::default, |b| b.config.clone());
        if !current.overrides.contains_key(id) {
            return;
        }
        let active = bindings_for(&current.overrides, Platform::CURRENT);
        let restored = bindings_for(&BTreeMap::new(), Platform::CURRENT);
        if let Some((other, other_chord)) = restored
            .iter()
            .filter(|(action, _)| *action == id)
            .find_map(|(_, candidate)| {
                active.iter().find(|(other, keys)| {
                    *other != id && !disjoint_scopes(id, other) && conflict(candidate, keys)
                })
            })
        {
            let title = actions::find(other).map_or(*other, |a| a.title);
            self.error = Some(format!(
                "Conflicts with {title} ({})",
                format(other_chord, MAC)
            ));
            cx.notify();
            return;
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

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use actions::Group::*;
        let t = theme(cx);
        let file = kernel::core(cx).config_dir.join("keymap.json");
        let custom = item(
            "Custom chords",
            Some("Record a chord or sequence, or reload changes from the file.".into()),
            cx,
        )
        .id("settings.keymapNote")
        .test_support()
        .child(path("settings.keymapFile", file.display().to_string(), cx))
        .child(button(
            "keymap.reload",
            "Reload",
            !self.saving,
            cx,
            |page, _, cx| page.reload(cx),
        ));
        let query = self.query.read(cx).value().trim().to_lowercase();
        let parsed_query = (!query.is_empty())
            .then(|| parse(&query, MAC).map(|c| strokes(&c)))
            .flatten();
        let config = cx.try_global::<Bound>().map(|b| b.config.clone());
        let all = actions::all(cx);
        let groups: Vec<_> = [Search, Navigate, Vcs, Diff, View, Plugins]
            .into_iter()
            .filter_map(|g| {
                let rows: Vec<_> = all
                    .iter()
                    .map(|(a, _)| a)
                    .filter(|a| a.group == g)
                    .filter_map(|a| {
                        let chord = chord_for(a.id, cx);
                        let (matches_shortcut, in_terminal) = cx
                            .try_global::<Bound>()
                            .map(|b| {
                                let hit =
                                    b.visible.iter().filter(|(i, _)| *i == a.id).any(|(_, c)| {
                                        matches_chord(c, &query, parsed_query.as_deref(), MAC)
                                    });
                                (hit, reaches_terminal(a.id, b, MAC))
                            })
                            .unwrap_or_default();
                        if !query.is_empty()
                            && !a.title.to_lowercase().contains(&query)
                            && !a.id.to_lowercase().contains(&query)
                            && !matches_shortcut
                        {
                            return None;
                        }
                        let id = a.id;
                        let editing = self.editing == Some(id);
                        let overridden = config
                            .as_ref()
                            .is_some_and(|c| c.overrides.contains_key(id));
                        let forced_shell = config
                            .as_ref()
                            .is_some_and(|c| c.terminal.shell.iter().any(|s| s == id));
                        let badge = (in_terminal || forced_shell).then(|| {
                            let (label, tip) = if in_terminal {
                                (
                                    "terminal",
                                    "Reaches the app from a terminal. Click to send to the shell.",
                                )
                            } else {
                                (
                                    "shell",
                                    "Sent to the shell from a terminal. Click to restore default.",
                                )
                            };
                            let pill =
                                ui::pressable(SharedString::from(format!("keymap.terminal.{id}")))
                                    .role(Role::Button)
                                    .tab_index(0)
                                    .aria_label(label)
                                    .px(space::SM)
                                    .h(ui::theme::scale(px(18.)))
                                    .rounded(radius::PILL)
                                    .bg(t.hover)
                                    .text_size(text::label())
                                    .text_color(t.muted)
                                    .hover(|s| s.text_color(t.fg))
                                    .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                                    .on_hint_click(cx.listener(move |page, _, window, cx| {
                                        page.toggle_terminal(id, window, cx);
                                    }))
                                    .child(label);
                            ui::disabled(pill, self.saving).test_support()
                        });
                        let head = item(div().min_w_0().truncate().child(a.title), None, cx)
                            .min_h(ui::theme::scale(px(34.)))
                            .py(space::XS)
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w(ui::theme::keymap::id_max())
                                    .truncate()
                                    .text_color(t.muted)
                                    .font_family(mono(cx))
                                    .text_size(text::small())
                                    .child(id),
                            )
                            .children(badge)
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .justify_end()
                                    .min_w(ui::theme::scale(px(90.)))
                                    .when(!chord.is_empty(), |d| {
                                        d.child(ui::kbd(chord.clone(), cx))
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .justify_end()
                                    .gap(space::XS)
                                    .w(ui::theme::scale(px(132.)))
                                    .when(!editing && overridden, |d| {
                                        d.child(button(
                                            SharedString::from(format!("keymap.reset.{id}")),
                                            "Reset",
                                            !self.saving,
                                            cx,
                                            move |page, window, cx| page.reset(id, window, cx),
                                        ))
                                    })
                                    .when(!editing, |d| {
                                        d.child(button(
                                            SharedString::from(format!("keymap.record.{id}")),
                                            "Record",
                                            !self.saving,
                                            cx,
                                            move |page, window, cx| page.start(id, window, cx),
                                        ))
                                    }),
                            );
                        Some(
                            div()
                                .id(SharedString::from(format!("keymap.{id}")))
                                .test_support()
                                .aria_label(a.title)
                                .aria_description(SharedString::from(chord))
                                .flex()
                                .flex_col()
                                .child(head)
                                .when(editing, |row| {
                                    row.child(
                                        div()
                                            .flex()
                                            .min_w_0()
                                            .items_center()
                                            .gap(space::SM)
                                            .px(space::LG)
                                            .pb(space::SM)
                                            .child(
                                                div()
                                                    .id("keymap.capture")
                                                    .test_support()
                                                    .track_focus(&self.capture)
                                                    .aria_label("Record shortcut")
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .text_size(text::small())
                                                    .text_color(t.muted)
                                                    .child(if self.recorded.is_empty() {
                                                        "Press a shortcut".into()
                                                    } else {
                                                        self.recorded.join(" ")
                                                    }),
                                            )
                                            .child(button(
                                                "keymap.save",
                                                "Save",
                                                !self.recorded.is_empty() && !self.saving,
                                                cx,
                                                |page, window, cx| page.save(false, window, cx),
                                            ))
                                            .child(button(
                                                "keymap.unbind",
                                                "Unbind",
                                                !self.saving,
                                                cx,
                                                |page, window, cx| page.save(true, window, cx),
                                            ))
                                            .child(button(
                                                "keymap.cancel",
                                                "Cancel",
                                                !self.saving,
                                                cx,
                                                |page, window, cx| page.finish(window, cx),
                                            )),
                                    )
                                    .when_some(
                                        self.error.as_ref(),
                                        |row, error| {
                                            row.child(
                                                div()
                                                    .id("keymap.error")
                                                    .test_support()
                                                    .aria_label(error.clone())
                                                    .px(space::LG)
                                                    .pb(space::SM)
                                                    .text_size(text::small())
                                                    .text_color(t.error)
                                                    .child(error.clone()),
                                            )
                                        },
                                    )
                                }),
                        )
                    })
                    .collect();
                if rows.is_empty() {
                    return None;
                }
                let title = match g {
                    Vcs => "Version control".to_string(),
                    g => format!("{g:?}"),
                };
                Some(card(Some(&title), None, rows, cx))
            })
            .collect();
        let search = ui::input(&self.query, cx)
            .id("keymap.search")
            .aria_label("Filter shortcuts");
        let empty = (groups.is_empty() && !query.is_empty()).then(|| {
            card(
                None,
                None,
                [item("No shortcuts match.", None, cx)
                    .id("keymap.empty")
                    .test_support()
                    .aria_label("No shortcuts match.")],
                cx,
            )
        });
        layout(
            "settings.keymap",
            "Keymap",
            "Shortcuts by action.",
            None,
            cx,
        )
        .child(card(None, None, [custom], cx))
        .child(search)
        .when_some(
            self.error.as_ref().filter(|_| self.editing.is_none()),
            |page, error| {
                page.child(
                    div()
                        .id("keymap.error")
                        .test_support()
                        .aria_label(error.clone())
                        .text_color(t.error)
                        .child(error.clone()),
                )
            },
        )
        .children(empty)
        .children(groups)
    }
}
