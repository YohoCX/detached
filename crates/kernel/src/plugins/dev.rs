//! The folders of the plugins that are being written.

use std::collections::BTreeSet;

use gpui::{App, Global};

use crate::settings::Settings;

#[derive(Default)]
pub(crate) struct DevDirs(BTreeSet<String>);

impl Global for DevDirs {}

pub(crate) fn dev_dirs(cx: &App) -> BTreeSet<String> {
    (cx.try_global::<DevDirs>()).map_or_else(BTreeSet::new, |d| d.0.clone())
}

pub(super) fn sync_dev_dirs(dirs: BTreeSet<String>, cx: &mut App) {
    if dev_dirs(cx) == dirs {
        return;
    }
    cx.set_global(DevDirs(dirs));
    // Who asks whether there is a tracker looks again.
    Settings::global(cx).update(cx, |_, cx| cx.notify());
}
