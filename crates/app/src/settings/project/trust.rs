//! Whether agents may work in a repository, for all of them and for one.

use std::rc::Rc;

use detached_core::settings::repo_defaults::{ExceptionEdit, TrustSetting, effective};
use gpui_kit::{
    App, AppContext, Context, ElementId, Entity, ParentElement, SharedString, Styled, Window, div,
    prelude::FluentBuilder,
};
use kernel::calls::{Scope, ScopeId, SettingsEdit};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use kit::controls::{Button, FieldEvent, FieldState, button, field, toggle};
use kit::patterns::{Setting, setting};
use kit::tokens::width;

use crate::settings::project_of_in;

pub(in crate::settings) const NAME: &str = "Agents may work here";
pub(crate) const ABOUT: &str = "Workers, checks and Councils run here, without a sandbox";

/// What the settings of `scope` say of `repo`; none before they are read.
fn setting_of(scope: &ScopeId, repo: &str, cx: &App) -> Option<TrustSetting> {
    let saved = Settings::in_scope(cx, scope)?;
    Some(effective(saved, &scope.workspace, repo).trust.value)
}

pub(crate) fn agents_may_work(repo: &str, cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    setting_of(scope, &project_of_in(scope, repo.to_owned(), cx), cx)
        .is_none_or(|trust| trust.trusted)
}

/// The button that lets agents work in `repo` and then goes on with `then`; none where they may.
pub(crate) fn let_agents_work(
    id: impl Into<ElementId>,
    repo: &str,
    then: impl Fn(&mut App) + 'static,
    cx: &App,
) -> Option<Button> {
    let_agents_work_in(id, Workspace::get(cx).scope(), repo, then, cx)
}

pub(crate) fn let_agents_work_in(
    id: impl Into<ElementId>,
    scope: &Scope,
    repo: &str,
    then: impl Fn(&mut App) + 'static,
    cx: &App,
) -> Option<Button> {
    let repo = project_of_in(scope.id(), repo.to_owned(), cx);
    let trust = setting_of(scope.id(), &repo, cx).filter(|trust| !trust.trusted)?;
    let scope = scope.clone();
    let then = Rc::new(then);
    let go = move |_: &_, _: &mut Window, cx: &mut App| {
        let trust = TrustSetting {
            trusted: true,
            ..trust.clone()
        };
        let edit = SettingsEdit::RepoException {
            workspace: scope.id().workspace.clone(),
            repo: repo.clone(),
            edit: ExceptionEdit::Trust(Some(trust)),
        };
        let (saved, then) = (scope.edit_settings(cx, edit), then.clone());
        kernel::spawn(cx, async move |cx| {
            let saved = saved.await;
            cx.update(|cx| match saved {
                Ok(_) => then(cx),
                Err(e) => kernel::activity::say(e.to_string(), true, cx),
            });
        })
        .detach();
    };
    Some(button(id, "Let agents work here").tip(ABOUT).on_click(go))
}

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

/// What of a repository agents may work on; off while they may not work there at all.
pub(super) fn trust_detail_rows<T: 'static>(
    ids: TrustIds,
    cur: &TrustSetting,
    remote_state: &Entity<FieldState>,
    on_forks: impl Fn(&mut T, bool, &mut Context<T>) + 'static,
    on_save: impl Fn(&mut T, Option<String>, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) -> [Setting; 2] {
    let off = SharedString::from(format!("Off with “{NAME}”"));
    let about = |words: &'static str| match cur.trusted {
        true => words.into(),
        false => off.clone(),
    };
    let toggle_forks = toggle(ids.forks, "Include forks")
        .on(cur.forks)
        .disabled(!cur.trusted)
        .when(!cur.trusted, |t| t.tip(off.clone()))
        .on_change(cx.processor(move |this, on, _, cx| on_forks(this, on, cx)));
    let forks_row = setting(ids.forks_row, "Include forks")
        .about(about("Merge requests from forks too"))
        .control(toggle_forks);
    let typed = normalize_remote(&remote_state.read(cx).value());
    let dirty = cur.trusted && typed != cur.remote;
    let save = button(ids.remote_save, "Save")
        .quiet()
        .disabled(!dirty)
        .when(!dirty, |b| b.tip(about("Nothing to save")))
        .on_click(cx.listener(move |this, _, _, cx| on_save(this, typed.clone(), cx)));
    let remote = field(ids.remote, remote_state, "Trusted remote").disabled(!cur.trusted);
    let remote_row = setting(ids.remote_row, "Trusted remote")
        .about(about("Agents may work on branches of this remote"))
        .control(div().w(width::letters(18)).child(remote))
        .control(save);
    [forks_row, remote_row]
}
