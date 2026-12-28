use detached_core::backend::{EditBody, Tool};
use gpui_kit::{App, Div, ParentElement, Styled, div};
use kit::basis::column;
use kit::colors;
use kit::fmt::count;
use kit::tokens::space;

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
    let edits = tool.edits();
    if edits.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for edit in edits {
        let path = edit
            .path
            .as_deref()
            .map(|p| crate::util::short_path(p, checkout));
        match edit.body {
            EditBody::Write(content) => {
                if let Some(p) = path {
                    out.push((DiffLine::Header, format!("+++ {p}")));
                }
                for line in content.lines() {
                    out.push((DiffLine::Added, line.to_string()));
                }
            }
            EditBody::Replace { hunks, replace_all } => {
                if let Some(p) = path {
                    let note = if replace_all {
                        format!("--- {p} (replace all)")
                    } else {
                        format!("--- {p}")
                    };
                    out.push((DiffLine::Header, note));
                }
                for (idx, hunk) in hunks.iter().enumerate() {
                    if idx > 0 {
                        out.push((DiffLine::Header, "@@".into()));
                    }
                    diff_hunk(&hunk.old, &hunk.new, &mut out);
                }
            }
            EditBody::Patch(patch) => {
                if let Some(p) = path
                    && !patch.starts_with("--- ")
                    && !patch.starts_with("+++ ")
                {
                    out.push((DiffLine::Header, format!("--- {p}")));
                }
                parse_unified_diff(&patch, &mut out);
            }
        }
    }
    (!out.is_empty()).then_some(out)
}

/// How many lines of each side follow `@@ -a,b +c,d @@`.
fn hunk_lines(head: &str) -> Option<[usize; 2]> {
    let (old, new) = head
        .strip_prefix("@@ -")?
        .split_once(" @@")?
        .0
        .split_once(" +")?;
    let lines = |side: &str| side.split_once(',').map_or(Ok(1), |(_, n)| n.parse()).ok();
    Some([lines(old)?, lines(new)?])
}

fn parse_unified_diff(patch: &str, out: &mut Vec<(DiffLine, String)>) {
    let mut left = [0usize; 2];
    for line in patch.lines() {
        if line.starts_with("@@") {
            left = hunk_lines(line).unwrap_or_default();
            out.push((DiffLine::Header, line.to_string()));
        } else if left == [0, 0] && (line.starts_with("+++") || line.starts_with("---")) {
            out.push((DiffLine::Header, line.to_string()));
        } else if let Some(rest) = line.strip_prefix('+') {
            left[1] = left[1].saturating_sub(1);
            out.push((DiffLine::Added, rest.to_string()));
        } else if let Some(rest) = line.strip_prefix('-') {
            left[0] = left[0].saturating_sub(1);
            out.push((DiffLine::Removed, rest.to_string()));
        } else {
            if !line.starts_with('\\') {
                left = left.map(|n| n.saturating_sub(1));
            }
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
        Some((
            preview,
            format!("Show all {}", count(lines.len(), "line", "lines")),
        ))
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
    let c = colors(cx);
    let changed = |sign, color, ground, text: &str| {
        div()
            .flex()
            .bg(ground)
            .child(div().flex_none().text_color(color).child(sign))
            .child(div().min_w_0().child(text.to_owned()))
    };
    column()
        .w_full()
        .gap_0()
        .text_color(c.t1)
        .children(lines.iter().map(|(kind, text)| {
            let line = match kind {
                DiffLine::Header => div().text_color(c.t2).child(text.clone()),
                DiffLine::Context => div().child(format!(" {text}")),
                DiffLine::Added => changed("+", c.good, c.added(), text),
                DiffLine::Removed => changed("-", c.bad, c.removed(), text),
            };
            line.w_full().px(space::XS).whitespace_normal()
        }))
}
