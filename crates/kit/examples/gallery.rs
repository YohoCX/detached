//! `make kit`: a window with every component.

use gpui_kit::{px, size};
use kit::gallery::open;

fn main() {
    let app = gpui_kit::application().with_assets(gpui_kit::assets::Assets);
    app.run(|cx| {
        gpui_kit::init(cx);
        kit::init(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        if let Err(e) = open(size(px(1200.), px(900.)), cx) {
            eprintln!("the gallery did not open: {e}");
            cx.quit();
        }
    });
}
