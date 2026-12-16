use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, prelude::FluentBuilder,
};
use kernel::calls::{Folders, Scope, WorkspaceEdit};

use crate::shell;
use crate::util::folder_name;
use ui::key_hints::{HintChange, HintClick};
use ui::{self, Layer, overlay, space, theme};

pub(super) fn open_with_mode(scope: Scope, read_only: bool, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("Absolute folder path"));
        let input = cx.subscribe(&path, |picker: &mut Picker, _, event, cx| match event {
            InputEvent::PressEnter { .. } => picker.browse(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        });
        let mut picker = Picker {
            scope,
            path,
            read_only,
            folders: None,
            browsed: String::new(),
            save_error: None,
            saving: false,
            error: None,
            loading: false,
            load: None,
            _input: input,
        };
        picker.load(None, cx);
        picker
    });
    let body_picker = picker.clone();
    let layer = Layer::new(
        "repos.hostFolders",
        "Add a host folder",
        overlay::Kind::sheet(overlay::size::SHEET),
        move |_, _| body_picker.clone().into_any_element(),
    )
    .fixed()
    .primary(move |w, cx| picker.update(cx, |this, cx| this.add(w, cx)));
    shell::open_overlay(layer, window, cx);
}

struct Picker {
    scope: Scope,
    path: Entity<InputState>,
    read_only: bool,
    folders: Option<Folders>,
    browsed: String,
    save_error: Option<String>,
    saving: bool,
    error: Option<String>,
    loading: bool,
    load: Option<Task<()>>,
    _input: Subscription,
}

impl Picker {
    fn browse(&mut self, cx: &mut Context<Self>) {
        if !self.saving {
            let path = self.path.read(cx).value().trim().to_string();
            self.load((!path.is_empty()).then_some(path), cx);
        }
    }

    fn load(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let done = self.scope.folders(cx, path.clone());
        self.loading = true;
        self.error = None;
        self.save_error = None;
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = done.await;
            _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(folders) => {
                        this.browsed = path.unwrap_or_default();
                        this.folders = Some(folders);
                    }
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn can_add(&self, cx: &App) -> bool {
        self.folders.is_some()
            && self.error.is_none()
            && !self.loading
            && !self.saving
            && self.path.read(cx).value().trim() == self.browsed
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_add(cx) {
            return;
        }
        let Some(folder) = self.folders.as_ref().map(|folders| folders.path.clone()) else {
            return;
        };
        let scope = self.scope.clone();
        let edit = if self.read_only {
            WorkspaceEdit::AddKnowledgeFolder(folder)
        } else {
            WorkspaceEdit::AddFolder(folder)
        };
        let task = scope.edit_workspace(cx, edit);
        let this = cx.weak_entity();
        self.save_error = None;
        self.saving = true;
        window
            .spawn(cx, async move |cx| {
                let result = task.await;
                let _ = cx.update(|window, cx| match result {
                    Ok(id) => {
                        if let Some(id) = id {
                            super::select_workspace(&scope, id, cx);
                        }
                        if this.update(cx, |_, _| ()).is_ok()
                            && shell::overlay_active(window, cx).as_deref()
                                == Some("repos.hostFolders")
                        {
                            shell::close_overlay(window, cx);
                        }
                    }
                    Err(error) => {
                        let _ = this.update(cx, |this, cx| {
                            this.saving = false;
                            this.save_error = Some(error.to_string());
                            cx.notify();
                        });
                    }
                });
            })
            .detach();
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let top = div()
            .flex_none()
            .px(space::LG)
            .pt(space::LG)
            .pb(space::SM)
            .child(
                div()
                    .id("repos.folderPath")
                    .test_support()
                    .flex()
                    .gap(space::SM)
                    .child(div().flex_1().min_w_0().child(ui::input(&self.path, cx)))
                    .child(
                        ui::quiet_button("repos.browseHostFolder", "Browse", cx)
                            .test_support()
                            .when(!self.saving, |b| {
                                b.on_hint_click(cx.listener(|this, _, _, cx| this.browse(cx)))
                            }),
                    ),
            );
        let mut body = div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .px(space::LG)
            .pb(space::LG)
            .children(
                self.error
                    .iter()
                    .chain(&self.save_error)
                    .map(|error| div().text_color(theme(cx).error).child(error.clone())),
            )
            .children(self.loading.then(|| ui::loading(cx)));
        let mut footer = None;
        if let Some(folders) = &self.folders {
            let folder = folders.path.clone();
            body = body
                .child(div().child(format!("Browsed folder: {folder}")))
                .child(
                    div()
                        .id("repos.folderChildren")
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(space::XS)
                        .children(folders.parent.iter().chain(&folders.children).map(|path| {
                            let parent = folders.parent.as_ref() == Some(path);
                            let label = if parent {
                                "Up one folder"
                            } else {
                                folder_name(path)
                            };
                            let id = if parent {
                                "repos.folderUp"
                            } else {
                                path.as_str()
                            };
                            let path = path.clone();
                            ui::button(id.to_owned(), label.to_owned(), cx)
                                .test_support()
                                .when(!self.saving, |b| {
                                    b.on_hint_click(cx.listener(move |this, _, window, cx| {
                                        this.path.update(cx, |input, cx| {
                                            input.set_value(path.clone(), window, cx)
                                        });
                                        this.browse(cx);
                                    }))
                                })
                        })),
                );
            let enabled = self.can_add(cx);
            let title = if self.saving {
                "Adding folder…"
            } else {
                "Add this folder"
            };
            if !self.loading && self.error.is_none() {
                footer = Some(
                    div()
                        .px(space::LG)
                        .py(space::MD)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(space::SM)
                        .child(
                            Checkbox::new("repos.addFolderReadOnly")
                                .checked(self.read_only)
                                .label("Use as knowledge base (read-only)")
                                .on_hint_change(
                                    !self.saving,
                                    cx.listener(|this, checked: &bool, _, cx| {
                                        this.read_only = *checked;
                                        cx.notify();
                                    }),
                                ),
                        )
                        .when(
                            !self.saving && self.path.read(cx).value().trim() != self.browsed,
                            |d| d.child("Browse the entered path before adding it."),
                        )
                        .child(
                            ui::disabled(
                                ui::primary_button("repos.addHostFolder", title, cx)
                                    .aria_label(format!("{title}: {folder}"))
                                    .when(enabled, |b| {
                                        b.on_hint_click(
                                            cx.listener(|this, _, window, cx| this.add(window, cx)),
                                        )
                                    })
                                    .when(!enabled, |b| b.opacity(0.5)),
                                !enabled,
                            )
                            .test_support(),
                        )
                        .into_any_element(),
                );
            }
        }
        div()
            .flex()
            .flex_1()
            .flex_col()
            .min_h_0()
            .overflow_hidden()
            .child(top)
            .child(ui::pinned(body, footer, cx))
    }
}
