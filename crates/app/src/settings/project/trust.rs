//! Council trust controls shared between workspace defaults and per-repository exceptions.

use detached_core::settings::repo_defaults::TrustSetting;
use gpui_kit::{AppContext, Context, ElementId, Entity, ParentElement, Styled, Window, div};
use kit::controls::{FieldEvent, FieldState, button, field, toggle};
use kit::patterns::{Setting, setting};
use kit::tokens::width;

pub(super) type RemoteSlot = Option<(Option<String>, Entity<FieldState>)>;

pub(super) struct TrustIds {
    pub forks_row: ElementId,
    pub forks: ElementId,
    pub remote_row: ElementId,
    pub remote: ElementId,
    pub remote_save: ElementId,
}

pub(super) fn normalize_remote(raw: &str) -> Option<String> {
    let r = raw.trim();
    (!r.is_empty() && r != "origin").then(|| r.to_owned())
}

pub(super) fn sync_remote_field<T: 'static>(
    slot: &mut RemoteSlot,
    current: &Option<String>,
    on_enter: impl Fn(&mut T, Option<String>, &mut Context<T>) + 'static,
    window: &mut Window,
    cx: &mut Context<T>,
) -> Entity<FieldState> {
    if let Some((synced, state)) = slot {
        if synced != current {
            *synced = current.clone();
            let val = current.clone().unwrap_or_default();
            state.update(cx, |f, cx| f.set_value(val, window, cx));
        }
        return state.clone();
    }
    let val = current.clone().unwrap_or_default();
    let state = cx.new(|cx| {
        FieldState::new(window, cx)
            .placeholder("origin")
            .default_value(val)
    });
    cx.subscribe(&state, move |this, f, e: &FieldEvent, cx| match e {
        FieldEvent::PressEnter { .. } => {
            on_enter(this, normalize_remote(&f.read(cx).value()), cx);
        }
        FieldEvent::Change => cx.notify(),
        _ => {}
    })
    .detach();
    *slot = Some((current.clone(), state.clone()));
    state
}

pub(super) fn trust_detail_rows<T: 'static>(
    ids: TrustIds,
    cur: &TrustSetting,
    remote_state: &Entity<FieldState>,
    forks_about: Option<&'static str>,
    on_forks: impl Fn(&mut T, bool, &mut Context<T>) + 'static,
    on_save: impl Fn(&mut T, Option<String>, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> (Setting, Setting) {
    let toggle_forks = toggle(ids.forks, "Include forks")
        .on(cur.forks)
        .on_change(cx.processor(move |this, on, _, cx| on_forks(this, on, cx)));
    let mut forks_row = setting(ids.forks_row, "Include forks").control(toggle_forks);
    if let Some(about) = forks_about {
        forks_row = forks_row.about(about);
    }
    let typed = normalize_remote(&remote_state.read(cx).value());
    let dirty = typed != cur.remote;
    let save = button(ids.remote_save, "Save")
        .quiet()
        .disabled(!dirty)
        .on_click(cx.listener(move |this, _, _, cx| on_save(this, typed.clone(), cx)));
    let remote_row = setting(ids.remote_row, "Trusted remote")
        .about("Branches of this remote are trusted")
        .control(div().w(width::letters(18)).child(field(
            ids.remote,
            remote_state,
            "Trusted remote",
        )))
        .control(save);
    (forks_row, remote_row)
}
