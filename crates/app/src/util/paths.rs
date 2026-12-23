//! The names in a path, and what a person copies of it.

use gpui_kit::{App, ClipboardItem, Window};

pub fn base_name(p: &str) -> &str {
    p.rsplit_once('/').map_or(p, |(_, b)| b)
}

pub fn dir_name(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Git entries use slash-separated names. Keep the checkout owner's path syntax in Remote.
pub fn checkout_path(repo: &str, path: &str) -> String {
    if path.is_empty() {
        return repo.to_owned();
    }
    if repo.starts_with('\\') || repo.as_bytes().get(1..3) == Some(b":\\") {
        format!(
            "{}\\{}",
            repo.trim_end_matches('\\'),
            path.replace('/', "\\")
        )
    } else {
        format!("{}/{}", repo.trim_end_matches('/'), path)
    }
}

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
