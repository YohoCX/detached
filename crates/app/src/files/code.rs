//! The viewer's editor, and the languages it colors.

use std::sync::Once;

use detached_core::drafts::Draft;
use detached_core::git::diff::{format_text, text_version};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position, RopeExt};
use gpui_kit::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div, point, px,
};

use super::content::TabContent;
use crate::dock::ViewPosition;
use crate::keymap;
use crate::ui::key_hints::HintClick;
use crate::ui::{self, theme};
use crate::util::base_name;
use kernel::activity::Activity;
use kernel::blocking;
use kernel::calls::{FileSource, Scope, TextWrite, WriteOutcome};
use kernel::resource::Resource;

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
    _change: Subscription,
}

impl Code {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx));
        let change = cx.subscribe(&editor, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) && this.editable {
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
            _change: change,
        }
    }

    pub(super) fn set_file(&mut self, file: Option<(Scope, FileSource)>) {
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
        if !self.dirty {
            return Task::ready(());
        }
        self.dirty = false;
        let removed = self.remove_draft(cx);
        cx.notify();
        removed
    }

    pub(super) fn save(
        &mut self,
        resource: Entity<Resource<TabContent>>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if self.saving {
            return Task::ready(false);
        }
        if !self.dirty {
            return Task::ready(true);
        }
        let Some((scope, source)) = self.file.clone() else {
            return Task::ready(false);
        };
        let remote = !scope.id().is_local();
        if remote && self.external.is_some() {
            say_save_error("The host file changed. Choose Reload or Keep mine.", cx);
            return Task::ready(false);
        }
        self.saving = true;
        let text = self.text(cx);
        let base = self.disk.as_deref().filter(|_| remote).map(text_version);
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
                        Ok(())
                    }
                    WriteOutcome::Confirmed(TextWrite::Conflict(current)) => {
                        c.external = Some(current);
                        Err("The host file changed. Choose Reload or Keep mine.".into())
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
        if self.dirty {
            if !self.matches_disk(&self.text(cx), self.disk.as_deref(), text) {
                self.external = (text != self.disk.as_deref()).then(|| text.map(String::from));
                cx.notify();
                return;
            }
            self.dirty = false;
            self.remove_draft(cx).detach();
            cx.notify();
        }
        self.disk = text.map(String::from);
        self.external = None;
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
            if keep {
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

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        self.editor.update(cx, |e, cx| e.focus(window, cx));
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
        let bar = (!self.saving && self.external.is_some()).then(|| {
            let t = theme(cx);
            let text = "Changed on disk";
            let reload = ui::button("code.reload", "Reload", cx)
                .test_support()
                .on_hint_click(cx.listener(|this, _, window, cx| {
                    let disk = this.external.take().flatten();
                    let text = disk.clone().unwrap_or_default();
                    this.editor
                        .update(cx, |e, cx| e.set_value(text, window, cx));
                    (this.dirty, this.disk) = (false, disk);
                    this.remove_draft(cx).detach();
                    cx.notify();
                }));
            let keep = ui::button("code.keep", "Keep mine", cx)
                .test_support()
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.disk = this.external.take().flatten();
                    cx.notify();
                }));
            div()
                .id("code.changed")
                .test_support()
                .aria_label(text)
                .flex()
                .flex_none()
                .items_center()
                .gap(ui::space::MD)
                .px(ui::space::XL)
                .py(ui::space::SM)
                .bg(t.conflict.opacity(0.14))
                .border_b_1()
                .border_color(t.line)
                .child(div().flex_1().child(text))
                .child(reload)
                .child(keep)
        });
        div()
            .id("viewer.code")
            .key_context(keymap::VIEWER)
            .flex()
            .flex_col()
            .size_full()
            .children(bar)
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.editor)
                        .readonly(!self.editable)
                        .bordered(false)
                        .h_full(),
                ),
            )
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
