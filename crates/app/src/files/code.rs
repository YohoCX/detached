//! The viewer's editor, and the languages it colors.

use std::sync::Once;

use detached_core::drafts::Draft;
use detached_core::git::diff::{format_text, text_version};
use detached_core::types::Content;
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::component::diff::{Diff, DiffFile, DiffMode, DiffState};
use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position, RopeExt};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, RenderOnce, Role, Stateful, StatefulInteractiveElement, Styled,
    Subscription, Task, Window, div, point, px,
};

use super::content::{self, Loaded, TabContent};
use crate::dock::ViewPosition;
use crate::keymap;
use crate::ui::key_hints::HintClick;
use crate::ui::{self, theme};
use crate::util::base_name;
use kernel::activity::Activity;
use kernel::blocking;
use kernel::calls::{FileSource, Scope, TextWrite, WriteOutcome};
use kernel::resource::Resource;

const SAVE_CONFLICT: &str =
    "The file changed on disk. Choose which version to keep in the file tab.";

pub(super) struct Code {
    editor: Entity<EditorState>,
    /// A line to center once the editor is laid out.
    center: Option<u32>,
    restored: Option<ViewPosition>,
    file: Option<(Scope, FileSource)>,
    editable: bool,
    dirty: bool,
    saving: bool,
    kept: Option<Draft>,
    disk: Option<String>,
    external: Option<Option<String>>,
    compare: Option<Entity<DiffState>>,
    _compare: Task<()>,
    reload_requested: bool,
    _change: Subscription,
}

impl Code {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx));
        let change = cx.subscribe(&editor, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) && this.editable {
                this.reload_requested = false;
                this.dirty = true;
                cx.notify();
            }
        });
        Code {
            editor,
            center: None,
            restored: None,
            file: None,
            editable: false,
            dirty: false,
            saving: false,
            kept: None,
            disk: None,
            external: None,
            compare: None,
            _compare: Task::ready(()),
            reload_requested: false,
            _change: change,
        }
    }

    pub(super) fn set_file(&mut self, file: Option<(Scope, FileSource)>) {
        if file.is_none() {
            self.reload_requested = false;
            self.compare = None;
        }
        self.file = file;
    }

    pub(super) fn set_editable(&mut self, editable: bool, cx: &mut Context<Self>) {
        self.editable = editable;
        cx.notify();
    }

    pub(super) fn unsaved(&self) -> bool {
        self.dirty || self.saving
    }

    pub(super) fn draft(&self, cx: &App) -> Option<Draft> {
        self.dirty.then(|| Draft {
            text: self.text(cx),
            base: self.disk.clone(),
        })
    }

    fn draft_key(&self) -> Option<detached_core::drafts::Key> {
        let (scope, source) = self.file.as_ref()?;
        Some(scope.id().draft_key(source.draft_path()?))
    }

    fn remove_draft(&mut self, cx: &App) -> Task<()> {
        let (Some(key), Some(draft)) = (self.draft_key(), self.kept.take()) else {
            return Task::ready(());
        };
        let data_dir = kernel::core(cx).data_dir.clone();
        blocking::run(cx, move || key.remove(&data_dir, &draft))
    }

    pub(super) fn discard(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.reload_requested = false;
        if !self.dirty {
            return Task::ready(());
        }
        self.dirty = false;
        self.compare = None;
        let removed = self.remove_draft(cx);
        cx.notify();
        removed
    }

    pub(super) fn save(
        &mut self,
        resource: Entity<Resource<TabContent>>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.saving || self.reload_requested {
            return Task::ready(false);
        }
        if !self.dirty {
            return Task::ready(true);
        }
        let Some((scope, source)) = self.file.clone() else {
            return Task::ready(false);
        };
        if self.external.is_some() {
            say_save_error(SAVE_CONFLICT, cx);
            return Task::ready(false);
        }
        self.saving = true;
        let text = self.text(cx);
        let base = self.disk.as_deref().map(text_version);
        let write = scope.save_file(cx, source, text.clone(), base);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = write.await;
            let update = this.update(cx, |c, cx| {
                if matches!(&result, WriteOutcome::Confirmed(_)) {
                    resource.update(cx, |r, cx| {
                        // A read started before the save can still report the old version.
                        if r.loading() {
                            r.refresh(cx);
                        }
                    });
                }
                c.saving = false;
                let result = match result {
                    WriteOutcome::Confirmed(TextWrite::Saved(written)) => {
                        let current = c.text(cx);
                        c.dirty = current != text && current != written;
                        c.disk = Some(written);
                        c.external = None;
                        c.compare = None;
                        Ok(())
                    }
                    WriteOutcome::Confirmed(TextWrite::Conflict(current)) => {
                        c.dirty = true;
                        c.external = Some(current);
                        Err(SAVE_CONFLICT.into())
                    }
                    WriteOutcome::Refused(e) => Err(e.to_string()),
                    WriteOutcome::Unknown => Err("The host did not confirm the save.".into()),
                };
                if let Err(e) = &result {
                    say_save_error(e, cx);
                }
                cx.notify();
                (result.is_ok() && !c.dirty).then(|| c.remove_draft(cx))
            });
            if let Ok(Some(remove)) = update {
                remove.await;
                return this.read_with(cx, |c, _| !c.unsaved()).unwrap_or(false);
            }
            false
        })
    }

    pub(super) fn tab_value(
        &mut self,
        resource: &Entity<Resource<TabContent>>,
        scope: &Scope,
        cx: &mut Context<Self>,
    ) -> Option<TabContent> {
        let resource = resource.read(cx);
        let value = content::tab_value(resource, scope)?;
        if self.reload_requested
            && (resource.error.is_some()
                || !matches!(
                    value.content,
                    Ok(Loaded::File(
                        Content::Text { .. } | Content::Conflicted { .. } | Content::Missing
                    ))
                ))
        {
            self.reload_requested = false;
            Activity::global(cx).update(cx, |a, cx| {
                a.say(
                    "Could not reload the file. Your draft is still open.",
                    true,
                    cx,
                )
            });
            cx.notify();
            return None;
        }
        Some(value)
    }

    fn matches_disk(&self, text: &str, base: Option<&str>, disk: Option<&str>) -> bool {
        disk.is_some_and(|disk| {
            disk == text
                || (self
                    .file
                    .as_ref()
                    .is_some_and(|(scope, _)| !scope.id().is_local())
                    && disk == format_text(base.unwrap_or_default(), text))
        })
    }

    pub(super) fn set_draft(
        &mut self,
        path: &str,
        observed: Option<Option<&str>>,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.kept = Some(draft.clone());
        if let Some(Some(disk)) = observed
            && self.matches_disk(&draft.text, draft.base.as_deref(), Some(disk))
        {
            self.set(path, Some(disk), false, window, cx);
            self.remove_draft(cx).detach();
            return;
        }
        self.external = observed
            .filter(|&disk| disk != draft.base.as_deref())
            .map(|disk| disk.map(String::from));
        self.disk = draft.base;
        self.dirty = true;
        let lang = language_for(path);
        self.editor.update(cx, |e, cx| {
            if e.language_name() != lang {
                e.set_highlighter(lang, cx);
            }
            e.set_value(draft.text, window, cx);
        });
        cx.notify();
    }

    pub(super) fn set(
        &mut self,
        path: &str,
        text: Option<&str>,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A deletion or recreation needs the choice that describes it.
        let reload = std::mem::take(&mut self.reload_requested)
            && self
                .external
                .as_ref()
                .is_some_and(|disk| disk.is_some() == text.is_some());
        if self.dirty {
            if !reload && !self.matches_disk(&self.text(cx), self.disk.as_deref(), text) {
                self.external = (text != self.disk.as_deref()).then(|| text.map(String::from));
                if self.external.as_ref().is_none_or(Option::is_none) {
                    self.compare = None;
                } else if self.compare.is_some() {
                    self.load_compare(cx);
                }
                cx.notify();
                return;
            }
            self.dirty = false;
            self.remove_draft(cx).detach();
            cx.notify();
        }
        self.disk = text.map(String::from);
        self.external = None;
        self.compare = None;
        let text = text.unwrap_or_default();
        let lang = language_for(path);
        self.editor.update(cx, |e, cx| {
            if e.language_name() != lang {
                e.set_highlighter(lang, cx);
            }
            if *e.text() == text {
                return;
            }
            let (at, scroll) = (e.cursor_position(), e.scroll_offset());
            e.set_value(text.to_string(), window, cx);
            if keep && !reload {
                let i = e.text().position_to_offset(&at);
                e.set_selected_range(i..i, cx);
                e.set_scroll_offset(scroll, cx);
            }
        });
    }

    pub(super) fn reveal(
        &mut self,
        line: u32,
        col: u32,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = Position::new(line.saturating_sub(1), col.saturating_sub(1));
        self.editor.update(cx, |e, cx| {
            if focus {
                e.set_cursor_position(at, window, cx);
            } else {
                let offset = e.text().position_to_offset(&at);
                e.set_selected_range(offset..offset, cx);
            }
        });
        self.center = Some(line.max(1));
        self.restored = None;
        cx.notify();
    }

    pub(super) fn position(&self, cx: &App) -> ViewPosition {
        if let Some(at) = self.restored {
            return at;
        }
        let e = self.editor.read(cx);
        let at = e.cursor_position();
        let scroll = e.scroll_offset();
        ViewPosition {
            line: at.line,
            column: at.character,
            x: scroll.x.as_f32(),
            y: scroll.y.as_f32(),
        }
    }

    pub(super) fn restore(&mut self, at: ViewPosition, cx: &mut Context<Self>) {
        self.center = None;
        self.restored = Some(at);
        cx.notify();
    }

    pub(super) fn text(&self, cx: &App) -> String {
        self.editor.read(cx).text().to_string()
    }

    pub(super) fn line_history(&self, revision: String, cx: &App) -> detached_core::types::LogRefs {
        let editor = self.editor.read(cx);
        let text = editor.text();
        let range = editor.selected_range();
        let start = text.offset_to_position(range.start).line + 1;
        let end = text.offset_to_position(range.end);
        let end = end.line + u32::from(range.is_empty() || end.character > 0);
        detached_core::types::LogRefs::Lines {
            revision,
            start,
            end,
            text_version: text_version(&text.to_string().replace("\r\n", "\n")),
        }
    }

    pub(super) fn input_focus(&self, cx: &App) -> gpui_kit::FocusHandle {
        match &self.compare {
            Some(diff) => diff.read(cx).focus_handle(cx),
            None => self.editor.read(cx).focus_handle(cx),
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        match &self.compare {
            Some(diff) => window.focus(&diff.focus_handle(cx), cx),
            None => self.editor.update(cx, |e, cx| e.focus(window, cx)),
        }
    }

    pub(super) fn save_button(
        code: &Entity<Self>,
        resource: &Entity<Resource<TabContent>>,
        window: &Window,
        cx: &App,
    ) -> Option<ObservedElement<Stateful<Div>>> {
        let state = code.read(cx);
        if !state.editable || !state.dirty || state.saving || state.reload_requested {
            return None;
        }
        let resource = resource.clone();
        Some(
            ui::button("file.save", "Save", cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Save")
                .on_hint_click(window.listener_for(code, move |c, _, _, cx| {
                    c.save(resource.clone(), cx).detach();
                })),
        )
    }

    fn toggle_compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.compare.take().is_some() {
            self._compare = Task::ready(());
            self.focus(window, cx);
            cx.notify();
            return;
        }
        self.load_compare(cx);
        self.focus(window, cx);
    }

    fn load_compare(&mut self, cx: &mut Context<Self>) {
        let Some(Some(disk)) = self.external.clone() else {
            self.compare = None;
            return;
        };
        let draft = self.text(cx);
        let path = match self.file.as_ref().map(|(_, s)| s) {
            Some(FileSource::Repo { path, .. }) | Some(FileSource::Loose(path)) => path.clone(),
            None => String::from("file"),
        };
        let lang = language_for(&path);
        let state = self.compare.get_or_insert_with(|| {
            cx.new(|cx| {
                DiffState::new([], cx)
                    .with_context_lines(None)
                    .with_mode(DiffMode::Split)
            })
        });
        let target = state.clone();
        let job = blocking::run(cx, move || {
            let patch = detached_core::git::patch::unified(&path, &path, Some(&disk), Some(&draft));
            DiffFile::parse(&patch)
                .map(|files| {
                    files
                        .into_iter()
                        .map(|f| f.with_language(lang))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        });
        self._compare = cx.spawn(async move |this, cx| {
            let files = job.await;
            let _ = this.update(cx, |c, cx| {
                if c.compare.as_ref() == Some(&target) {
                    target.update(cx, |s, cx| s.set_files(files, cx));
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    pub(super) fn conflict_bar(
        code: &Entity<Self>,
        resource: &Entity<Resource<TabContent>>,
        window: &Window,
        cx: &App,
    ) -> Option<ObservedElement<Stateful<Div>>> {
        let state = code.read(cx);
        if !state.editable || state.saving {
            return None;
        }
        let disk = state.external.as_ref()?;
        let (title, detail, reload_label) = if disk.is_some() {
            (
                "File changed on disk",
                "Reload replaces your unsaved draft with the latest disk version. Keep the draft to overwrite the file on your next Save.",
                "Reload from disk",
            )
        } else {
            (
                "File deleted on disk",
                "Discard your unsaved draft to accept the deletion. Keep the draft to recreate the file on your next Save.",
                "Discard draft",
            )
        };
        let t = theme(cx);
        let bar = div()
            .id("code.changed")
            .test_support()
            .aria_label(title)
            .flex()
            .flex_col()
            .flex_none()
            .gap(ui::space::XS)
            .px(ui::space::XL)
            .py(ui::space::SM)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(ui::space::SM)
                    .child(ui::signal_dot(ui::Signal::Wait, cx))
                    .child(title),
            );
        if state.reload_requested {
            return Some(bar.child("Reading the disk version…"));
        }
        let keep = ui::primary_button("code.keep", "Keep draft", cx)
            .test_support()
            .role(Role::Button)
            .aria_label("Keep draft")
            .on_hint_click(window.listener_for(code, |c, _, window, cx| {
                if let Some(disk) = c.external.take() {
                    c.disk = disk;
                    if c.compare.take().is_some() {
                        c.focus(window, cx);
                    }
                    cx.notify();
                }
            }));
        let compare = disk.as_ref().map(|_| {
            let label = if state.compare.is_some() {
                "Hide diff"
            } else {
                "Compare"
            };
            ui::button("code.compare", label, cx)
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .on_hint_click(window.listener_for(code, |c, _, window, cx| {
                    c.toggle_compare(window, cx);
                }))
        });
        let resource = resource.clone();
        let reload = ui::button("code.reload", reload_label, cx)
            .test_support()
            .role(Role::Button)
            .aria_label(reload_label)
            .on_hint_click(window.listener_for(code, move |c, _, window, cx| {
                if c.external.is_some() {
                    c.reload_requested = true;
                    if c.compare.take().is_some() {
                        c.focus(window, cx);
                    }
                    resource.update(cx, |r, cx| r.refresh(cx));
                    cx.notify();
                }
            }));
        Some(
            bar.child(
                div()
                    .text_size(ui::text::small())
                    .text_color(t.muted)
                    .child(detail),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(ui::space::SM)
                    .child(keep)
                    .children(compare)
                    .child(reload),
            ),
        )
    }
}

fn say_save_error(error: &str, cx: &mut App) {
    Activity::global(cx).update(cx, |a, cx| {
        a.say(format!("Could not save: {error}"), true, cx)
    });
}

impl Render for Code {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(at) = self.restored
            && self.editor.read(cx).line_height().is_some()
        {
            self.restored = None;
            self.editor.update(cx, |e, cx| {
                let i = e
                    .text()
                    .position_to_offset(&Position::new(at.line, at.column));
                e.set_selected_range(i..i, cx);
                e.set_scroll_offset(point(px(at.x), px(at.y)), cx);
            });
        } else if self.restored.is_some() {
            window.request_animation_frame();
        }
        if let Some(line) = self.center {
            let e = self.editor.read(cx);
            // The kit scrolls the cursor just into view; Monaco centered it.
            match e.line_height() {
                Some(h) => {
                    let view = e.input_bounds().size.height;
                    let top = (h * (line - 1) as f32 - (view - h) / 2.).max(px(0.));
                    let x = e.scroll_offset().x;
                    self.editor
                        .update(cx, |e, cx| e.set_scroll_offset(point(x, -top), cx));
                    self.center = None;
                }
                None => window.request_animation_frame(),
            }
        }
        if let Some(diff) = &self.compare {
            let t = theme(cx);
            let body = window.with_rem_size(Some(ui::text::body()), |window| {
                Diff::new(diff)
                    .header_visible(false)
                    .soft_wrap(true)
                    .bg(t.code)
                    .border_0()
                    .render(window, cx)
                    .into_any_element()
            });
            return div()
                .id("code.diff")
                .test_support()
                .aria_label("Disk ↔ Draft")
                .flex()
                .flex_col()
                .size_full()
                .child(
                    div()
                        .flex_none()
                        .px(ui::space::XL)
                        .py(ui::space::XS)
                        .border_b_1()
                        .border_color(t.line)
                        .text_size(ui::text::small())
                        .text_color(t.muted)
                        .child("Disk ↔ Draft"),
                )
                .child(div().flex_1().min_h_0().child(body))
                .into_any_element();
        }
        div()
            .id("viewer.code")
            .key_context(keymap::VIEWER)
            .flex()
            .flex_col()
            .size_full()
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.editor)
                        .readonly(!self.editable)
                        .bordered(false)
                        .h_full(),
                ),
            )
            .into_any_element()
    }
}

/// Monaco's languages the kit has a grammar for, by lower-cased file name.
const NAMES: &[(&str, &str)] = &[("dockerfile", "dockerfile"), ("jakefile", "javascript")];

/// By extension; `.svelte`, `.vue` and `.astro` as HTML.
const EXTENSIONS: &[(&str, &[&str])] = &[
    ("bash", &[".sh", ".bash"]),
    ("c", &[".c", ".h"]),
    ("cpp", &[".cpp", ".cc", ".cxx", ".hpp", ".hh", ".hxx"]),
    ("csharp", &[".cs", ".csx", ".cake"]),
    ("css", &[".css", ".scss"]),
    ("dockerfile", &[".dockerfile"]),
    ("go", &[".go"]),
    ("graphql", &[".graphql", ".gql"]),
    (
        "html",
        &[
            ".html", ".htm", ".shtml", ".xhtml", ".mdoc", ".jsp", ".asp", ".aspx", ".jshtm",
            ".svelte", ".vue", ".astro",
        ],
    ),
    ("java", &[".java", ".jav"]),
    ("javascript", &[".js", ".es6", ".jsx", ".mjs", ".cjs"]),
    (
        "json",
        &[
            ".json",
            ".bowerrc",
            ".jshintrc",
            ".jscsrc",
            ".eslintrc",
            ".babelrc",
            ".har",
        ],
    ),
    ("lua", &[".lua"]),
    (
        "markdown",
        &[
            ".md",
            ".markdown",
            ".mdown",
            ".mkdn",
            ".mkd",
            ".mdwn",
            ".mdtxt",
            ".mdtext",
        ],
    ),
    ("php", &[".php", ".php4", ".php5", ".phtml", ".ctp"]),
    ("proto", &[".proto"]),
    ("python", &[".py", ".rpy", ".pyw", ".cpy", ".gyp", ".gypi"]),
    ("rust", &[".rs", ".rlib"]),
    ("sql", &[".sql"]),
    ("tsx", &[".tsx"]),
    ("typescript", &[".ts", ".cts", ".mts"]),
    ("yaml", &[".yaml", ".yml"]),
];

/// The kit's name for `path`'s language: by file name, then by the last extension (none when the
/// name starts with the dot), else plain text.
pub(crate) fn language_for(path: &str) -> &'static str {
    static DOCKERFILE: Once = Once::new();
    DOCKERFILE.call_once(register_dockerfile);
    let name = base_name(path).to_lowercase();
    let ext = name.rfind('.').filter(|&i| i > 0).map(|i| &name[i..]);
    let by_ext = || {
        let ext = ext?;
        EXTENSIONS.iter().find(|(_, exts)| exts.contains(&ext))
    };
    NAMES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, lang)| *lang)
        .or_else(|| by_ext().map(|(lang, _)| *lang))
        .unwrap_or("plaintext")
}

/// Monaco's aliases that are neither a name above nor an extension.
const ALIASES: &[(&str, &str)] = &[("shell", "bash"), ("c++", "cpp"), ("c#", "csharp")];

/// A code fence's language as the kit names it: by name, alias or extension; None for plain text.
pub(super) fn fence_language(tag: &str) -> Option<&'static str> {
    let tag = tag.to_lowercase();
    let lang = EXTENSIONS
        .iter()
        .map(|(lang, _)| *lang)
        .find(|lang| *lang == tag)
        .or_else(|| ALIASES.iter().find(|(a, _)| *a == tag).map(|(_, l)| *l))
        .unwrap_or_else(|| language_for(&format!("x.{tag}")));
    (lang != "plaintext").then_some(lang)
}

/// The kit ships no Dockerfile grammar.
fn register_dockerfile() {
    use tree_sitter_containerfile as ts;
    let config = LanguageConfig::new(
        "dockerfile",
        ts::LANGUAGE.into(),
        vec!["bash".into(), "json".into()],
        ts::HIGHLIGHTS_QUERY,
        ts::INJECTIONS_QUERY,
        "",
    );
    LanguageRegistry::singleton().register("dockerfile", &config);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_file_names_then_extensions_then_plaintext() {
        assert_eq!(language_for("src/App.ts"), "typescript");
        assert_eq!(language_for("docker/Dockerfile"), "dockerfile");
        assert_eq!(language_for("App.svelte"), "html");
        assert_eq!(language_for(".env"), "plaintext");
        assert_eq!(language_for("lib/x.MJS"), "javascript");
        assert!(
            LanguageRegistry::singleton()
                .language("dockerfile")
                .is_some()
        );
    }
}
