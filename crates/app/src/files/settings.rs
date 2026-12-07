use crate::ui::{
    self,
    page::{button, card, error, item, layout},
    text, theme,
};
use detached_core::git::files::{self, TreeSettings};
use gpui_kit::component::input::InputState;
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, Context, Entity, IntoElement, ParentElement, Render,
    SharedString, Styled, Subscription, Window, div, px,
};
use kernel::activity::{Activity, Notice, ToastAction};
use kernel::calls::{FileSettingsEdit, Scope, ScopeId, WriteOutcome};
use kernel::settings::Settings;
use kernel::workspace::Workspace;

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Page {
        input: cx.new(|cx| InputState::new(window, cx).placeholder("Name or glob")),
        pattern: cx.new(|cx| InputState::new(window, cx).placeholder("Parent suffix, e.g. .js")),
        children: cx.new(|cx| {
            InputState::new(window, cx).placeholder("Child suffixes, e.g. .js.map, .min.js")
        }),
        scope: Workspace::get(cx).scope().id().clone(),
        busy: false,
        error: None,
        _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
        _workspace: Workspace::observe(cx, |this: &mut Page, cx| {
            let scope = Workspace::get(cx).scope().id();
            if &this.scope != scope {
                this.scope = scope.clone();
                this.error = None;
            }
            cx.notify();
        }),
    })
    .into()
}

pub fn hide(scope: &Scope, name: String, cx: &mut App) {
    let done = scope.edit_file_settings(cx, FileSettingsEdit::HideName(name.clone()));
    let scope = scope.id().clone();
    cx.spawn(async move |cx| {
        let error = edit_error(done.await);
        cx.update(|cx| {
            Activity::global(cx).update(cx, |a, cx| {
                if let Some(error) = error {
                    a.say(error, true, cx);
                } else {
                    a.notify(
                        Notice {
                            title: format!("{name} hidden in every repository"),
                            action: Some((
                                "Undo".into(),
                                ToastAction::ShowHiddenFile { scope, name },
                            )),
                            duration_ms: Some(10_000),
                            ..Notice::default()
                        },
                        cx,
                    );
                }
            })
        });
    })
    .detach();
}

pub(crate) fn restore_hidden(scope: &ScopeId, name: String, cx: &mut App) {
    let Some(scope) = crate::chat::route(scope, cx) else {
        return crate::chat::say("Host workspace is unavailable", cx);
    };
    let done = scope.edit_file_settings(
        cx,
        FileSettingsEdit::Hidden {
            pattern: name,
            add: false,
        },
    );
    cx.spawn(async move |cx| {
        if let Some(error) = edit_error(done.await) {
            cx.update(|cx| crate::chat::say(error, cx));
        }
    })
    .detach();
}

fn edit_error(outcome: WriteOutcome<()>) -> Option<String> {
    match outcome {
        WriteOutcome::Confirmed(()) => None,
        WriteOutcome::Refused(e) => Some(e.to_string()),
        WriteOutcome::Unknown => Some("The host did not confirm the settings change.".into()),
    }
}

struct Page {
    input: Entity<InputState>,
    pattern: Entity<InputState>,
    children: Entity<InputState>,
    scope: ScopeId,
    busy: bool,
    error: Option<(&'static str, String)>,
    _settings: Subscription,
    _workspace: Subscription,
}

impl Page {
    fn write(&mut self, at: &'static str, edit: FileSettingsEdit, cx: &mut Context<Self>) {
        let scope = Workspace::get(cx).scope();
        if self.busy || scope.id() != &self.scope {
            return;
        }
        let done = scope.edit_file_settings(cx, edit);
        let scope = self.scope.clone();
        self.busy = true;
        self.error = None;
        cx.spawn(async move |this, cx| {
            let error = edit_error(done.await);
            this.update(cx, |this, cx| {
                this.busy = false;
                if this.scope == scope {
                    this.error = error.map(|e| (at, e));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Page {
    fn nesting(&self, cx: &Context<Self>) -> impl IntoElement {
        let rules = Settings::in_scope(cx, &self.scope)
            .into_iter()
            .flat_map(|settings| &settings.file_nesting);
        let add = item(
            div()
                .flex()
                .flex_wrap()
                .gap(ui::GAP)
                .child(
                    div()
                        .w(ui::TAB_TITLE)
                        .child(ui::input(&self.pattern, cx).id("files.nesting.pattern")),
                )
                .child(
                    div()
                        .w(ui::TAB_TITLE)
                        .child(ui::input(&self.children, cx).id("files.nesting.children")),
                ),
            None,
            cx,
        )
        .child(button(
            "files.nesting.save",
            "Save rule",
            !self.busy,
            cx,
            |this, _, cx| {
                let pattern = this.pattern.read(cx).value().trim().to_string();
                let value = this.children.read(cx).value();
                let children: Vec<_> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect();
                if pattern.is_empty()
                    || std::iter::once(&pattern)
                        .chain(&children)
                        .any(|suffix| suffix.contains(['/', '\\']))
                {
                    let why = "Enter file suffixes with no folder separators.";
                    this.error = Some((NESTING, why.into()));
                    cx.notify();
                    return;
                }
                this.write(
                    NESTING,
                    FileSettingsEdit::Nesting {
                        pattern,
                        children: Some(children),
                    },
                    cx,
                );
            },
        ));
        let rows = rules.enumerate().map(|(i, (pattern, children))| {
            let (edit, remove, children) = (pattern.clone(), pattern.clone(), children.join(", "));
            let detail = if children.is_empty() {
                "No nested files".into()
            } else {
                children.clone().into()
            };
            item(pattern.clone(), Some(detail), cx)
                .child(button(
                    ("files.nesting.edit", i),
                    "Edit",
                    !self.busy,
                    cx,
                    move |this, window, cx| {
                        this.pattern
                            .update(cx, |input, cx| input.set_value(&edit, window, cx));
                        this.children
                            .update(cx, |input, cx| input.set_value(&children, window, cx));
                    },
                ))
                .child(button(
                    ("files.nesting.remove", i),
                    "Remove",
                    !self.busy,
                    cx,
                    move |this, _, cx| {
                        let pattern = remove.clone();
                        this.write(
                            NESTING,
                            FileSettingsEdit::Nesting {
                                pattern,
                                children: None,
                            },
                            cx,
                        );
                    },
                ))
        });
        let about = "Match file suffixes. Leave the child suffixes blank to disable nesting for a \
                     parent suffix.";
        let rows = rows.chain([add]).map(IntoElement::into_any_element);
        let rows = rows.chain(self.error(NESTING, "files.nesting.error", cx));
        card(Some("File nesting rules"), Some(about.into()), rows, cx)
    }

    fn error(&self, at: &str, id: &'static str, cx: &App) -> Option<AnyElement> {
        let (_, e) = self.error.as_ref().filter(|e| e.0 == at)?;
        Some(error(id, e.clone(), cx))
    }
}

const HIDDEN: &str = "hidden";
const NESTING: &str = "nesting";

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let add = item(
            div()
                .w(px(320.))
                .child(ui::input(&self.input, cx).id("files.hidden.input")),
            None,
            cx,
        )
        .child(button(
            "files.hidden.add",
            "Add",
            !self.busy,
            cx,
            |this, _, cx| {
                let name = this.input.read(cx).value().trim().to_string();
                this.error = files::rule(&name).err().map(|e| (HIDDEN, e.to_string()));
                if this.error.is_none() && !name.is_empty() {
                    this.write(
                        HIDDEN,
                        FileSettingsEdit::Hidden {
                            pattern: name,
                            add: true,
                        },
                        cx,
                    );
                }
                cx.notify();
            },
        ));
        let settings = Settings::in_scope(cx, &self.scope)
            .and_then(|s| s.block::<TreeSettings>("files"))
            .unwrap_or_default();
        let hidden = settings.hidden.into_iter().enumerate().map(|(i, name)| {
            let shown = div()
                .font_family(theme::mono(cx))
                .text_size(text::small())
                .child(name.clone());
            item(shown, Some("Hidden in every repository".into()), cx).child(button(
                SharedString::from(format!("files.hidden.remove.{i}")),
                "Show again",
                !self.busy,
                cx,
                move |this, _, cx| {
                    this.write(
                        HIDDEN,
                        FileSettingsEdit::Hidden {
                            pattern: name.clone(),
                            add: false,
                        },
                        cx,
                    );
                },
            ))
        });
        let rows = hidden.chain([add]).map(IntoElement::into_any_element);
        let rows = rows.chain(self.error(HIDDEN, "files.hidden.error", cx));
        let about = "A name or a glob, such as .claude or *.log.";
        layout(
            "settings.files",
            "Files",
            "What the file tree hides and groups.",
            None,
            cx,
        )
        .child(card(
            Some("Hidden in every repository".into()),
            Some(about.into()),
            rows,
            cx,
        ))
        .child(self.nesting(cx))
    }
}
