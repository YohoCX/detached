//! The names in a path, and what a person copies of it.

use std::fmt::Display;
use std::path::PathBuf;

use futures::channel::oneshot;
use gpui_kit::{App, AsyncApp, ClipboardItem, PathPromptOptions, Window};

/// Asks for files or folders through the system dialog; tells a failure in a notice.
pub(crate) async fn ask_paths(
    options: PathPromptOptions,
    cx: &mut AsyncApp,
) -> Option<Vec<PathBuf>> {
    let picked = cx.update(|cx| cx.prompt_for_paths(options));
    take_paths(picked.await, cx)
}

fn take_paths<E: Display>(
    got: Result<Result<Option<Vec<PathBuf>>, E>, oneshot::Canceled>,
    cx: &mut AsyncApp,
) -> Option<Vec<PathBuf>> {
    match got {
        Ok(Ok(paths)) => paths,
        Ok(Err(e)) => {
            let text = format!("Could not open the file dialog: {e}");
            cx.update(|cx| kernel::activity::say(text, true, cx));
            None
        }
        Err(_) => None,
    }
}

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

    #[gpui_kit::test]
    fn ask_paths_reports_dialog_errors_and_stays_silent_on_cancel(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use kernel::activity::{Activity, Level};

        let sb = detached_core::git::testutil::Sandbox::new();
        cx.executor().allow_parking();
        cx.update(|cx| kernel::init(std::sync::Arc::new(sb.state), cx));
        kernel::wait_until(cx, kernel::settings::Settings::ready);
        let options = PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        };
        let task = cx.spawn(|mut cx| async move { ask_paths(options, &mut cx).await });
        cx.run_until_parked();
        assert!(cx.did_prompt_for_paths());
        cx.simulate_path_prompt_response(|_| Some(vec![PathBuf::from("/a")]));
        assert_eq!(
            cx.foreground_executor().block_test(task),
            Some(vec![PathBuf::from("/a")])
        );

        let mut async_cx = cx.to_async();
        assert_eq!(take_paths::<&str>(Ok(Ok(None)), &mut async_cx), None);
        assert_eq!(
            take_paths::<&str>(Err(oneshot::Canceled), &mut async_cx),
            None
        );
        cx.read(|cx| assert!(Activity::global(cx).read(cx).notices.is_empty()));

        assert_eq!(
            take_paths(Ok(Err("portal unavailable")), &mut async_cx),
            None
        );
        cx.read(|cx| {
            let notices = &Activity::global(cx).read(cx).notices;
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].level, Level::Error);
            assert!(
                notices[0].title.contains("portal unavailable"),
                "{notices:?}"
            );
        });
        cx.update(kernel::end);
    }
}
