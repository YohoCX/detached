//! The viewer's editable code buffer, drafts and disk-conflict diff.

use detached_core::drafts::Draft;
use detached_core::git::diff::{format_text, text_version};
use detached_core::types::Content;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, Focusable, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, point, px,
};
use kit::input::{Position, RopeExt};

use super::content::{self, Loaded, TabContent};
use super::form::Form;
use super::plugin::PluginFile;
use super::result::PaneEvent;
use crate::dock::ViewPosition;
use crate::keymap;
use kernel::blocking;
use kernel::calls::{FileSource, Scope, TextWrite, WriteOutcome};
use kernel::resource::Resource;
use kit::Tone;
use kit::code::{EditorState, code};
use kit::controls::{Button, FieldEvent as InputEvent, Menu, button};
use kit::diff::{File, Mode, State as DiffState, diff};
use kit::highlight::Language;
use kit::patterns::{Banner, banner};
use kit::tokens::radius;

const SAVE_CONFLICT: &str =
    "The file changed on disk. Choose which version to keep in the file tab.";

/// Escape, with nothing left to save.
pub(super) struct Done;

/// Jump to editing this line in the file.
#[derive(Clone, Copy)]
pub(super) struct EditLine(pub u32);

impl EventEmitter<Done> for Code {}
impl EventEmitter<EditLine> for Code {}

pub(super) struct Code {
    editor: Entity<EditorState>,
    /// A line to center once the editor is laid out.
    center: Option<u32>,
    restored: Option<ViewPosition>,
    file: Option<(Scope, FileSource)>,
    /// Whether it can be edited at all.
    editable: bool,
    /// Whether it is in Edit and not in Read, once it was opened.
    edit: Option<bool>,
    dirty: bool,
    saving: bool,
    kept: Option<Draft>,
    disk: Option<String>,
    external: Option<Option<String>>,
    compare: Option<Entity<DiffState>>,
    _compare: Task<()>,
    reload_requested: bool,
    /// Whether the history of its lines can be shown.
    history: bool,
    plugin: Entity<PluginFile>,
    _subs: [Subscription; 4],
}

impl Code {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| EditorState::new(window, cx));
        let plugin = cx.new(|cx| PluginFile::new(editor.clone(), window, cx));
        let change = cx.subscribe(&editor, |this, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                if this.editable {
                    this.reload_requested = false;
                    this.compare_with_disk(cx);
                }
                this.plugin.update(cx, |p, cx| p.text_changed(cx));
                cx.notify();
            }
        });
        let plugin_sub = cx.observe(&plugin, |_, _, cx| cx.notify());
        // What was pressed there is gone.
        let pane = cx.subscribe_in(&plugin, window, |this, _, _: &PaneEvent, window, cx| {
            this.focus(window, cx);
        });
        let edit_line = cx.subscribe(&plugin, |_, _, e: &EditLine, cx| cx.emit(*e));
        Code {
            editor,
            center: None,
            restored: None,
            file: None,
            editable: false,
            edit: None,
            dirty: false,
            saving: false,
            kept: None,
            disk: None,
            external: None,
            compare: None,
            _compare: Task::ready(()),
            reload_requested: false,
            history: false,
            plugin,
            _subs: [change, plugin_sub, pane, edit_line],
        }
    }

    pub(super) fn with_history(self) -> Self {
        Self {
            history: true,
            ..self
        }
    }

    pub(super) fn attach_plugin(
        &mut self,
        scope: Scope,
        path: String,
        repo: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.plugin
            .update(cx, |p, cx| p.attach(scope, path, repo, cx));
    }

    pub(super) fn detach_plugin(&mut self, cx: &mut Context<Self>) {
        self.plugin.update(cx, |p, cx| p.detach(cx));
    }

    pub(super) fn has_plugin_marks(&self, cx: &App) -> bool {
        self.plugin.read(cx).has_marks()
    }

    pub(super) fn run_here(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let reads = !self.editing();
        self.plugin
            .update(cx, |p, cx| p.run_here(reads, window, cx));
    }

    pub(super) fn plugin_controls(&self, cx: &App) -> Vec<AnyElement> {
        PluginFile::head_controls(&self.plugin, cx)
    }

    pub(super) fn plugin_bar(&self, cx: &App) -> Option<Banner> {
        PluginFile::bar(&self.plugin, cx)
    }

    fn sync_wrap(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        let wraps = content::wraps_path(path);
        self.editor
            .update(cx, |editor, cx| editor.set_soft_wrap(wraps, window, cx));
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

    /// Another file comes in the place of this one.
    pub(super) fn leave(&mut self, cx: &mut Context<Self>) {
        self.edit = None;
        self.set_editable(false, cx);
        self.set_file(None);
        self.detach_plugin(cx);
    }

    pub(super) fn editing(&self) -> bool {
        self.editable && self.edit == Some(true)
    }

    /// Decides once what the file is opened in: with a draft or nothing to read yet, in Edit.
    pub(super) fn open(&mut self, edit: bool, cx: &App) {
        let edit = edit || self.dirty || self.editor.read(cx).text().len() == 0;
        self.edit.get_or_insert(edit);
    }

    pub(super) fn set_edit(&mut self, on: bool, cx: &mut Context<Self>) {
        self.edit = Some(on);
        if !on {
            let line = self.line_in_sight(cx);
            self.plugin.update(cx, |p, cx| p.show_line(line, cx));
        }
        cx.notify();
    }

    /// Puts a caret that is out of sight on the first whole line in sight: typing scrolls nothing.
    pub(super) fn bring_caret(&self, cx: &mut Context<Self>) {
        let line = self.line_in_sight(cx) as usize - 1;
        self.editor.update(cx, |e, cx| {
            if e.cursor_position().line as usize != line {
                let (at, scroll) = (e.text().line_start_offset(line), e.scroll_offset());
                e.set_selected_range(at..at, cx);
                e.set_scroll_offset(scroll, cx);
            }
        });
    }

    /// The caret's line, or the first whole one in sight when that is not. Counted from 1.
    pub(super) fn line_in_sight(&self, cx: &App) -> u32 {
        let e = self.editor.read(cx);
        let caret = e.cursor_position().line;
        match e.visible_row_range() {
            Some(rows) if !rows.contains(&(caret as usize)) => {
                (rows.start + 2).min(rows.end) as u32
            }
            _ => caret + 1,
        }
    }

    /// A text equal to the one on disk is not changed and needs no draft.
    fn compare_with_disk(&mut self, cx: &mut Context<Self>) {
        let disk = self.external.as_ref().unwrap_or(&self.disk).as_deref();
        let text = self.editor.read(cx).text();
        self.dirty = disk.is_none_or(|disk| {
            (text.len() != disk.len() || *text != disk)
                && format_text(disk, &text.to_string()) != disk
        });
        if !self.dirty {
            self.disk = self.external.take().unwrap_or_else(|| self.disk.take());
            self.compare = None;
            self.remove_draft(cx).detach();
        }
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
        kernel::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| {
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
                            c.dirty = current != text && format_text(&written, &current) != written;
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
            },
        )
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
            kernel::activity::say(
                "Could not reload the file. Your draft is still open.",
                true,
                cx,
            );
            cx.notify();
            return None;
        }
        Some(value)
    }

    fn matches_disk(text: &str, base: Option<&str>, disk: Option<&str>) -> bool {
        disk.is_some_and(|disk| disk == text || disk == format_text(base.unwrap_or_default(), text))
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
            && Self::matches_disk(&draft.text, draft.base.as_deref(), Some(disk))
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
        self.sync_wrap(path, window, cx);
        let lang = Language::of_path(path).name;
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
            if !reload && !Self::matches_disk(&self.text(cx), self.disk.as_deref(), text) {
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
        self.sync_wrap(path, window, cx);
        let text = text.unwrap_or_default();
        let lang = Language::of_path(path).name;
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
                e.focus(window, cx);
            } else {
                let offset = e.text().position_to_offset(&at);
                e.set_selected_range(offset..offset, cx);
            }
        });
        self.plugin.update(cx, |p, cx| p.show_line(line, cx));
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
        match (&self.compare, self.form(cx)) {
            (Some(diff), _) => diff.read(cx).focus_handle(cx),
            (None, Some(form)) => form.focus_handle(cx),
            (None, None) => self.editor.read(cx).focus_handle(cx),
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.input_focus(cx), cx);
    }

    /// Only while there is something to save.
    pub(super) fn save_button(
        code: &Entity<Self>,
        resource: &Entity<Resource<TabContent>>,
        window: &Window,
        cx: &App,
    ) -> Option<Button> {
        let state = code.read(cx);
        if !state.editable || !state.dirty || state.saving || state.reload_requested {
            return None;
        }
        let resource = resource.clone();
        let save = window.listener_for(code, move |c, _, _, cx| {
            c.save(resource.clone(), cx).detach();
        });
        Some(button("file.save", "Save").main().on_click(save))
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
        let language = Language::of_path(&path);
        let state = self.compare.get_or_insert_with(|| {
            let mode = Mode::Split;
            cx.new(|cx| DiffState::new(mode, cx))
        });
        let target = state.clone();
        let job = blocking::run(cx, move || {
            let patch = detached_core::git::patch::unified(&path, &path, Some(&disk), Some(&draft));
            File::parse(&patch, language)
        });
        self._compare = cx.spawn(async move |this, cx| {
            let file = job.await;
            let _ = this.update(cx, |c, cx| {
                if c.compare.as_ref() == Some(&target)
                    && let Ok(file) = file
                {
                    target.update(cx, |s, cx| s.set_file(file, cx));
                    cx.notify();
                }
            });
        });
        cx.notify();
    }

    /// What to do with a draft whose file was changed on disk.
    pub(super) fn conflict_bar(
        code: &Entity<Self>,
        resource: &Entity<Resource<TabContent>>,
        window: &Window,
        cx: &App,
    ) -> Option<Banner> {
        let state = code.read(cx);
        if !state.editable || state.saving {
            return None;
        }
        let disk = state.external.as_ref()?;
        let (words, keep_tip, reload, reload_tip) = match disk {
            Some(_) => (
                "The file changed on disk while you edited it.",
                "Your next Save writes your text over the one on disk",
                "Take the one on disk",
                "Your text is dropped",
            ),
            None => (
                "The file was deleted on disk while you edited it.",
                "Your next Save writes the file again",
                "Drop my text",
                "The file stays deleted",
            ),
        };
        let bar = banner("code.changed", words).tone(Tone::Waits);
        if state.reload_requested {
            return Some(banner("code.changed", "Reading the file on disk…"));
        }
        let keep = window.listener_for(code, |c, _, window, cx| {
            if let Some(disk) = c.external.take() {
                c.disk = disk;
                c.compare = None;
                c.focus(window, cx);
                cx.notify();
            }
        });
        let compare = window.listener_for(code, |c, _, window, cx| c.toggle_compare(window, cx));
        let compare_words = match state.compare {
            Some(_) => "Back to my text",
            None => "Compare",
        };
        let resource = resource.clone();
        let take = window.listener_for(code, move |c, _, window, cx| {
            if c.external.is_some() {
                c.reload_requested = true;
                c.compare = None;
                c.focus(window, cx);
                resource.update(cx, |r, cx| r.refresh(cx));
                cx.notify();
            }
        });
        let bar = match disk {
            Some(_) => bar.button(button("code.compare", compare_words).on_click(compare)),
            None => bar,
        };
        Some(
            bar.button(button("code.reload", reload).tip(reload_tip).on_click(take))
                .button(
                    button("code.keep", "Keep mine")
                        .main()
                        .tip(keep_tip)
                        .on_click(keep),
                ),
        )
    }
}

impl Code {
    /// The cards of the file, when it is read as such.
    fn form<'a>(&'a self, cx: &'a App) -> Option<&'a Entity<Form>> {
        self.plugin.read(cx).form(cx).filter(|_| !self.editing())
    }

    /// The line of the card at hand.
    pub(super) fn card_line(&self, cx: &App) -> Option<u32> {
        self.form(cx)?.read(cx).line()
    }

    fn text_view(&self, cx: &Context<Self>) -> AnyElement {
        let p = self.plugin.read(cx);
        let (run, press) = (self.plugin.clone(), self.plugin.clone());
        let history = self.history;
        let mut editor = code("Text of the file", &self.editor)
            .editable(self.editing())
            .notes(p.notes())
            .menu(move |menu, cx| {
                let menu = menu.item(keymap::act_item("find.here", "Find", cx));
                let lines = "Show history for selected lines";
                let lines = history.then(|| keymap::act_item("vcs.lineHistory", lines, cx));
                lines.into_iter().fold(menu, Menu::item)
            })
            .on_run(move |line, window, cx| {
                run.update(cx, |p, cx| p.run_mark(line, window, cx));
            });
        if let Some(ask) = p.words(self.editing()) {
            editor = editor.words(ask);
        }
        div()
            .id("viewer.code")
            .test_support()
            .key_context(match p.has_marks() {
                true => keymap::MARKED,
                false => keymap::VIEWER,
            })
            .size_full()
            .min_h_0()
            .on_key_down(cx.listener(|c, e: &KeyDownEvent, _, cx| {
                if e.keystroke.key == "escape" && c.editing() && !c.unsaved() {
                    cx.stop_propagation();
                    cx.emit(Done);
                }
            }))
            // The editor has put its caret there by then.
            .on_mouse_up(MouseButton::Left, move |e, window, cx| {
                if e.modifiers.secondary(cx) {
                    press.update(cx, |p, cx| p.press(e.position, window, cx));
                }
            })
            .child(editor)
            .into_any_element()
    }
}

fn say_save_error(error: &str, cx: &mut App) {
    kernel::activity::say(format!("Could not save: {error}"), true, cx);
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
                    let row = line as usize - 1;
                    let rows = e.display_map().buffer_line_to_display_row_range(row);
                    let row = rows.map_or(row, |rows| rows.start);
                    let top = (h * row as f32 - (view - h) / 2.).max(px(0.));
                    let x = e.scroll_offset().x;
                    self.editor
                        .update(cx, |e, cx| e.set_scroll_offset(point(x, -top), cx));
                    self.center = None;
                }
                None => window.request_animation_frame(),
            }
        }
        let shown = match &self.compare {
            Some(state) => div()
                .id("code.diff")
                .test_support()
                .aria_label("On disk and yours")
                .size_full()
                .min_h_0()
                .child(diff("On disk and yours", state))
                .into_any_element(),
            None => {
                let form = self.form(cx).cloned();
                let view = match form {
                    Some(form) => {
                        // It came in the place of the text that had the keyboard.
                        if self.editor.focus_handle(cx).is_focused(window) {
                            form.focus_handle(cx).focus(window, cx);
                        }
                        form.into_any_element()
                    }
                    None => self.text_view(cx),
                };
                PluginFile::beside(&self.plugin, view, cx)
            }
        };
        div()
            .size_full()
            .min_h_0()
            .rounded(radius::ROW)
            .overflow_hidden()
            .child(shown)
    }
}
