use detached_core::git::files::{self, TreeSettings};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, AnyView, App, AppContext, ClickEvent, Context, Entity, InteractiveElement,
    IntoElement, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use kernel::activity::{Activity, Notice, ToastAction};
use kernel::calls::{FileSettingsEdit, Scope, ScopeId, WriteOutcome};
use kernel::settings::Settings;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{
    self,
    page::{button, card, error, item, item_actions, layout},
    text, theme,
};

pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        let pattern =
            cx.new(|cx| InputState::new(window, cx).placeholder("Parent suffix, e.g. .js"));
        let change = cx.subscribe(&pattern, |_, _, _: &InputEvent, cx| cx.notify());
        Page {
            input: cx.new(|cx| InputState::new(window, cx).placeholder("Name or glob")),
            pattern,
            original: None,
            _change: change,
            children: cx.new(|cx| {
                InputState::new(window, cx).placeholder("Child suffixes, e.g. .js.map, .min.js")
            }),
            scope: Workspace::get(cx).scope().id().clone(),
            busy: false,
            error: None,
            _settings: cx.observe(&Settings::global(cx), |_, _, cx| cx.notify()),
            _workspace: Workspace::observe(cx, |_: &mut Page, cx| cx.notify()),
        }
    })
    .into()
}

pub fn hide(scope: &Scope, name: String, cx: &mut App) {
    let done = scope.edit_file_settings(cx, FileSettingsEdit::HideName(name.clone()));
    let scope = scope.id().clone();
    kernel::spawn(cx, async move |cx| {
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
    kernel::spawn(cx, async move |cx| {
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
    original: Option<String>,
    _change: Subscription,
    scope: ScopeId,
    busy: bool,
    error: Option<(&'static str, String)>,
    _settings: Subscription,
    _workspace: Subscription,
}

impl Page {
    fn clear_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.original = None;
        if matches!(self.error, Some((NESTING, _))) {
            self.error = None;
        }
        for field in [&self.pattern, &self.children] {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    fn write(
        &mut self,
        at: &'static str,
        edit: FileSettingsEdit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = Workspace::get(cx).scope();
        if self.busy || scope.id() != &self.scope {
            return;
        }
        let clear_rule = matches!(&edit, FileSettingsEdit::ChangeNesting { .. });
        let done = scope.edit_file_settings(cx, edit);
        let scope = self.scope.clone();
        self.busy = true;
        self.error = None;
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let error = edit_error(done.await);
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                if this.scope == scope {
                    if error.is_none() && clear_rule {
                        this.clear_rule(window, cx);
                    }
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
        let label = match &self.original {
            Some(original) if original != self.pattern.read(cx).value().trim() => "Rename rule",
            Some(_) => "Save rule",
            None => "Create rule",
        };
        let save = ui::button("files.nesting.save", label, cx)
            .min_w(theme::files::rule_button_min())
            .justify_center()
            .role(Role::Button)
            .aria_label(label)
            .map(|b| match !self.busy {
                true => b.on_hint_click(cx.listener(|this, _: &ClickEvent, window, cx| {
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
                        FileSettingsEdit::ChangeNesting {
                            original: this.original.clone(),
                            pattern,
                            children,
                        },
                        window,
                        cx,
                    );
                })),
                false => b.opacity(0.5),
            });
        let actions = self
            .original
            .as_ref()
            .map(|_| {
                button(
                    "files.nesting.new",
                    "New rule",
                    !self.busy,
                    cx,
                    |this, window, cx| this.clear_rule(window, cx),
                )
                .into_any_element()
            })
            .into_iter()
            .chain([ui::disabled(save, self.busy)
                .test_support()
                .into_any_element()]);
        let add = item_actions(
            item(
                div()
                    .flex()
                    .min_w_0()
                    .gap(ui::GAP)
                    .child(
                        div()
                            .flex_1()
                            .min_w(theme::files::RULE_INPUT_MIN)
                            .child(ui::input(&self.pattern, cx).id("files.nesting.pattern")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(theme::files::RULE_INPUT_MIN)
                            .child(ui::input(&self.children, cx).id("files.nesting.children")),
                    ),
                None,
                cx,
            ),
            actions,
        );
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
                        this.original = Some(edit.clone());
                        this.error = None;
                        this.pattern
                            .update(cx, |input, cx| input.set_value(&edit, window, cx));
                        this.children
                            .update(cx, |input, cx| input.set_value(&children, window, cx));
                        cx.notify();
                    },
                ))
                .child(button(
                    ("files.nesting.remove", i),
                    "Remove",
                    !self.busy,
                    cx,
                    move |this, window, cx| {
                        let pattern = remove.clone();
                        this.write(
                            NESTING,
                            FileSettingsEdit::Nesting {
                                pattern,
                                children: None,
                            },
                            window,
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
                .w_full()
                .max_w(theme::files::hidden_input_max())
                .child(ui::input(&self.input, cx).id("files.hidden.input")),
            None,
            cx,
        )
        .child(button(
            "files.hidden.add",
            "Add",
            !self.busy,
            cx,
            |this, window, cx| {
                let name = this.input.read(cx).value().trim().to_string();
                this.error = files::rule(&name).err().map(|e| (HIDDEN, e.to_string()));
                if this.error.is_none() && !name.is_empty() {
                    this.write(
                        HIDDEN,
                        FileSettingsEdit::Hidden {
                            pattern: name,
                            add: true,
                        },
                        window,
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
            item(shown, None, cx)
                .id(SharedString::from(format!("files.hidden.row.{i}")))
                .test_support()
                .child(button(
                    SharedString::from(format!("files.hidden.remove.{i}")),
                    "Show again",
                    !self.busy,
                    cx,
                    move |this, window, cx| {
                        this.write(
                            HIDDEN,
                            FileSettingsEdit::Hidden {
                                pattern: name.clone(),
                                add: false,
                            },
                            window,
                            cx,
                        );
                    },
                ))
        });
        let rows = hidden
            .map(IntoElement::into_any_element)
            .chain([add.into_any_element()]);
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
            Some("Hidden in every repository"),
            Some(about.into()),
            rows,
            cx,
        ))
        .child(self.nesting(cx))
    }
}
