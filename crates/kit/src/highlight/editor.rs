// Moved from gpui-component 0.9.0, `highlighter/input_adapter.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! Highlighting for gpui-base's editor: at once while that takes no time, in the background
//! otherwise.

use std::{
    ops::Range,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use gpui_kit::{
    Context, SharedString, Task, Window,
    base::input::{
        self, EditorState, FoldRange, HighlightStyleResolver, InputHighlighter,
        InputHighlighterFactory, Rope,
    },
};
use tree_sitter::{InputEdit, Node, Point, Tree};

use super::{Language, Styles, Syntax, grammar::Pace, syntax::AT_ONCE};

const AT_ONCE_BYTES: usize = 256 * 1024;
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Give it to an `EditorState`, whose language is then a `Language`'s name.
pub fn factory() -> InputHighlighterFactory {
    Rc::new(make)
}

pub(crate) fn make(tag: &str) -> Option<Box<dyn InputHighlighter>> {
    let language = Language::of_tag(tag)?;
    Some(Box::new(Highlighter {
        syntax: Rc::new(Syntax::new(language).into()),
        parse: None,
    }))
}

struct Highlighter {
    syntax: Rc<std::cell::RefCell<Syntax>>,
    parse: Option<Task<()>>,
}

struct CancelOnDrop(Arc<AtomicBool>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

impl Highlighter {
    fn change(
        &mut self,
        edits: &[InputEdit],
        text: &Rope,
        folding: bool,
        window: &Window,
        cx: &mut Context<EditorState>,
    ) {
        let mut syntax = self.syntax.borrow_mut();
        syntax.edit(edits, text);
        self.parse = None;
        if text.len() <= AT_ONCE_BYTES
            && let Some(parsed) = syntax.parsed(&Pace::Until(Instant::now() + AT_ONCE))
        {
            *syntax = parsed;
            return;
        }
        let debounce = syntax.tree.is_some().then_some(DEBOUNCE);
        let old = syntax.clone();
        let syntax = self.syntax.clone();
        self.parse = Some(cx.spawn_in(window, async move |editor, cx| {
            let cancelled = Arc::new(AtomicBool::new(false));
            let _guard = CancelOnDrop(cancelled.clone());
            if let Some(debounce) = debounce {
                cx.background_executor().timer(debounce).await;
            }
            let parse = cx.background_executor().spawn(async move {
                let parsed = old.parsed(&Pace::Unless(&cancelled))?;
                let whole = 0..usize::MAX;
                let folds = folding.then(|| folds(parsed.tree.as_ref(), &whole));
                Some((parsed, folds.unwrap_or_default()))
            });
            if let Some((parsed, folds)) = parse.await {
                syntax.replace(parsed);
                let _ = editor.update(cx, |editor, cx| {
                    editor.apply_highlighter_fold_candidates(folds, cx)
                });
            }
        }));
    }
}

impl InputHighlighter for Highlighter {
    fn language(&self) -> SharedString {
        self.syntax.borrow().language.name.into()
    }

    fn update(
        &mut self,
        edit: Option<input::InputEdit>,
        text: &Rope,
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        let edit = edit.as_ref().map(to_tree_sitter);
        self.change(edit.as_slice(), text, folding, window, cx);
    }

    fn update_batch(
        &mut self,
        edits: &[(input::InputEdit, Rope)],
        folding: bool,
        window: &mut Window,
        cx: &mut Context<EditorState>,
    ) {
        if let Some((_, text)) = edits.last() {
            let edits: Vec<_> = edits.iter().map(|(edit, _)| to_tree_sitter(edit)).collect();
            self.change(&edits, text, folding, window, cx);
        }
    }

    fn styles(&self, range: &Range<usize>, colors: &dyn HighlightStyleResolver) -> Styles {
        self.syntax.borrow().styles(range.clone(), colors)
    }

    fn fold_ranges(&self, text: &Rope) -> Vec<FoldRange> {
        self.fold_ranges_for_edit(0..usize::MAX, text)
    }

    fn fold_ranges_for_edit(&self, range: Range<usize>, _: &Rope) -> Vec<FoldRange> {
        folds(self.syntax.borrow().tree.as_ref(), &range)
    }
}

fn to_tree_sitter(edit: &input::InputEdit) -> InputEdit {
    let point = |p: input::Point| Point::new(p.row, p.column);
    InputEdit {
        start_byte: edit.start_byte,
        old_end_byte: edit.old_end_byte,
        new_end_byte: edit.new_end_byte,
        start_position: point(edit.start_position),
        old_end_position: point(edit.old_end_position),
        new_end_position: point(edit.new_end_position),
    }
}

/// The parts of three lines and more that `bytes` touch, one per first line.
fn folds(tree: Option<&Tree>, bytes: &Range<usize>) -> Vec<FoldRange> {
    fn collect(parent: Node, bytes: &Range<usize>, folds: &mut Vec<FoldRange>) {
        for node in parent.named_children(&mut parent.walk()) {
            let (start, end) = (node.start_position().row, node.end_position().row);
            if node.end_byte() > bytes.start && node.start_byte() < bytes.end && end >= start + 2 {
                folds.push(FoldRange::new(start, end));
                collect(node, bytes, folds);
            }
        }
    }
    let mut folds = Vec::new();
    if let Some(tree) = tree {
        collect(tree.root_node(), bytes, &mut folds);
    }
    folds.sort_by_key(|fold| fold.start_line);
    folds.dedup_by_key(|fold| fold.start_line);
    folds
}
