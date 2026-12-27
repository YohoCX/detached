//! What a person knows an agent by.

use gpui::App;

use super::tasks;
use crate::calls::ScopeId;
use crate::inbox::Messages;

/// Names an agent by its task, else its chat title, never a `Checkout:` or `Mission:` brief header.
pub fn name(task: Option<&str>, chat_title: Option<&str>, brief: Option<&str>) -> String {
    task.and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
        .or_else(|| chat_title.and_then(clean_line))
        .or_else(|| brief.and_then(clean_line))
        .unwrap_or("Agent")
        .to_owned()
}

/// The name of the agent of conversation `id`.
pub fn called(id: &str, scope: &ScopeId, cx: &App) -> String {
    let lists = tasks::loaded_all(cx, scope).into_iter();
    let task = lists
        .flat_map(|all| all.values())
        .find_map(|list| tasks::of(list, id));
    let dispatch = Messages::in_scope(scope, cx).and_then(|m| m.saved.dispatches.get(id));
    name(
        task.map(|t| t.title.as_str()),
        crate::chat::title_of(id, cx),
        dispatch.map(|d| d.brief.as_str()),
    )
}

fn clean_line(text: &str) -> Option<&str> {
    let header = |line: &str| line.starts_with("Checkout:") || line.starts_with("Mission:");
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !header(line) && *line != "Worker detached")
}

#[cfg(test)]
mod tests {
    use super::name;

    #[test]
    fn a_name_prefers_task_then_chat_and_skips_brief_headers() {
        assert_eq!(
            name(
                Some("Search finds words"),
                Some("Other title"),
                Some("Checkout: /repo\nMission: Work\n\nBody"),
            ),
            "Search finds words"
        );
        assert_eq!(
            name(
                None,
                Some("The docs describe the index"),
                Some("Checkout: /repo"),
            ),
            "The docs describe the index"
        );
        assert_eq!(
            name(
                None,
                Some("Checkout: /repo"),
                Some("Checkout: /repo\nMission: Retry\n\nIndex the markdown files"),
            ),
            "Index the markdown files"
        );
        assert_eq!(
            name(None, None, Some("Checkout: /repo\nMission: Retry")),
            "Agent"
        );
        assert_eq!(
            name(None, Some("Worker detached"), Some("Worker detached")),
            "Agent"
        );
    }
}
