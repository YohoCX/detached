//! The names in a path, and what a person copies of it.

use gpui_kit::{App, ClipboardItem, Window};

pub use detached_core::any_path::{base_name, dir_name, join as checkout_path};

pub fn copy_path(path: &str) -> impl Fn(&mut Window, &mut App) + 'static {
    let path = path.to_string();
    move |_, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        kernel::activity::say(format!("Copied {path}"), false, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_base_and_dir() {
        assert_eq!(base_name("src/lib/a.ts"), "a.ts");
        assert_eq!(base_name("a.ts"), "a.ts");
        assert_eq!(dir_name("src/lib/a.ts"), "src/lib");
        assert_eq!(dir_name("a.ts"), "");
    }
}
