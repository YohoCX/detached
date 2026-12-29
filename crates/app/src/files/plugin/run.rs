//! A run of a mark, after those its card needs.

use std::rc::Rc;

use detached_core::error::{Error, Result};
use detached_core::plugins::files::{ReadResult, RunResult, RunState};
use gpui_kit::{AnyWindowHandle, AsyncApp, Bounds, Pixels, SharedString, WeakEntity};
use kit::code::Mark;

use super::{File, LATE, PluginFile, marks_of};
use crate::files::form::missing_for;
use crate::files::result::{MarkId, ResultPane};

pub(super) struct Run {
    pub file: File,
    pub plugin: String,
    pub text: String,
    pub caret: u32,
    pub mark: Option<MarkId>,
    pub environment: Option<String>,
    /// Of `text`, when it was read already.
    pub read: Option<Rc<ReadResult>>,
    pub asks: Option<(Bounds<Pixels>, AnyWindowHandle)>,
}

impl Run {
    /// Gives the result of the last mark that ran; the pane has kept those before it.
    pub(super) async fn outcome(
        mut self,
        shown: &WeakEntity<PluginFile>,
        pane: &WeakEntity<ResultPane>,
        cx: &mut AsyncApp,
    ) -> Result<RunResult> {
        let read = self.read(cx).await?;
        if !read.environments {
            self.environment = None;
        }
        let marks = marks_of(&read);
        let line = self.line(&marks);
        let line = line.ok_or_else(|| Error::Other("There is nothing to run here".into()))?;
        if let Some((by, window)) = self.asks {
            let lacks = missing_for(&read, line);
            if !lacks.is_empty() {
                let mark = MarkId::at(&marks, line);
                let _ = window.update(cx, |_, window, cx| {
                    shown.update(cx, |p, cx| p.ask(&read, &lacks, (by, mark), window, cx))
                });
                return Err(Error::Cancelled);
            }
        }
        let cards = &read.cards;
        let card = |line: u32| cards.iter().find(|card| card.line == line);
        for first in card(line).map_or(&[][..], |card| &card.first) {
            let title = card(*first).map(|card| card.title.clone().into());
            let result = self
                .one(*first, (line, title), &marks, shown, pane, cx)
                .await?;
            if result.state == RunState::Bad {
                return Ok(result);
            }
            let _ = pane.update(cx, |p, cx| p.keep(result, cx));
        }
        self.one(line, (line, None), &marks, shown, pane, cx).await
    }

    async fn read(&self, cx: &mut AsyncApp) -> Result<Rc<ReadResult>> {
        if let Some(read) = &self.read {
            return Ok(read.clone());
        }
        loop {
            let text = self.text.clone();
            let (plugin, environment) = (self.plugin.clone(), self.environment.clone());
            let scope = &self.file.scope;
            let read = cx.update(|cx| {
                scope.plugin_file_read(cx, plugin, self.file.opened(cx), text, environment)
            });
            let read = read.await?;
            if !read.late {
                return Ok(Rc::new(read));
            }
            cx.background_executor().timer(LATE).await;
        }
    }

    fn line(&self, marks: &[Mark]) -> Option<u32> {
        match &self.mark {
            Some(mark) => mark.line(marks),
            None => above(marks, self.caret),
        }
    }

    /// Runs the mark on `line`; `said` is the card that waits for it and the title it says.
    async fn one(
        &self,
        line: u32,
        said: (u32, Option<SharedString>),
        marks: &[Mark],
        shown: &WeakEntity<PluginFile>,
        pane: &WeakEntity<ResultPane>,
        cx: &mut AsyncApp,
    ) -> Result<RunResult> {
        let mark = MarkId::at(marks, line);
        let env = self.environment.clone();
        let _ = pane.update(cx, |p, cx| p.start(mark, env, cx));
        let _ = shown.update(cx, |p, cx| p.runs(said, cx));
        // Dropped with this task, `_op` stops the run.
        let (_op, run) = cx.update(|cx| {
            self.file.scope.plugin_file_run(
                cx,
                self.plugin.clone(),
                self.file.opened(cx),
                self.text.clone(),
                line,
                self.environment.clone(),
            )
        });
        run.await
    }
}

/// The mark at a line or the nearest over it.
pub(super) fn above(marks: &[Mark], line: u32) -> Option<u32> {
    let lines = marks.iter().map(|mark| mark.line);
    lines.filter(|at| *at <= line).max()
}
