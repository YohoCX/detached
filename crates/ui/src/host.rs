//! App-installed hooks so shared widgets reach notices, persisted UI state and theme reloads
//! without depending on `kernel`.

use std::rc::Rc;

use gpui_kit::{App, Global, Window};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// How widgets look up action chords without `ui` depending on the app's keymap.
pub trait KeyTips {
    fn chord_for(&self, id: &str, cx: &App) -> String;

    fn keystroke_for(&self, _id: &str, _cx: &App) -> Option<String> {
        None
    }

    fn chord_for_in(&self, id: &str, _window: &Window, cx: &App) -> String {
        self.chord_for(id, cx)
    }

    fn tip(&self, title: &str, id: &str, cx: &App) -> String {
        format!("{title}  {}", self.chord_for(id, cx))
            .trim_end()
            .to_string()
    }

    fn tip_in(&self, title: &str, id: &str, window: &Window, cx: &App) -> String {
        format!("{title}  {}", self.chord_for_in(id, window, cx))
            .trim_end()
            .to_string()
    }
}

struct InstalledKeyTips(Box<dyn KeyTips>);

impl Global for InstalledKeyTips {}

pub fn set_key_tips(tips: impl KeyTips + 'static, cx: &mut App) {
    cx.set_global(InstalledKeyTips(Box::new(tips)));
}

pub fn chord_for(id: &str, cx: &App) -> String {
    cx.try_global::<InstalledKeyTips>()
        .map_or_else(String::new, |t| t.0.chord_for(id, cx))
}

pub fn keystroke_for(id: &str, cx: &App) -> Option<String> {
    cx.try_global::<InstalledKeyTips>()
        .and_then(|t| t.0.keystroke_for(id, cx))
}

pub fn key_tip(title: &str, id: &str, cx: &App) -> String {
    cx.try_global::<InstalledKeyTips>()
        .map_or_else(|| title.to_owned(), |t| t.0.tip(title, id, cx))
}

pub fn key_tip_in(title: &str, id: &str, window: &Window, cx: &App) -> String {
    cx.try_global::<InstalledKeyTips>()
        .map_or_else(|| title.to_owned(), |t| t.0.tip_in(title, id, window, cx))
}

pub trait Host {
    fn say(&self, text: String, error: bool, cx: &mut App);
    fn set_notice_hint_mode(&self, on: bool, cx: &mut App);
    fn get_state(&self, key: &str, cx: &App) -> Option<Value>;
    fn set_state(&self, key: &str, value: Value, cx: &mut App);
    fn reload_theme(&self, cx: &mut App);
    fn open_link(&self, url: &str, cx: &mut App);
}

struct InstalledHost(Rc<dyn Host>);

impl Global for InstalledHost {}

pub fn set_host(host: impl Host + 'static, cx: &mut App) {
    cx.set_global(InstalledHost(Rc::new(host)));
}

fn host(cx: &App) -> Option<Rc<dyn Host>> {
    cx.try_global::<InstalledHost>().map(|h| h.0.clone())
}

pub(crate) fn notice(text: String, error: bool, cx: &mut App) {
    if let Some(h) = host(cx) {
        h.say(text, error, cx);
    }
}

pub(crate) fn set_notice_hint_mode(on: bool, cx: &mut App) {
    if let Some(h) = host(cx) {
        h.set_notice_hint_mode(on, cx);
    }
}

pub(crate) fn state<T: DeserializeOwned>(key: &str, cx: &App) -> Option<T> {
    let value = cx.try_global::<InstalledHost>()?.0.get_state(key, cx)?;
    T::deserialize(value).ok()
}

pub(crate) fn set_state(key: &str, value: impl Serialize, cx: &mut App) {
    let Ok(value) = serde_json::to_value(value) else {
        return;
    };
    if let Some(h) = host(cx) {
        h.set_state(key, value, cx);
    }
}

pub(crate) fn reload_theme(cx: &mut App) {
    if let Some(h) = host(cx) {
        h.reload_theme(cx);
    }
}

pub fn open_link(url: &str, cx: &mut App) {
    if let Some(h) = host(cx) {
        h.open_link(url, cx);
    }
}
