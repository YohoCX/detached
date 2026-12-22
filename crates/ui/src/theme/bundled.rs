//! Bundled theme JSON cache, default fallback tokens, and embedded font registration.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};

use gpui_kit::{App, Global, SharedString};
use serde_json::Value;

use super::{DEFAULT, Loaded, Theme, pair};

pub(super) const BUNDLED: [&str; 4] = [
    include_str!("../../../app/themes/graphite.json"),
    include_str!("../../../app/themes/fleet.json"),
    include_str!("../../../app/themes/dracula.json"),
    include_str!("../../../app/themes/catppuccin.json"),
];
const FONTS: [&[u8]; 7] = [
    include_bytes!("../../../app/fonts/Inter-Regular.ttf"),
    include_bytes!("../../../app/fonts/Inter-Medium.ttf"),
    include_bytes!("../../../app/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../../../app/fonts/Inter-Bold.ttf"),
    include_bytes!("../../../app/fonts/Inter-ExtraBold.ttf"),
    include_bytes!("../../../app/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../../../app/fonts/JetBrainsMono-Bold.ttf"),
];
const NERD_FONT: &[u8] = include_bytes!("../../../app/fonts/SymbolsNerdFontMono-Regular.ttf");

struct NerdFontLoaded;

impl Global for NerdFontLoaded {}

/// Registers the bundled Nerd Font glyphs once per app, on first use.
pub fn ensure_nerd_font(cx: &mut App) {
    if cx.has_global::<NerdFontLoaded>() {
        return;
    }
    cx.set_global(NerdFontLoaded);
    if let Err(e) = cx.text_system().add_fonts(vec![Cow::Borrowed(NERD_FONT)]) {
        eprintln!("detached: the bundled nerd font did not load: {e}");
    }
}

pub(super) fn load_fonts(cx: &mut App) {
    if let Err(e) = cx
        .text_system()
        .add_fonts(FONTS.map(Cow::Borrowed).to_vec())
    {
        eprintln!("detached: the bundled fonts did not load: {e}");
    }
}

fn bundled_cache() -> &'static (Vec<String>, BTreeMap<String, Value>) {
    static CACHE: LazyLock<(Vec<String>, BTreeMap<String, Value>)> = LazyLock::new(|| {
        let mut names = Vec::with_capacity(BUNDLED.len());
        let mut by_name = BTreeMap::new();
        for raw in BUNDLED {
            if let Ok(v) = serde_json::from_str::<Value>(raw) {
                let name = v["name"].as_str().unwrap_or_default().to_string();
                if !name.is_empty() {
                    names.push(name.clone());
                }
                by_name.insert(name, v);
            }
        }
        (names, by_name)
    });
    &CACHE
}

pub(super) fn bundled() -> &'static BTreeMap<String, Value> {
    &bundled_cache().1
}

/// `name`, or the default for a theme that is no longer bundled.
pub(super) fn current(name: &str) -> &str {
    match name {
        "Stillness" | "Indigo" | "Slate" | "Classic" => DEFAULT,
        name => name,
    }
}

pub(super) fn bundled_names() -> &'static [String] {
    &bundled_cache().0
}

pub(super) fn load_bundled(name: &str) -> Option<Loaded> {
    let bases = bundled();
    let v = bases.get(current(name))?;
    let (light, dark) = pair(v, bases).ok()?;
    let font = |k: &str| v[k].as_str().map(|f| SharedString::from(f.to_string()));
    Some(Loaded {
        light,
        dark,
        font: font("font"),
        mono: font("mono_font"),
        file: None,
    })
}

pub(super) static FALLBACK: LazyLock<(Arc<Theme>, Arc<Theme>)> = LazyLock::new(|| {
    let bases = bundled();
    match bases.get(DEFAULT).map(|v| pair(v, bases)) {
        Some(Ok((l, d))) => (Arc::new(l), Arc::new(d)),
        Some(Err(e)) => panic!("the bundled default theme failed to parse: {e}"),
        None => panic!("the bundled default theme `{DEFAULT}` is missing"),
    }
});

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui_kit::test]
    fn bundled_themes_are_cached_and_nerd_font_loads_lazily(cx: &mut gpui_kit::TestAppContext) {
        assert!(std::ptr::eq(bundled(), bundled()));
        assert_eq!(bundled_names().len(), BUNDLED.len());
        assert!(!FONTS.contains(&NERD_FONT));
        assert!(!cx.read(|cx| cx.has_global::<NerdFontLoaded>()));
        cx.update(ensure_nerd_font);
        assert!(cx.read(|cx| cx.has_global::<NerdFontLoaded>()));
    }
}
