//! The colors of fenced code: at once for what takes no time, once they are ready for the rest.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use futures::channel::mpsc::UnboundedSender;
use gpui_kit::SharedString;
use gpui_kit::base::text::CodeBlock;

use super::Want;
use crate::highlight::{Colors, Language, Styles, Syntax};

/// A block's language and text.
pub(super) type Code = (&'static str, SharedString);

type Painter = Arc<dyn Fn(&CodeBlock) -> Styles + Send + Sync>;

pub(super) struct Paint {
    pub(super) colors: Colors,
    /// Empty for a block whose colors are on their way.
    done: Arc<Mutex<HashMap<Code, Styles>>>,
    pub(super) painter: Painter,
    want: UnboundedSender<Want>,
}

impl Paint {
    pub(super) fn new(colors: Colors, want: UnboundedSender<Want>) -> Self {
        let done = Arc::default();
        Self {
            colors,
            painter: painter(colors, &done, &want),
            done,
            want,
        }
    }

    /// The text changed: colors of code that is gone go too.
    pub(super) fn keep(&self, codes: &HashSet<String>) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        done.retain(|(_, code), _| codes.contains(code.as_ref()));
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.done.lock().unwrap().len()
    }

    pub(super) fn ready(&mut self, code: Code, styles: Styles) {
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(waits) = done.get_mut(&code) {
            *waits = styles;
            // The view asks again only a painter it has not seen.
            self.painter = painter(self.colors, &self.done, &self.want);
        }
    }
}

fn painter(
    colors: Colors,
    done: &Arc<Mutex<HashMap<Code, Styles>>>,
    want: &UnboundedSender<Want>,
) -> Painter {
    let (done, want) = (done.clone(), want.clone());
    Arc::new(move |block| {
        let Some(language) = block.lang().and_then(|tag| Language::of_tag(&tag)) else {
            return vec![];
        };
        let code = (language.name, block.code());
        let mut done = done.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(styles) = done.get(&code) {
            return styles.clone();
        }
        let styles = match Syntax::at_once(language, &code.1) {
            Some(syntax) => syntax.styles(0..code.1.len(), &colors),
            None => {
                want.unbounded_send(Want::Colors(code.clone())).ok();
                vec![]
            }
        };
        done.insert(code, styles.clone());
        styles
    })
}

/// Off the UI thread.
pub(super) fn styles((language, code): &Code, colors: Colors) -> Styles {
    let language = Language::of_tag(language).unwrap_or(Language::plain());
    Syntax::of(language, code).styles(0..code.len(), &colors)
}
