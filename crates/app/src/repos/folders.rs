use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};
use kernel::calls::{Folders, Scope, WorkspaceEdit};

use crate::shell;
use crate::ui::{self, Layer, overlay, space, theme};
use crate::util::folder_name;

pub(super) fn open(scope: Scope, window: &mut Window, cx: &mut App) {
    let picker = cx.new(|cx| {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder("Absolute folder path"));
        let enter = cx.subscribe(&path, |picker: &mut Picker, path, event, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                picker.load(Some(path.read(cx).value().to_string()), cx);
            }
        });
        let mut picker = Picker {
            scope,
            path,
            folders: None,
            error: None,
            loading: false,
            load: None,
            _enter: enter,
        };
        picker.load(None, cx);
        picker
    });
    let layer = Layer::new(
        "repos.hostFolders",
        "Add a host folder",
        overlay::Kind::sheet(overlay::size::SHEET),
        move |_, _| picker.clone().into_any_element(),
    );
    shell::open_overlay(layer, window, cx);
}

struct Picker {
    scope: Scope,
    path: Entity<InputState>,
    folders: Option<Folders>,
    error: Option<String>,
    loading: bool,
    load: Option<Task<()>>,
    _enter: Subscription,
}

impl Picker {
    fn load(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let done = self.scope.folders(cx, path);
        self.loading = true;
        self.error = None;
        self.load = Some(cx.spawn(async move |this, cx| {
            let result = done.await;
            _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(folders) => this.folders = Some(folders),
                    Err(error) => this.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div()
            .flex()
            .flex_col()
            .gap(space::SM)
            .p(space::LG)
            .child(
                div()
                    .id("repos.folderPath")
                    .test_support()
                    .child(ui::input(&self.path, cx)),
            )
            .children(
                self.error
                    .as_ref()
                    .map(|error| div().text_color(theme(cx).error).child(error.clone())),
            )
            .children(self.loading.then(|| ui::loading(cx)));
        if let Some(folders) = &self.folders {
            let folder = folders.path.clone();
            body = body.child(div().truncate().child(folder.clone())).child(
                div()
                    .id("repos.folderChildren")
                    .max_h(overlay::size::PEEK_H / 2.)
                    .overflow_y_scroll()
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
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.load(Some(path.clone()), cx);
                            }))
                    })),
            );
            if !self.loading && self.error.is_none() {
                body = body.child(
                    ui::primary_button("repos.addHostFolder", "Add this folder", cx)
                        .test_support()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let edit = WorkspaceEdit::AddFolder(folder.clone());
                            let scope = this.scope.clone();
                            super::workspace_then(&this.scope, edit, cx, move |id, cx| {
                                if let Some(id) = id {
                                    super::select_workspace(&scope, id, cx);
                                }
                            })
                            .detach();
                            shell::close_overlay(window, cx);
                        })),
                );
            }
        }
        body
    }
}
