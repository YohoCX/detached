//! The settings a plugin declares.

use std::collections::HashSet;

use detached_core::plugins::{Plugin, Scope, SettingDef, SettingKind, SettingValue, State};
use gpui_kit::{
    AnyElement, AppContext, Context, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
use kernel::plugins::Edit;
use kit::controls::{FieldEvent, FieldState, field, select, toggle};
use kit::patterns::setting;
use kit::tokens::width;

use super::{Page, SettingKey, Text, scope_key};

fn key_of(p: &Plugin, def: &SettingDef) -> SettingKey {
    (scope_key(&p.scope), p.manifest.id.clone(), def.key.clone())
}

impl Page {
    /// A field for every text setting, with what is saved unless it is being typed.
    pub(super) fn sync_texts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plugins = self.list.read(cx).value.clone().unwrap_or_default();
        let mut here = HashSet::new();
        for p in &plugins {
            if matches!(p.state, State::Broken(_)) {
                continue;
            }
            let texts = (p.manifest.settings.iter()).filter(|d| d.kind == SettingKind::String);
            for def in texts {
                let key = key_of(p, def);
                let text = p.setting_value(def).as_str().to_string();
                here.insert(key.clone());
                match self.texts.get_mut(&key) {
                    Some(at) => {
                        if at.pending > 0 || at.synced.as_ref() == Some(&text) {
                            continue;
                        }
                        at.synced = Some(text.clone());
                        let typed = at.input.read(cx).value() != at.saved;
                        let was = std::mem::replace(&mut at.saved, text.clone());
                        if !typed && was != text {
                            at.input
                                .update(cx, |input, cx| input.set_value(text, window, cx));
                        }
                    }
                    None => {
                        let at = self.text(key.clone(), text, window, cx);
                        self.texts.insert(key, at);
                    }
                }
            }
        }
        self.texts.retain(|key, _| here.contains(key));
    }

    fn text(
        &self,
        key: SettingKey,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Text {
        let input = cx.new(|cx| FieldState::new(window, cx).default_value(text.clone()));
        let typed = cx.subscribe(&input, move |page, input, e: &FieldEvent, cx| {
            if !matches!(e, FieldEvent::PressEnter { .. } | FieldEvent::Blur) {
                return;
            }
            let next = input.read(cx).value().to_string();
            if let Some(at) = page.texts.get_mut(&key)
                && at.saved != next
            {
                at.saved = next.clone();
                page.save_setting(&key, SettingValue::String(next), cx);
            }
        });
        Text {
            input,
            synced: Some(text.clone()),
            saved: text,
            pending: 0,
            _typed: typed,
        }
    }

    fn save_setting(&mut self, key: &SettingKey, value: SettingValue, cx: &mut Context<Self>) {
        let plugins = self.list.read(cx).value.iter().flatten();
        let plugin = plugins
            .filter(|p| scope_key(&p.scope) == key.0)
            .find(|p| p.manifest.id == key.1)
            .cloned();
        let mut at = self.texts.get_mut(key);
        let Some(plugin) = plugin else {
            if let Some(at) = &mut at {
                at.synced = None;
            }
            return;
        };
        if let Some(at) = &mut at {
            at.pending += 1;
        }
        let edit = Edit::SetSetting((&plugin).into(), key.2.clone(), value);
        self.error = None;
        let (key, saved) = (key.clone(), self.scope.edit_plugin(cx, edit));
        kernel::spawn_entity(cx, async move |page, cx| {
            let saved = saved.await;
            _ = page.update(cx, |page, cx| {
                if let Some(at) = page.texts.get_mut(&key) {
                    at.pending = at.pending.saturating_sub(1);
                    if saved.is_err() && at.pending == 0 {
                        // The words stay in the field, to be saved again.
                        at.saved = at.synced.clone().unwrap_or_default();
                        at.synced = None;
                    }
                }
                page.list.refresh(cx);
                cx.notify();
            });
            super::told(&page, saved.err(), cx);
        })
        .detach();
    }

    pub(super) fn value_row(
        &self,
        p: &Plugin,
        def: &SettingDef,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let of = match p.scope {
            Scope::Global => "global",
            Scope::Workspace(_) => "workspace",
        };
        let id = format!("plugins.setting.{of}.{}.{}", p.manifest.id, def.key);
        let (key, title, value) = (key_of(p, def), def.title.clone(), p.setting_value(def));
        let control: Option<AnyElement> = match def.kind {
            SettingKind::Bool => Some(
                toggle(SharedString::from(id.clone()), title.clone())
                    .on(value.as_bool().unwrap_or(false))
                    .disabled(self.busy)
                    .on_change(cx.processor(move |page, on, _, cx| {
                        page.save_setting(&key, SettingValue::Bool(on), cx);
                    }))
                    .into_any_element(),
            ),
            SettingKind::Enum => {
                let options = def.options.clone();
                let picked = options.iter().position(|o| o == value.as_str());
                Some(
                    select(
                        SharedString::from(id.clone()),
                        title.clone(),
                        options.clone(),
                    )
                    .picked(picked)
                    .on_pick(cx.processor(move |page, n: usize, _, cx| {
                        let value = SettingValue::String(options[n].clone());
                        page.save_setting(&key, value, cx);
                    }))
                    .into_any_element(),
                )
            }
            SettingKind::String => self.texts.get(&key).map(|at| {
                div()
                    .w(width::letters(28))
                    .child(field(
                        SharedString::from(id.clone()),
                        &at.input,
                        title.clone(),
                    ))
                    .into_any_element()
            }),
        };
        let row = setting(SharedString::from(format!("{id}.row")), title);
        control.into_iter().fold(row, |row, c| row.control(c))
    }
}
