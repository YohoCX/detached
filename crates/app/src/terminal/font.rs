//! Per-terminal font size offset, persisted in `ui_state` under `terminal.font`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::Path;

use gpui_kit::{App, Context, Global, Pixels, px};
use kernel::ui_state;
use kit::tokens::text;

use super::session::Session;

const KEY: &str = "terminal.font";
pub(super) const MIN_OFFSET: i8 = -7;
pub(super) const MAX_OFFSET: i8 = 24;
const MIN_SIZE: f32 = 6.;
const NERD: &[u8] = include_bytes!("../../fonts/SymbolsNerdFontMono-Regular.ttf");

struct NerdLoaded;

impl Global for NerdLoaded {}

/// The icons of terminal programs, read by the first terminal that is drawn.
pub(super) fn ensure_nerd(cx: &mut App) {
    if cx.has_global::<NerdLoaded>() {
        return;
    }
    cx.set_global(NerdLoaded);
    if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(NERD)]) {
        detached_core::logger::again(
            "app",
            format!("the font of terminal icons did not load: {e}"),
        );
    }
}

pub(super) fn size(offset: i8) -> Pixels {
    px((f32::from(text::small()) + f32::from(offset)).max(MIN_SIZE))
}

fn key(durable: Option<u64>, cwd: &Path) -> String {
    match durable {
        Some(id) => format!("pty:{id}"),
        None => format!("cwd:{}", cwd.display()),
    }
}

pub(super) fn load(durable: Option<u64>, cwd: &Path, cx: &App) -> i8 {
    let Some(map) = ui_state::get::<BTreeMap<String, i8>>(KEY, cx) else {
        return 0;
    };
    let raw = durable
        .and_then(|id| map.get(&format!("pty:{id}")).copied())
        .or_else(|| map.get(&format!("cwd:{}", cwd.display())).copied())
        .unwrap_or(0);
    raw.clamp(MIN_OFFSET, MAX_OFFSET)
}

pub(super) fn save(durable: Option<u64>, cwd: &Path, offset: i8, cx: &mut App) {
    let mut map = ui_state::get::<BTreeMap<String, i8>>(KEY, cx).unwrap_or_default();
    let k = key(durable, cwd);
    let next = offset.clamp(MIN_OFFSET, MAX_OFFSET);
    let keep_zero = durable.is_some() && map.contains_key(&key(None, cwd));
    if next == 0 && !keep_zero {
        if map.remove(&k).is_none() {
            return;
        }
    } else if map.get(&k) == Some(&next) {
        return;
    } else {
        map.insert(k, next);
    }
    ui_state::set(KEY, map, cx);
}

pub(super) fn forget_durable(id: u64, cx: &mut App) {
    let Some(mut map) = ui_state::get::<BTreeMap<String, i8>>(KEY, cx) else {
        return;
    };
    if map.remove(&format!("pty:{id}")).is_some() {
        ui_state::set(KEY, map, cx);
    }
}

impl Session {
    pub fn font_offset(&self) -> i8 {
        self.font_offset
    }

    pub(super) fn change_font(&mut self, delta: i8, cx: &mut Context<Self>) {
        let next = self
            .font_offset
            .saturating_add(delta)
            .clamp(MIN_OFFSET, MAX_OFFSET);
        self.set_font_offset(next, cx);
    }

    pub(super) fn reset_font(&mut self, cx: &mut Context<Self>) {
        self.set_font_offset(0, cx);
    }

    fn set_font_offset(&mut self, offset: i8, cx: &mut Context<Self>) {
        if self.font_offset == offset {
            return;
        }
        self.font_offset = offset;
        save(self.durable_doc, &self.cwd, offset, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::*;

    #[gpui_kit::test]
    fn the_icons_load_with_the_first_terminal(cx: &mut TestAppContext) {
        assert!(!cx.read(|cx| cx.has_global::<NerdLoaded>()));
        cx.update(ensure_nerd);
        assert!(cx.read(|cx| cx.has_global::<NerdLoaded>()));
    }

    #[gpui_kit::test]
    fn persists_and_clamps_offsets_across_reloads(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let repo_a = Path::new("/tmp/repo-a");
        let repo_b = Path::new("/tmp/repo-b");
        cx.update(|cx| {
            ui_state::init(dir.path(), cx);
            assert_eq!(load(None, repo_a, cx), 0);
            save(None, repo_a, 3, cx);
            save(None, repo_b, -20, cx);
            save(Some(42), repo_a, 50, cx);
            ui_state::flush(cx);
            ui_state::init(dir.path(), cx);
            assert_eq!(load(None, repo_a, cx), 3);
            assert_eq!(load(None, repo_b, cx), MIN_OFFSET);
            assert_eq!(load(Some(42), repo_a, cx), MAX_OFFSET);
            assert_eq!(load(Some(99), repo_a, cx), 3);
            save(Some(42), repo_a, 0, cx);
            ui_state::flush(cx);
            ui_state::init(dir.path(), cx);
            assert_eq!(load(Some(42), repo_a, cx), 0);
            assert_eq!(load(None, repo_a, cx), 3);
            save(None, repo_a, 0, cx);
            forget_durable(42, cx);
            assert_eq!(load(None, repo_a, cx), 0);
            assert_eq!(load(Some(42), repo_a, cx), 0);
        });
    }
}
