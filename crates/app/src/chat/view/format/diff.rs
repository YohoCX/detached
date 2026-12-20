use detached_core::backend::Tool;
use gpui_kit::{App, Div, ParentElement, Styled, div};
use ui::{space, theme};

use super::{ASK_FOLD_CHARS, ASK_FOLD_LINES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DiffLine {
    Header,
    Context,
    Added,
    Removed,
}

#[cfg(test)]
pub(super) fn ask_diff(tool: &Tool) -> Option<Vec<(DiffLine, String)>> {
    ask_diff_in(tool, None)
}

pub(crate) fn ask_diff_in(tool: &Tool, checkout: Option<&str>) -> Option<Vec<(DiffLine, String)>> {
    let input = tool.input.as_ref().filter(|v| !v.is_null())?;
    let kind = tool.kind.as_deref()?;
    if !matches!(kind, "Edit" | "MultiEdit" | "Write" | "edit") {
        return None;
    }
    let path = input["file_path"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| tool.title.as_deref().filter(|s| !s.is_empty()))
        .map(|p| crate::util::short_path(p, checkout));
    let path = path.as_deref();
    let mut out = Vec::new();
    match kind {
        "Write" => {
            let content = input["content"].as_str()?;
            if let Some(p) = path {
                out.push((DiffLine::Header, format!("+++ {p}")));
            }
            for line in content.lines() {
                out.push((DiffLine::Added, line.to_string()));
            }
        }
        "MultiEdit" => {
            let edits = input["edits"].as_array().filter(|a| !a.is_empty())?;
            if let Some(p) = path {
                out.push((DiffLine::Header, format!("--- {p}")));
            }
            for (idx, edit) in edits.iter().enumerate() {
                if idx > 0 {
                    out.push((DiffLine::Header, "@@".into()));
                }
                let old = edit["old_string"].as_str().unwrap_or_default();
                let new = edit["new_string"].as_str().unwrap_or_default();
                diff_hunk(old, new, &mut out);
            }
        }
        _ => {
            if let (Some(old), Some(new)) =
                (input["old_string"].as_str(), input["new_string"].as_str())
            {
                if let Some(p) = path {
                    let note = if input["replace_all"].as_bool() == Some(true) {
                        format!("--- {p} (replace all)")
                    } else {
                        format!("--- {p}")
                    };
                    out.push((DiffLine::Header, note));
                }
                diff_hunk(old, new, &mut out);
            } else if let Some(changes) = input["changes"].as_array().or_else(|| input.as_array()) {
                for change in changes {
                    let Some(patch) = change["diff"].as_str().filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    if let Some(p) = change["path"].as_str().filter(|s| !s.is_empty())
                        && !patch.starts_with("--- ")
                        && !patch.starts_with("+++ ")
                    {
                        let p = crate::util::short_path(p, checkout);
                        out.push((DiffLine::Header, format!("--- {p}")));
                    }
                    parse_unified_diff(patch, &mut out);
                }
            } else {
                let patch = input["patch"].as_str().or_else(|| input["diff"].as_str())?;
                parse_unified_diff(patch, &mut out);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

fn parse_unified_diff(patch: &str, out: &mut Vec<(DiffLine, String)>) {
    for line in patch.lines() {
        if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
            out.push((DiffLine::Header, line.to_string()));
        } else if let Some(rest) = line.strip_prefix('+') {
            out.push((DiffLine::Added, rest.to_string()));
        } else if let Some(rest) = line.strip_prefix('-') {
            out.push((DiffLine::Removed, rest.to_string()));
        } else {
            let rest = line.strip_prefix(' ').unwrap_or(line);
            out.push((DiffLine::Context, rest.to_string()));
        }
    }
}

pub(in crate::chat::view) fn fold_diff(
    lines: &[(DiffLine, String)],
) -> Option<(Vec<(DiffLine, String)>, String)> {
    let mut preview = Vec::new();
    let mut left = ASK_FOLD_CHARS;
    let mut cut_chars = false;
    for (kind, text) in lines.iter().take(ASK_FOLD_LINES) {
        if let Some((cut, _)) = text.char_indices().nth(left) {
            preview.push((*kind, format!("{}…", &text[..cut])));
            cut_chars = true;
            break;
        }
        left -= text.chars().count();
        preview.push((*kind, text.clone()));
    }
    if lines.len() > ASK_FOLD_LINES {
        Some((preview, format!("Show all {} lines", lines.len())))
    } else if cut_chars {
        Some((preview, "Show full diff".into()))
    } else {
        None
    }
}

fn diff_hunk(old: &str, new: &str, out: &mut Vec<(DiffLine, String)>) {
    let old: Vec<&str> = old.lines().collect();
    let new: Vec<&str> = new.lines().collect();
    let mut pre = 0;
    while pre < old.len() && pre < new.len() && old[pre] == new[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < old.len() - pre
        && suf < new.len() - pre
        && old[old.len() - 1 - suf] == new[new.len() - 1 - suf]
    {
        suf += 1;
    }
    for &l in &old[pre.saturating_sub(2)..pre] {
        out.push((DiffLine::Context, l.to_string()));
    }
    let a = &old[pre..old.len() - suf];
    let b = &new[pre..new.len() - suf];
    if a.len() * b.len() <= 20_000 && !a.is_empty() && !b.is_empty() {
        let (n, m) = (a.len(), b.len());
        let mut dp = vec![0u16; (n + 1) * (m + 1)];
        let w = m + 1;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                dp[i * w + j] = if a[i] == b[j] {
                    dp[(i + 1) * w + j + 1] + 1
                } else {
                    dp[(i + 1) * w + j].max(dp[i * w + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n && j < m {
            if a[i] == b[j] {
                out.push((DiffLine::Context, a[i].to_string()));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
                out.push((DiffLine::Removed, a[i].to_string()));
                i += 1;
            } else {
                out.push((DiffLine::Added, b[j].to_string()));
                j += 1;
            }
        }
        for &l in &a[i..] {
            out.push((DiffLine::Removed, l.to_string()));
        }
        for &l in &b[j..] {
            out.push((DiffLine::Added, l.to_string()));
        }
    } else {
        for &l in a {
            out.push((DiffLine::Removed, l.to_string()));
        }
        for &l in b {
            out.push((DiffLine::Added, l.to_string()));
        }
    }
    let tail = old.len() - suf;
    for &l in &old[tail..(tail + 2).min(old.len())] {
        out.push((DiffLine::Context, l.to_string()));
    }
}

pub(crate) fn diff_text(lines: &[(DiffLine, String)]) -> String {
    lines
        .iter()
        .map(|(kind, text)| match kind {
            DiffLine::Header => text.clone(),
            DiffLine::Context => format!(" {text}"),
            DiffLine::Added => format!("+{text}"),
            DiffLine::Removed => format!("-{text}"),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn render_diff(lines: &[(DiffLine, String)], cx: &App) -> Div {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .w_full()
        .children(lines.iter().map(|(kind, text)| {
            match kind {
                DiffLine::Header => div()
                    .w_full()
                    .px(space::XS)
                    .text_color(t.muted)
                    .whitespace_normal()
                    .child(text.clone()),
                DiffLine::Context => div()
                    .w_full()
                    .px(space::XS)
                    .text_color(t.fg)
                    .whitespace_normal()
                    .child(format!(" {text}")),
                DiffLine::Added => div()
                    .flex()
                    .w_full()
                    .px(space::XS)
                    .bg(t.added_bg)
                    .child(div().flex_none().text_color(t.added).child("+"))
                    .child(
                        div()
                            .min_w_0()
                            .text_color(t.fg)
                            .whitespace_normal()
                            .child(text.clone()),
                    ),
                DiffLine::Removed => div()
                    .flex()
                    .w_full()
                    .px(space::XS)
                    .bg(t.deleted_bg)
                    .child(div().flex_none().text_color(t.deleted).child("-"))
                    .child(
                        div()
                            .min_w_0()
                            .text_color(t.fg)
                            .whitespace_normal()
                            .child(text.clone()),
                    ),
            }
        }))
}
