//! Architectural structure checks with shrinking baselines.
//! Run with `BLESS=1` to regenerate `crates/core/tests/baseline/*.txt`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Component, Path, PathBuf};

const NON_TEST_FILE_LIMIT: usize = 800;
const TEST_FILE_LIMIT: usize = 3000;
const FN_LINE_LIMIT: usize = 120;
const DUP_MIN_LINES: usize = 6;
const DUP_MIN_BODY_LINES: usize = 4;

const APP_ORDER: &[&str] = &[
    // frame
    "util",
    "seen",
    "sizes",
    "actions",
    "pages",
    "keymap",
    "panel",
    "dock",
    "notices",
    "nav",
    "window",
    "tour",
    "appearance",
    "owner",
    // base
    "settings",
    "repos",
    "files",
    // verticals
    "plugins",
    "processes",
    "search",
    "jira",
    "usage",
    "who",
    "terminal",
    "events",
    "docs",
    "history",
    "remote",
    "council",
    "chat",
    "waiting",
    "forge",
    "sessions",
    "session_cli",
    "today",
    // composition
    "shell",
];

// Feature verticals in APP_ORDER below frame, excluding `session_cli` and `shell`.
/// The kit's layers: each names only those before it.
const KIT_ORDER: &[&str] = &[
    "fmt",
    "fuzzy",
    "tokens",
    "theme",
    "basis",
    "caret",
    "highlight",
    "controls",
    "patterns",
    "markdown",
    "find",
    "code",
    "diff",
    "frame",
    "gallery",
];

/// Paths of the old kits, which go as screens move to `kit`.
const OLD_PATHS: [&str; 3] = ["base", "component", "dock"];

const VERTICALS: &[&str] = &[
    "settings",
    "repos",
    "files",
    "plugins",
    "processes",
    "search",
    "jira",
    "usage",
    "terminal",
    "events",
    "docs",
    "history",
    "remote",
    "council",
    "chat",
    "waiting",
    "forge",
    "sessions",
    "today",
];

const PROTOCOL_WORDS: &[&str] = &[
    "control_request",
    "can_use_tool",
    "stream-json",
    "sdkMcpServers",
    "settingSources",
    "_meta",
    "configOptions",
];

const PROVIDER_LITERALS: &[&str] = &[
    "claude",
    "codex",
    "antigravity",
    "anthropic",
    "openai",
    "api.anthropic.com",
];

const PROVIDER_CONSTS: &[&str] = &["CLAUDE", "CODEX", "ANTIGRAVITY"];
const TOOL_WIRE_ALWAYS: &[&str] = &["Bash", "MultiEdit", "execute"];
const TOOL_WIRE_PATTERN: &[&str] = &["Edit", "Write"];
const LOCAL_FMT_FNS: &[&str] = &[
    "short_sha",
    "tokens",
    "plural",
    "count_word",
    "thousands",
    "human_bytes",
];
/// What a duration or a size written by hand has in it.
const HAND_FMT: &[&str] = &[":02}s", ":02}m", ":02}:", ":.1} ", "KiB", "MiB", "GiB"];
const GRAB_BAG_FILES: &[&str] = &["util.rs", "helpers.rs", "common.rs", "misc.rs"];

struct SourceFile {
    rel_path: PathBuf,
    key: String,
    crate_name: String,
    is_test_file: bool,
    text: String,
}

struct LexLine {
    code: String,
    strings: Vec<String>,
    comments: String,
    plain_line_comment: bool,
}

struct FnSpan {
    name: String,
    start: usize,
    open_line: usize,
    end: usize,
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn baseline_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("baseline")
}

fn path_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

fn is_test_file(rel: &Path) -> bool {
    let parts = path_components(rel);
    if parts.len() >= 2
        && parts[0] == "crates"
        && matches!(parts[1].as_str(), "forge-fake" | "fakes")
    {
        return true;
    }
    if parts
        .iter()
        .any(|p| p == "tests" || p == "tests.rs" || p.starts_with("testutil"))
    {
        return true;
    }
    if let Some(name) = parts.last()
        && name.starts_with("fake_")
        && parts.windows(2).any(|w| w[0] == "src" && w[1] == "bin")
    {
        return true;
    }
    false
}

fn walk_rs(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_rs(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
            && let Ok(rel) = path.strip_prefix(root)
        {
            out.push(rel.to_path_buf());
        }
    }
}

fn collect_sources() -> Vec<SourceFile> {
    let root = repo_root();
    let crates_dir = root.join("crates");
    let mut rels = Vec::new();
    let entries = fs::read_dir(&crates_dir).expect("read crates/");
    for entry in entries.flatten() {
        let crate_dir = entry.path();
        if !crate_dir.is_dir() {
            continue;
        }
        walk_rs(&root, &crate_dir.join("src"), &mut rels);
        walk_rs(&root, &crate_dir.join("tests"), &mut rels);
    }
    let mut files: Vec<SourceFile> = rels
        .into_iter()
        .map(|rel_path| {
            let parts = path_components(&rel_path);
            let crate_name = parts.get(1).cloned().unwrap_or_default();
            let key = parts.join("/");
            let test_file = is_test_file(&rel_path);
            let text = fs::read_to_string(root.join(&rel_path))
                .unwrap_or_else(|e| panic!("read {key}: {e}"));
            SourceFile {
                rel_path,
                key,
                crate_name,
                is_test_file: test_file,
                text,
            }
        })
        .collect();
    files.sort_by(|a, b| a.key.cmp(&b.key));
    files
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn leading_spaces(line: &str) -> usize {
    line.bytes().take_while(|&b| b == b' ').count()
}

fn char_lit_len(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'\'') {
        return None;
    }
    let rest = &s[1..];
    if let Some(after_bs) = rest.strip_prefix('\\') {
        let mut chars = after_bs.chars();
        let esc = chars.next()?;
        if esc == 'x' {
            let rem = chars.as_str();
            if rem.len() >= 3
                && rem.as_bytes()[0].is_ascii_hexdigit()
                && rem.as_bytes()[1].is_ascii_hexdigit()
                && rem.as_bytes()[2] == b'\''
            {
                return Some(6);
            }
            return None;
        }
        if esc == 'u'
            && let Some(inner) = chars.as_str().strip_prefix('{')
            && let Some(close) = inner.find('}')
            && inner.as_bytes().get(close + 1) == Some(&b'\'')
        {
            return Some(4 + close + 2);
        }
        if chars.as_str().starts_with('\'') {
            return Some(2 + esc.len_utf8() + 1);
        }
        return None;
    }
    let ch = rest.chars().next()?;
    if ch != '\'' && ch != '\n' && rest.as_bytes().get(ch.len_utf8()) == Some(&b'\'') {
        return Some(1 + ch.len_utf8() + 1);
    }
    None
}

#[derive(Default)]
struct LexState {
    block_depth: usize,
    raw_hashes: Option<usize>,
    in_string: bool,
}

fn lex_file(lines: &[&str]) -> Vec<LexLine> {
    let mut state = LexState::default();
    lines
        .iter()
        .map(|&line| lex_line(line, &mut state))
        .collect()
}

fn next_char(line: &str, i: usize) -> Option<(char, usize)> {
    let ch = line[i..].chars().next()?;
    Some((ch, i + ch.len_utf8()))
}

fn lex_line(line: &str, state: &mut LexState) -> LexLine {
    let bytes = line.as_bytes();
    let mut code = String::with_capacity(line.len());
    let mut strings = Vec::new();
    let mut comments = String::new();
    let mut cur_str = (state.in_string || state.raw_hashes.is_some()).then(String::new);

    let trimmed = line.trim_start();
    let plain_line_comment = state.block_depth == 0
        && !state.in_string
        && state.raw_hashes.is_none()
        && trimmed.starts_with("//")
        && !trimmed.starts_with("///")
        && !trimmed.starts_with("//!");

    let mut i = 0;
    while i < bytes.len() {
        if state.block_depth > 0 {
            if bytes[i..].starts_with(b"/*") {
                state.block_depth += 1;
                i += 2;
            } else if bytes[i..].starts_with(b"*/") {
                state.block_depth -= 1;
                i += 2;
            } else if let Some((ch, next)) = next_char(line, i) {
                comments.push(ch);
                i = next;
            } else {
                break;
            }
        } else if let Some(hashes) = state.raw_hashes {
            if bytes[i] == b'"'
                && i + 1 + hashes <= bytes.len()
                && bytes[i + 1..i + 1 + hashes].iter().all(|&b| b == b'#')
            {
                state.raw_hashes = None;
                strings.extend(cur_str.take());
                code.push_str("\"\"");
                i += 1 + hashes;
            } else if let Some((ch, next)) = next_char(line, i) {
                if let Some(s) = cur_str.as_mut() {
                    s.push(ch);
                }
                i = next;
            } else {
                break;
            }
        } else if state.in_string {
            if bytes[i] == b'\\' {
                match next_char(line, i + 1) {
                    Some((ch, next)) => {
                        if let Some(s) = cur_str.as_mut() {
                            s.push('\\');
                            s.push(ch);
                        }
                        i = next;
                    }
                    None => i += 1,
                }
            } else if bytes[i] == b'"' {
                state.in_string = false;
                strings.extend(cur_str.take());
                code.push_str("\"\"");
                i += 1;
            } else if let Some((ch, next)) = next_char(line, i) {
                if let Some(s) = cur_str.as_mut() {
                    s.push(ch);
                }
                i = next;
            } else {
                break;
            }
        } else if bytes[i..].starts_with(b"//") {
            comments.push_str(&line[i + 2..]);
            break;
        } else if bytes[i..].starts_with(b"/*") {
            state.block_depth = 1;
            code.push(' ');
            i += 2;
        } else if let Some((hashes, next)) = raw_string_start(bytes, i) {
            state.raw_hashes = Some(hashes);
            cur_str = Some(String::new());
            i = next;
        } else if matches!(bytes[i], b'b' | b'c')
            && bytes.get(i + 1) == Some(&b'"')
            && (i == 0 || !is_ident_byte(bytes[i - 1]))
        {
            state.in_string = true;
            cur_str = Some(String::new());
            i += 2;
        } else if bytes[i] == b'"' {
            state.in_string = true;
            cur_str = Some(String::new());
            i += 1;
        } else if bytes[i] == b'b'
            && bytes.get(i + 1) == Some(&b'\'')
            && (i == 0 || !is_ident_byte(bytes[i - 1]))
            && let Some(n) = char_lit_len(&line[i + 1..])
        {
            code.push_str("''");
            i += 1 + n;
        } else if bytes[i] == b'\''
            && let Some(n) = char_lit_len(&line[i..])
        {
            code.push_str("''");
            i += n;
        } else if let Some((ch, next)) = next_char(line, i) {
            code.push(ch);
            i = next;
        } else {
            break;
        }
    }
    strings.extend(cur_str.take());
    LexLine {
        code,
        strings,
        comments,
        plain_line_comment,
    }
}

fn raw_string_start(bytes: &[u8], i: usize) -> Option<(usize, usize)> {
    if i > 0 && is_ident_byte(bytes[i - 1]) {
        return None;
    }
    let r_pos = if matches!(bytes[i], b'b' | b'c') && bytes.get(i + 1) == Some(&b'r') {
        i + 1
    } else if bytes[i] == b'r' {
        i
    } else {
        return None;
    };
    let mut j = r_pos + 1;
    while j < bytes.len() && bytes[j] == b'#' {
        j += 1;
    }
    (bytes.get(j) == Some(&b'"')).then_some((j - (r_pos + 1), j + 1))
}

fn is_test_attr(trimmed: &str) -> bool {
    let compact: String = trimmed.chars().filter(|c| !c.is_whitespace()).collect();
    compact == "#[cfg(test)]"
        || compact == "#[test]"
        || compact == "#[gpui::test]"
        || compact == "#[gpui_kit::test]"
        || compact.starts_with("#[cfg(all(test,")
        || compact == "#[cfg(any(test,feature=\"testutil\"))]"
        || compact == "#[cfg(any(feature=\"testutil\",test))]"
}

fn starts_item_or_control(code: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "fn", "mod", "struct", "enum", "trait", "impl", "use", "const", "static", "type", "extern",
        "if", "for", "while", "loop", "match", "let",
    ];
    let (mut rest, _) = strip_vis(code.trim());
    loop {
        let mut advanced = false;
        for kw in ["default", "async", "unsafe"] {
            if let Some(after) = rest.strip_prefix(kw)
                && after.starts_with(char::is_whitespace)
            {
                rest = after.trim_start();
                advanced = true;
            }
        }
        if !advanced {
            break;
        }
    }
    let Some((word, tail)) = read_ident(rest) else {
        return false;
    };
    KEYWORDS.contains(&word) && (!tail.starts_with(':') || tail.starts_with("::"))
}

fn test_mask(lines: &[&str], lexed: &[LexLine], whole_file_is_test: bool) -> Vec<bool> {
    if whole_file_is_test {
        return vec![true; lines.len()];
    }
    let mut mask = vec![false; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let raw_trimmed = lines[i].trim();
        let in_code = !lexed[i].code.trim().is_empty();
        if in_code && raw_trimmed.starts_with("#[") && is_test_attr(raw_trimmed) {
            let indent = leading_spaces(lines[i]);
            mask[i] = true;
            let mut j = i + 1;
            let mut is_item: Option<bool> = None;
            let mut saw_open = false;
            let mut group_depth: isize = 0;
            let mut angle_depth: usize = 0;
            let mut brace_depth: isize = 0;
            while j < lines.len() {
                let code = lexed[j].code.trim();
                if !saw_open && group_depth == 0 && code.starts_with('}') {
                    break;
                }
                mask[j] = true;
                if !saw_open {
                    if is_item.is_none() {
                        if code.is_empty() {
                            j += 1;
                            continue;
                        }
                        if group_depth > 0 || code.starts_with("#[") {
                            for b in code.bytes() {
                                match b {
                                    b'(' | b'[' => group_depth += 1,
                                    b')' | b']' => group_depth -= 1,
                                    _ => {}
                                }
                            }
                            j += 1;
                            continue;
                        }
                        is_item = Some(starts_item_or_control(code));
                    }
                    let keyword_item = is_item.unwrap_or(false);
                    let bytes = code.as_bytes();
                    let mut ended = false;
                    for (idx, &b) in bytes.iter().enumerate() {
                        match b {
                            b'(' | b'[' => group_depth += 1,
                            b')' | b']' => group_depth -= 1,
                            b'<' if !saw_open && group_depth == 0 => {
                                let prev = idx.checked_sub(1).map(|k| bytes[k]);
                                let next = bytes.get(idx + 1).copied();
                                if prev != Some(b'<')
                                    && next != Some(b'<')
                                    && next != Some(b'=')
                                    && !(prev == Some(b' ') && next == Some(b' '))
                                {
                                    angle_depth += 1;
                                }
                            }
                            b'>' if !saw_open && group_depth == 0 => {
                                let prev = idx.checked_sub(1).map(|k| bytes[k]);
                                let next = bytes.get(idx + 1).copied();
                                if !matches!(prev, Some(b'-' | b'='))
                                    && next != Some(b'=')
                                    && !(prev == Some(b' ') && next == Some(b' '))
                                {
                                    angle_depth = angle_depth.saturating_sub(1);
                                }
                            }
                            b'{' if !saw_open && group_depth == 0 => {
                                saw_open = true;
                                brace_depth += 1;
                            }
                            b'{' if saw_open => brace_depth += 1,
                            b'}' if saw_open => brace_depth -= 1,
                            b'}' | b';' if !saw_open && group_depth == 0 => {
                                ended = true;
                                break;
                            }
                            b',' if !saw_open
                                && !keyword_item
                                && group_depth == 0
                                && angle_depth == 0 =>
                            {
                                ended = true;
                                break;
                            }
                            _ => {}
                        }
                    }
                    if ended || (saw_open && brace_depth <= 0) {
                        j += 1;
                        break;
                    }
                } else if leading_spaces(lines[j]) == indent && code.starts_with('}') {
                    j += 1;
                    break;
                }
                j += 1;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    mask
}

fn strip_vis(s: &str) -> (&str, Option<&str>) {
    if let Some(after) = s.strip_prefix("pub") {
        if let Some(in_paren) = after.strip_prefix('(')
            && let Some(close) = in_paren.find(')')
        {
            return (
                in_paren[close + 1..].trim_start(),
                Some(&s[..4 + close + 1]),
            );
        }
        if after.starts_with(char::is_whitespace) {
            return (after.trim_start(), Some("pub"));
        }
    }
    (s, None)
}

fn strip_vis_and_qualifiers(s: &str) -> (&str, Option<&str>) {
    let (mut s, vis) = strip_vis(s);
    loop {
        let mut advanced = false;
        for kw in ["default", "const", "async", "unsafe"] {
            if let Some(rest) = s.strip_prefix(kw)
                && rest.starts_with(char::is_whitespace)
            {
                s = rest.trim_start();
                advanced = true;
            }
        }
        if let Some(rest) = s.strip_prefix("extern")
            && (rest.starts_with(char::is_whitespace) || rest.starts_with('"'))
        {
            let rest = rest.trim_start();
            s = rest.strip_prefix("\"\"").unwrap_or(rest).trim_start();
            advanced = true;
        }
        if !advanced {
            break;
        }
    }
    (s, vis)
}

fn read_ident(s: &str) -> Option<(&str, &str)> {
    let raw = s.strip_prefix("r#");
    let body = raw.unwrap_or(s);
    let bytes = body.as_bytes();
    let first = *bytes.first()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let len = bytes.iter().take_while(|&&b| is_ident_byte(b)).count();
    let total = if raw.is_some() { 2 + len } else { len };
    Some((&s[..total], &s[total..]))
}

fn fn_name_from_line(code: &str) -> Option<String> {
    let (rest, _) = strip_vis_and_qualifiers(code.trim());
    let after_fn = rest.strip_prefix("fn")?;
    if !after_fn.starts_with(char::is_whitespace) {
        return None;
    }
    let (name, tail) = read_ident(after_fn.trim_start())?;
    let tail = tail.trim_start();
    (tail.starts_with('(') || tail.starts_with('<')).then(|| name.to_string())
}

fn fn_end(lines: &[&str], lexed: &[LexLine], start: usize) -> Option<(usize, usize)> {
    let indent = leading_spaces(lines[start]);
    let mut group_depth: isize = 0;
    let mut open_line = None;
    let mut open_col = 0;

    'find_open: for (j, lex) in lexed.iter().enumerate().skip(start) {
        for (col, b) in lex.code.bytes().enumerate() {
            match b {
                b'(' | b'[' => group_depth += 1,
                b')' | b']' => group_depth -= 1,
                b'{' if group_depth == 0 => {
                    open_line = Some(j);
                    open_col = col;
                    break 'find_open;
                }
                b';' if group_depth == 0 => return None,
                _ => {}
            }
        }
    }
    let open = open_line?;
    let mut depth: isize = 0;
    for b in lexed[open].code[open_col..].bytes() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((open, open));
                }
            }
            _ => {}
        }
    }
    for (j, (line, lex)) in lines.iter().zip(lexed).enumerate().skip(open + 1) {
        if leading_spaces(line) == indent && lex.code.trim_start().starts_with('}') {
            return Some((open, j));
        }
    }
    None
}

fn parse_fns(lines: &[&str], lexed: &[LexLine], is_test: &[bool]) -> Vec<FnSpan> {
    let mut out = Vec::new();
    for (i, (lex, &test)) in lexed.iter().zip(is_test).enumerate() {
        if test {
            continue;
        }
        if let Some(name) = fn_name_from_line(&lex.code)
            && let Some((open_line, end)) = fn_end(lines, lexed, i)
        {
            out.push(FnSpan {
                name,
                start: i,
                open_line,
                end,
            });
        }
    }
    out
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn body_hash(lines: &[&str], lexed: &[LexLine], span: &FnSpan) -> Option<String> {
    if span.end - span.start + 1 < DUP_MIN_LINES || span.end <= span.open_line {
        return None;
    }
    let mut body = String::new();
    let mut non_empty = 0usize;
    let first_raw = lines[span.open_line];
    if let Some(pos) = first_raw.rfind('{') {
        let tail = first_raw[pos + 1..].trim();
        if !tail.is_empty() && !tail.starts_with("//") {
            non_empty += 1;
            body.push_str(tail);
            body.push(' ');
        }
    }
    for (line, lex) in lines[span.open_line + 1..span.end]
        .iter()
        .zip(&lexed[span.open_line + 1..span.end])
    {
        let trimmed = line.trim();
        if trimmed.is_empty() || (lex.code.trim().is_empty() && lex.strings.is_empty()) {
            continue;
        }
        non_empty += 1;
        body.push_str(trimmed);
        body.push(' ');
    }
    if non_empty < DUP_MIN_BODY_LINES {
        return None;
    }
    let normalized: String = body.split_whitespace().collect::<Vec<_>>().join(" ");
    (!normalized.is_empty()).then(|| format!("{:016x}", fnv1a_64(normalized.as_bytes())))
}

fn word_occurrences(haystack: &str, word: &str) -> usize {
    let bytes = haystack.as_bytes();
    haystack
        .match_indices(word)
        .filter(|&(at, _)| {
            let before_ok = at == 0 || !is_ident_byte(bytes[at - 1]);
            let after = at + word.len();
            let after_ok = after == bytes.len() || !is_ident_byte(bytes[after]);
            before_ok && after_ok
        })
        .count()
}

/// How many paths in `code` go through the module `head`.
fn paths_through(code: &str, head: &str) -> usize {
    code.match_indices(&format!("{head}::"))
        .filter(|&(at, _)| at == 0 || !is_ident_byte(code.as_bytes()[at - 1]))
        .count()
}

fn contains_word(haystack: &str, word: &str) -> bool {
    word_occurrences(haystack, word) > 0
}

fn extract_crate_refs(lexed: &[LexLine], is_test: &[bool]) -> Vec<(String, usize)> {
    let mut refs = Vec::new();
    let mut brace_depth: usize = 0;
    let mut expect_item = false;

    for (line_idx, lex) in lexed.iter().enumerate() {
        if is_test[line_idx] {
            brace_depth = 0;
            expect_item = false;
            continue;
        }
        let code = &lex.code;
        let bytes = code.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if brace_depth > 0 {
                match bytes[i] {
                    b'{' => {
                        brace_depth += 1;
                        i += 1;
                    }
                    b'}' => {
                        brace_depth -= 1;
                        if brace_depth == 0 {
                            expect_item = false;
                        }
                        i += 1;
                    }
                    b',' if brace_depth == 1 => {
                        expect_item = true;
                        i += 1;
                    }
                    b if b.is_ascii_whitespace() => i += 1,
                    _ if brace_depth == 1 && expect_item => {
                        if (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_')
                            && let Some((ident, _)) = read_ident(&code[i..])
                        {
                            refs.push((ident.to_string(), line_idx + 1));
                            i += ident.len();
                        } else {
                            i += 1;
                        }
                        expect_item = false;
                    }
                    _ => i += 1,
                }
            } else if bytes[i..].starts_with(b"crate::") && (i == 0 || !is_ident_byte(bytes[i - 1]))
            {
                i += "crate::".len();
                while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'{') {
                    brace_depth = 1;
                    expect_item = true;
                    i += 1;
                } else if i < bytes.len()
                    && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'_')
                    && let Some((ident, _)) = read_ident(&code[i..])
                {
                    refs.push((ident.to_string(), line_idx + 1));
                    i += ident.len();
                }
            } else {
                i += 1;
            }
        }
    }
    refs
}

fn count_px_gt_one(code: &str) -> usize {
    let bytes = code.as_bytes();
    let mut count = 0;
    for (at, _) in code.match_indices("px(") {
        if at > 0 && (is_ident_byte(bytes[at - 1]) || bytes[at - 1] == b'.') {
            continue;
        }
        let rest = code[at + 3..].trim_start();
        let num_len = rest
            .bytes()
            .take_while(|b| b.is_ascii_digit() || *b == b'.')
            .count();
        if num_len == 0 {
            continue;
        }
        let num_str = &rest[..num_len];
        if !num_str.bytes().any(|b| b.is_ascii_digit()) {
            continue;
        }
        let tail = rest[num_len..].trim_start();
        let tail = tail
            .strip_prefix("f32")
            .or_else(|| tail.strip_prefix("f64"))
            .unwrap_or(tail)
            .trim_start();
        if tail.starts_with(')')
            && let Ok(val) = num_str.parse::<f64>()
            && val > 1.0
        {
            count += 1;
        }
    }
    count
}

fn count_fs_uses(code: &str) -> usize {
    let bytes = code.as_bytes();
    let mut count = 0;
    for (at, _) in code.match_indices("fs::") {
        if at > 0 && is_ident_byte(bytes[at - 1]) {
            continue;
        }
        if at >= 2 && &bytes[at - 2..at] == b"::" {
            let before = &bytes[..at - 2];
            let ok_std = before.ends_with(b"std")
                && (before.len() == 3 || !is_ident_byte(before[before.len() - 4]));
            if !ok_std {
                continue;
            }
        }
        count += 1;
    }
    count
}

fn read_baseline(name: &str) -> BTreeMap<(String, String), usize> {
    let path = baseline_dir().join(format!("{name}.txt"));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let mut map = BTreeMap::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(k1) = parts.next() else { continue };
        let Some(k2) = parts.next() else {
            panic!("{}:{}: expected 3 columns", path.display(), idx + 1);
        };
        let Some(cap) = parts.next().and_then(|n| n.parse::<usize>().ok()) else {
            panic!("{}:{}: invalid count", path.display(), idx + 1);
        };
        map.insert((k1.to_string(), k2.to_string()), cap);
    }
    map
}

fn write_baseline(name: &str, entries: &BTreeMap<(String, String), usize>) {
    let dir = baseline_dir();
    fs::create_dir_all(&dir).expect("create baseline dir");
    let path = dir.join(format!("{name}.txt"));
    let mut out = String::new();
    for ((k1, k2), val) in entries {
        writeln!(out, "{k1} {k2} {val}").unwrap();
    }
    fs::write(&path, out).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
}

fn check_baseline(
    name: &str,
    actual: &BTreeMap<(String, String), usize>,
    limit_for: impl Fn(&str, &str) -> usize,
    details: &HashMap<(String, String), String>,
    fix: &str,
) {
    if std::env::var("BLESS").as_deref() == Ok("1") {
        write_baseline(name, actual);
        return;
    }
    let baseline = read_baseline(name);
    let mut errors = Vec::new();

    for (key, &val) in actual {
        let lim = limit_for(&key.0, &key.1);
        let note = details
            .get(key)
            .map_or_else(String::new, |d| format!(" ({d})"));
        match baseline.get(key) {
            None => errors.push(format!(
                "new violation: {} {} = {val} (limit {lim}){note} — {fix}",
                key.0, key.1
            )),
            Some(&cap) if val > cap => errors.push(format!(
                "exceeded baseline: {} {} = {val} > cap {cap} (limit {lim}){note} — {fix}",
                key.0, key.1
            )),
            Some(&cap) if val < cap => errors.push(format!(
                "stale baseline: {} {} = {val} < cap {cap} — run `BLESS=1 cargo test -p detached-core --test structure` to shrink it",
                key.0, key.1
            )),
            Some(_) => {}
        }
    }
    for (key, &cap) in &baseline {
        if !actual.contains_key(key) {
            errors.push(format!(
                "stale baseline: {} {} (cap {cap}) is now clean — run `BLESS=1 cargo test -p detached-core --test structure` to remove it",
                key.0, key.1
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "structure check `{name}` failed ({} issue(s)):\n{}",
        errors.len(),
        errors.join("\n")
    );
}

#[test]
fn files() {
    let mut actual = BTreeMap::new();
    for file in collect_sources() {
        let lines = file.text.lines().count();
        let (kind, limit) = if file.is_test_file {
            ("test", TEST_FILE_LIMIT)
        } else {
            ("src", NON_TEST_FILE_LIMIT)
        };
        if lines > limit {
            actual.insert((file.key, kind.to_string()), lines);
        }
    }
    check_baseline(
        "files",
        &actual,
        |_, kind| {
            if kind == "test" {
                TEST_FILE_LIMIT
            } else {
                NON_TEST_FILE_LIMIT
            }
        },
        &HashMap::new(),
        "split it; do not raise the baseline",
    );
}

#[test]
fn fns() {
    let mut actual = BTreeMap::new();
    let mut details = HashMap::new();
    for file in collect_sources() {
        if file.is_test_file {
            continue;
        }
        let lines: Vec<&str> = file.text.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, false);
        let mut seen: HashMap<String, usize> = HashMap::new();
        for span in parse_fns(&lines, &lexed, &is_test) {
            let len = span.end - span.start + 1;
            if len > FN_LINE_LIMIT {
                let count = seen.entry(span.name.clone()).or_insert(0);
                *count += 1;
                let fn_key = if *count == 1 {
                    span.name
                } else {
                    format!("{}#{count}", span.name)
                };
                let key = (file.key.clone(), fn_key);
                details.insert(key.clone(), format!("line {}", span.start + 1));
                actual.insert(key, len);
            }
        }
    }
    check_baseline(
        "fns",
        &actual,
        |_, _| FN_LINE_LIMIT,
        &details,
        "split it; do not raise the baseline",
    );
}

#[test]
fn order() {
    let mut actual: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut details: HashMap<(String, String), String> = HashMap::new();

    for file in collect_sources() {
        let order = match file.crate_name.as_str() {
            _ if file.is_test_file => continue,
            "app" => APP_ORDER,
            "kit" => KIT_ORDER,
            _ => continue,
        };
        let place = |module: &str| order.iter().position(|&m| m == module);
        let parts = path_components(&file.rel_path);
        if parts.get(2).map(String::as_str) != Some("src") {
            continue;
        }
        let Some(first) = parts.get(3).map(String::as_str) else {
            continue;
        };
        if matches!(first, "lib.rs" | "main.rs" | "bin" | "stage.rs") {
            continue;
        }
        let from_mod = first.strip_suffix(".rs").unwrap_or(first);
        let Some(from_idx) = place(from_mod) else {
            panic!(
                "Declare `{from_mod}` in the order of its crate ({})",
                file.key
            );
        };
        let lines: Vec<&str> = file.text.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, false);
        for (target, line_no) in extract_crate_refs(&lexed, &is_test) {
            if let Some(to_idx) = place(&target)
                && to_idx > from_idx
            {
                let key = (from_mod.to_string(), target);
                *actual.entry(key.clone()).or_insert(0) += 1;
                details
                    .entry(key)
                    .or_insert_with(|| format!("{}:{line_no}", file.key));
            }
        }
    }
    check_baseline(
        "order",
        &actual,
        |_, _| 0,
        &details,
        "use a lower module, Doc, action or registry; do not raise the baseline",
    );
}

#[test]
fn shape() {
    let mut actual: BTreeMap<(String, String), usize> = BTreeMap::new();
    for file in collect_sources() {
        if file.is_test_file || file.crate_name != "app" {
            continue;
        }
        let parts = path_components(&file.rel_path);
        if parts.get(2).map(String::as_str) != Some("src") {
            continue;
        }
        let is_feature_root = match parts.as_slice() {
            [_, _, _, name] => name
                .strip_suffix(".rs")
                .is_some_and(|v| VERTICALS.contains(&v)),
            [_, _, _, dir, name] => name == "mod.rs" && VERTICALS.contains(&dir.as_str()),
            _ => false,
        };
        let is_api_rs = parts.last().map(String::as_str) == Some("api.rs");
        if !is_feature_root && !is_api_rs {
            continue;
        }
        let lines: Vec<&str> = file.text.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, false);

        for (i, line) in lines.iter().enumerate() {
            if is_test[i] {
                continue;
            }
            let code = lexed[i].code.trim_end();
            if is_feature_root && leading_spaces(line) == 0 {
                let (after_vis, vis) = strip_vis_and_qualifiers(code);
                if matches!(vis, Some("pub" | "pub(crate)")) {
                    if let Some(rest) = after_vis.strip_prefix("fn")
                        && rest.starts_with(char::is_whitespace)
                        && let Some((name, _)) = read_ident(rest.trim_start())
                        && name != "register"
                    {
                        *actual
                            .entry(("pub_item".into(), file.key.clone()))
                            .or_insert(0) += 1;
                    } else if let Some(rest) = after_vis.strip_prefix("mod")
                        && rest.starts_with(char::is_whitespace)
                        && let Some((name, _)) = read_ident(rest.trim_start())
                        && name != "api"
                    {
                        *actual
                            .entry(("pub_item".into(), file.key.clone()))
                            .or_insert(0) += 1;
                    }
                }
            }
            if is_api_rs {
                let trimmed = code.trim_start();
                if let Some(after_impl) = trimmed.strip_prefix("impl")
                    && (after_impl.starts_with(char::is_whitespace) || after_impl.starts_with('<'))
                    && contains_word(after_impl, "Render")
                    && contains_word(after_impl, "for")
                {
                    *actual
                        .entry(("impl_render".into(), file.key.clone()))
                        .or_insert(0) += 1;
                }
            }
        }
    }
    check_baseline(
        "shape",
        &actual,
        |_, _| 0,
        &HashMap::new(),
        "expose through api.rs and keep views out of api.rs; do not raise the baseline",
    );
}

#[test]
fn seam() {
    let mut actual: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut proto_leaks = Vec::new();

    for file in collect_sources() {
        if file.is_test_file || matches!(file.crate_name.as_str(), "core" | "acp") {
            continue;
        }
        let lines: Vec<&str> = file.text.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, false);

        for (i, lex) in lexed.iter().enumerate() {
            if is_test[i] {
                continue;
            }
            for &word in PROTOCOL_WORDS {
                if contains_word(lines[i], word) {
                    proto_leaks.push(format!("{}:{}: {word}", file.key, i + 1));
                }
            }
            let literal_count = lex
                .strings
                .iter()
                .filter(|s| {
                    let low = s.to_ascii_lowercase();
                    PROVIDER_LITERALS.iter().any(|&p| low.contains(p))
                })
                .count();
            if literal_count > 0 {
                *actual
                    .entry(("literal".into(), file.key.clone()))
                    .or_insert(0) += literal_count;
            }
            let const_count: usize = PROVIDER_CONSTS
                .iter()
                .map(|c| word_occurrences(&lex.code, c))
                .sum();
            if const_count > 0 {
                *actual
                    .entry(("const".into(), file.key.clone()))
                    .or_insert(0) += const_count;
            }
            let is_match_line = lex.code.contains("=>")
                || lex.code.contains('|')
                || lex.code.contains("==")
                || lex.code.contains("!=")
                || lex.code.contains("matches!");
            let tool_count = lex
                .strings
                .iter()
                .filter(|s| {
                    TOOL_WIRE_ALWAYS.contains(&s.as_str())
                        || (is_match_line && TOOL_WIRE_PATTERN.contains(&s.as_str()))
                })
                .count();
            if tool_count > 0 {
                *actual.entry(("tool".into(), file.key.clone())).or_insert(0) += tool_count;
            }
        }
    }
    assert!(
        proto_leaks.is_empty(),
        "protocol words above the seam (must stay at 0):\n{}",
        proto_leaks.join("\n")
    );
    check_baseline(
        "seam",
        &actual,
        |_, _| 0,
        &HashMap::new(),
        "read Provider fields or core::backend types; do not raise the baseline",
    );
}

#[test]
fn patterns() {
    let mut actual: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut bump = |pat: &str, file_key: &str, n: usize| {
        if n > 0 {
            *actual
                .entry((pat.to_string(), file_key.to_string()))
                .or_insert(0) += n;
        }
    };

    for file in collect_sources() {
        let parts = path_components(&file.rel_path);
        if file.crate_name == "app"
            && parts.get(2).map(String::as_str) == Some("src")
            && parts.len() > 4
            && let Some(fname) = parts.last().map(String::as_str)
            && GRAB_BAG_FILES.contains(&fname)
        {
            bump("grab_bag_file", &file.key, 1);
        }

        let lines: Vec<&str> = file.text.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, file.is_test_file);
        let ui_side = matches!(file.crate_name.as_str(), "app" | "kit");
        let is_activity_home = file.key == "crates/kernel/src/activity.rs";
        let is_tooltip_home = file.key == "crates/kit/src/controls/tip.rs";
        let is_fmt_home = file.key == "crates/kit/src/fmt.rs";

        let mut comment_run = 0usize;
        for (i, lex) in lexed.iter().enumerate() {
            if lex.plain_line_comment {
                comment_run += 1;
                if comment_run == 4 {
                    bump("comment_block", &file.key, 1);
                }
            } else {
                comment_run = 0;
            }
            if !lex.comments.is_empty()
                && ["TODO", "FIXME", "HACK"]
                    .iter()
                    .any(|&m| contains_word(&lex.comments, m))
            {
                bump("todo_marker", &file.key, 1);
            }
            let allow_count =
                lex.code.matches("#[allow(").count() + lex.code.matches("#![allow(").count();
            bump("allow_attr", &file.key, allow_count);

            if is_test[i] {
                bump(
                    "test_sleep",
                    &file.key,
                    lex.code.matches("thread::sleep").count(),
                );
                // Other tests read the environment of the process at the same time.
                let set = ["env::set_var(", "env::remove_var("];
                let set = set.map(|f| lex.code.matches(f).count());
                bump("test_set_env", &file.key, set.iter().sum());
                continue;
            }

            if !is_activity_home && lex.code.contains("Activity::global(cx).update(") {
                let end = (i + 2).min(lexed.len() - 1);
                if (i..=end).any(|j| !is_test[j] && lexed[j].code.contains(".say(")) {
                    bump("activity_say", &file.key, 1);
                }
            }
            if !is_tooltip_home {
                bump(
                    "tooltip_elem",
                    &file.key,
                    lex.code.matches("Tooltip::element(").count(),
                );
            }
            if leading_spaces(lines[i]) == 0
                && let Some(fn_name) = fn_name_from_line(&lex.code)
            {
                if fn_name == "say" && !is_activity_home {
                    bump("fn_say", &file.key, 1);
                } else if fn_name == "tooltip" && !is_tooltip_home {
                    bump("fn_tooltip", &file.key, 1);
                } else if LOCAL_FMT_FNS.contains(&fn_name.as_str()) && !is_fmt_home {
                    bump("local_fmt", &file.key, 1);
                }
            }
            let by_hand = |s: &&String| HAND_FMT.iter().any(|part| s.contains(part));
            if ui_side && !is_fmt_home {
                bump(
                    "local_fmt",
                    &file.key,
                    lex.strings.iter().filter(by_hand).count(),
                );
            }
            if file.key != "crates/kit/src/tokens.rs" {
                bump("px_literal", &file.key, count_px_gt_one(&lex.code));
            }
            if file.crate_name == "app" {
                for head in OLD_PATHS {
                    bump(
                        &format!("path_{head}"),
                        &file.key,
                        paths_through(&lex.code, head),
                    );
                }
            }
            if ui_side {
                bump("fs_io", &file.key, count_fs_uses(&lex.code));
                bump(
                    "command_new",
                    &file.key,
                    word_occurrences(&lex.code, "Command::new"),
                );
            }
        }
    }
    // Apart from the rest, which the ratchet compares with main.
    let (paths, patterns) = actual
        .into_iter()
        .partition(|((m, _), _)| m.starts_with("path_"));
    let check = |name, found, fix| check_baseline(name, found, |_, _| 0, &HashMap::new(), fix);
    check(
        "patterns",
        &patterns,
        "use the shared home or theme token; do not raise the baseline",
    );
    check(
        "paths",
        &paths,
        "take it from `kit`; do not raise the baseline",
    );
}

#[test]
fn dups() {
    let mut groups: HashMap<String, Vec<(String, String, usize)>> = HashMap::new();
    for file in collect_sources() {
        if file.is_test_file {
            continue;
        }
        let lines: Vec<&str> = file.text.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, false);
        for span in parse_fns(&lines, &lexed, &is_test) {
            if let Some(hash) = body_hash(&lines, &lexed, &span) {
                groups
                    .entry(hash)
                    .or_default()
                    .push((file.key.clone(), span.name, span.start + 1));
            }
        }
    }
    let mut actual = BTreeMap::new();
    let mut details = HashMap::new();
    for (hash, mut members) in groups {
        if members.len() < 2 {
            continue;
        }
        members.sort();
        let first = format!("{}::{}", members[0].0, members[0].1);
        let key = (hash, first);
        let locs = members
            .iter()
            .map(|(p, n, l)| format!("{p}:{l} {n}"))
            .collect::<Vec<_>>()
            .join(", ");
        details.insert(key.clone(), locs);
        actual.insert(key, members.len());
    }
    check_baseline(
        "dups",
        &actual,
        |_, _| 0,
        &details,
        "extract one shared function; do not raise the baseline",
    );
}

/// The product is "Claude Agent" to a person, and the login its CLI keeps in the Keychain under the
/// other name is not for the app.
#[test]
fn names() {
    let mut files = collect_sources().into_iter().filter(|f| !f.is_test_file);
    let found = files.find(|f| f.text.contains("Claude Code"));
    assert_eq!(found.map(|f| f.key), None);
}

/// The tests of the app by the names cargo gives them; an ignored one guards nothing.
fn screen_tests() -> HashSet<String> {
    let mut tests = HashSet::new();
    for file in collect_sources() {
        let Some(path) = file.key.strip_prefix("crates/app/tests/") else {
            continue;
        };
        let module = path.trim_end_matches(".rs").replace('/', "::");
        screen_tests_in(&module, &file.text, &mut tests);
    }
    tests
}

fn screen_tests_in(module: &str, text: &str, tests: &mut HashSet<String>) {
    let (mut marked, mut ignored, mut everywhere) = (false, false, false);
    for line in text.lines().map(str::trim) {
        // `everywhere!(name, …)`, or attributes and the name on the next lines.
        everywhere |= line.starts_with("everywhere!(");
        let line = line.trim_start_matches("everywhere!(");
        ignored |= line.starts_with("#[ignore");
        if everywhere {
            if line.is_empty() || line.starts_with("#[") {
                continue;
            }
            if !ignored {
                let name = line.split(',').next().unwrap_or_default();
                tests.insert(format!("{module}::{name}"));
            }
            (marked, ignored, everywhere) = (false, false, false);
        }
        marked |= line.starts_with("#[gpui_kit::test") || line == "#[test]";
        if let Some(name) = fn_name_from_line(line) {
            if marked && !ignored {
                tests.insert(format!("{module}::{name}"));
            }
            (marked, ignored) = (false, false);
        }
    }
}

/// Whether `tests` has every test that `line` names behind its last colon.
fn ability_held(line: &str, tests: &HashSet<String>) -> bool {
    let named = line.rsplit(": ").next().unwrap_or_default();
    let mut named = named.split('`').skip(1).step_by(2).peekable();
    named.peek().is_some() && named.all(|test| tests.contains(test))
}

#[test]
fn abilities() {
    let tests = screen_tests();
    let list = fs::read_to_string(repo_root().join("docs/ABILITIES.md")).unwrap();
    let lines = list.lines().filter(|line| line.starts_with("- "));
    let gone: Vec<_> = lines.filter(|line| !ability_held(line, &tests)).collect();
    assert!(
        gone.is_empty(),
        "docs/ABILITIES.md: no test holds these. Name the test that does it now; a line leaves only by the owner's word:\n{}",
        gone.join("\n")
    );
}

#[test]
fn an_ability_is_held_by_all_its_tests_and_by_no_ignored_one() {
    let src = "\
everywhere!(one, |p| {});
everywhere!(
    #[cfg(unix)]
    two,
    |p| {}
);
everywhere!(
    #[ignore = \"later\"]
    off,
    |p| {}
);
#[test]
fn three() {}
#[ignore]
#[test]
fn off_too() {}
";
    let mut tests = HashSet::new();
    screen_tests_in("m", src, &mut tests);
    assert_eq!(
        tests,
        ["m::one", "m::two", "m::three"].map(Into::into).into()
    );
    for (line, held) in [
        ("- Commands under `/`: `m::one`, `m::two`", true),
        ("- The first is gone: `m::gone`, `m::one`", false),
        ("- One is ignored: `m::one`, `m::off`", false),
        ("- No test under `/`: nothing", false),
    ] {
        assert_eq!(ability_held(line, &tests), held, "{line}");
    }
}

#[test]
fn parses_function_bounds() {
    let src = "\
pub fn single() { do_work(); }

pub(crate) async fn multi(
    a: [u8; 4],
    b: &str,
) -> Result<()> {
    let brace = \"}\";
    let ch = '}';
    if a[0] > 0 {
        inner();
    }
    Ok(())
}

trait Api {
    fn decl_only(&self);
    fn default_impl(&self) {
        call();
    }
}
";
    let lines: Vec<&str> = src.lines().collect();
    let lexed = lex_file(&lines);
    let is_test = test_mask(&lines, &lexed, false);
    let fns = parse_fns(&lines, &lexed, &is_test);
    let got: Vec<(&str, usize, usize)> = fns
        .iter()
        .map(|f| (f.name.as_str(), f.start + 1, f.end + 1))
        .collect();
    assert_eq!(
        got,
        vec![("single", 1, 1), ("multi", 3, 13), ("default_impl", 17, 19),]
    );
}

#[test]
fn detects_test_code_lines() {
    let src = "\
#[cfg(test)]
mod tests;

pub fn prod_one() {}

#[cfg(test)]
pub(crate) fn helper() {
    let _ = 1;
}

pub fn prod_two() {}

#[cfg(all(test, unix))]
mod inline_tests {
    #[test]
    fn a() {}
}

#[gpui::test]
fn kernel_test() {
    let _ = 2;
}

struct Adapter {
    #[cfg(test)]
    pid: u32,
    #[cfg(test)]
    map: HashMap<String, Vec<u8>>,
    live: bool,
    #[cfg(test)]
    tail_field: u8
}

enum Call {
    Live,
    #[cfg(test)]
    TestWrite,
}

fn dispatch(c: Call) -> bool {
    let _ = Adapter {
        #[cfg(test)]
        pid,
        live: true,
    };
    let fast = match c {
        Call::Live => false,
        #[cfg(test)]
        Call::TestWrite => true,
    };
    match c {
        #[cfg(test)]
        Call::TestWrite => {
            let _ = fast;
            true
        }
        _ => fast,
    }
}

#[cfg(test)]
fn with_where<T, U>()
where
    T: Clone,
    U: Copy,
{
    let _ = 42;
}

pub fn prod_three() {}
";
    let lines: Vec<&str> = src.lines().collect();
    let lexed = lex_file(&lines);
    let mask = test_mask(&lines, &lexed, false);
    let masked = |needle: &str| {
        let idx = lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("missing line `{needle}`"));
        mask[idx]
    };
    assert!(masked("mod tests;"));
    assert!(!masked("pub fn prod_one"));
    assert!(masked("fn helper()"));
    assert!(!masked("pub fn prod_two"));
    assert!(masked("mod inline_tests"));
    assert!(masked("fn a()"));
    assert!(masked("fn kernel_test()"));
    assert!(masked("let _ = 2;"));
    assert!(!masked("struct Adapter"));
    assert!(masked("pid: u32,"));
    assert!(masked("map: HashMap<String, Vec<u8>>,"));
    assert!(!masked("live: bool,"));
    let tail_idx = lines.iter().position(|l| l.contains("tail_field")).unwrap();
    assert!(mask[tail_idx]);
    assert!(!mask[tail_idx + 1]);
    assert!(!masked("enum Call"));
    assert!(!masked("Live,"));
    assert!(masked("TestWrite,"));
    assert!(!masked("fn dispatch"));
    assert!(masked("        pid,"));
    assert!(!masked("live: true,"));
    assert!(!masked("Call::Live => false,"));
    assert!(masked("Call::TestWrite => true,"));
    assert!(masked("let _ = fast;"));
    assert!(!masked("_ => fast,"));
    assert!(masked("let _ = 42;"));
    assert!(!masked("pub fn prod_three"));

    assert!(is_test_file(Path::new("crates/core/src/jira/tests.rs")));
    assert!(is_test_file(Path::new("crates/app/tests/chat.rs")));
    assert!(is_test_file(Path::new("crates/core/src/testutil/api.rs")));
    assert!(is_test_file(Path::new(
        "crates/core/src/bin/fake_agent_host.rs"
    )));
    assert!(is_test_file(Path::new(
        "crates/fakes/src/bin/fake_claude.rs"
    )));
    assert!(is_test_file(Path::new("crates/fakes/src/lib.rs")));
    assert!(is_test_file(Path::new("crates/forge-fake/src/lib.rs")));
    assert!(!is_test_file(Path::new("crates/app/src/chat/view.rs")));
    assert!(!is_test_file(Path::new("crates/cli/src/main.rs")));
}

#[test]
fn hashes_normalized_function_bodies() {
    let a = "\
fn alpha(x: i32) -> i32 {
    let y = x + 1;
    let z = y * 2;
    let w = z - 3;
    w + 4
}
";
    let b = "\
fn beta(x: i32) -> i32 {
        let y = x + 1;
        let z = y * 2;

        let w = z - 3;
        w + 4
}
";
    let c = "\
fn gamma(x: i32) -> i32 {
    let y = x + 1;
    let z = y * 3;
    let w = z - 3;
    w + 4
}
";
    let raw_a = "\
fn prompt_a() -> &'static str {
    let tag = \"v1\";
    let a = 1;
    let _ = (tag, a);
    r#\"
first prompt
\"#
}
";
    let raw_b = "\
fn prompt_b() -> &'static str {
    let tag = \"v1\";
    let a = 1;
    let _ = (tag, a);
    r#\"
other prompt
\"#
}
";
    let hash_of = |src: &str| {
        let lines: Vec<&str> = src.lines().collect();
        let lexed = lex_file(&lines);
        let is_test = test_mask(&lines, &lexed, false);
        let fns = parse_fns(&lines, &lexed, &is_test);
        body_hash(&lines, &lexed, &fns[0])
    };
    assert_eq!(hash_of(a), hash_of(b));
    assert!(hash_of(a).is_some());
    assert_ne!(hash_of(a), hash_of(c));
    assert!(hash_of(raw_a).is_some());
    assert_ne!(hash_of(raw_a), hash_of(raw_b));
}

#[test]
fn parses_crate_refs_and_px_literals() {
    let src = "\
use crate::{
    actions,
    council as app_council,
    dock::{self, AppSpec},
    shell,
};
fn demo() {
    crate::chat::show();
}
";
    let lines: Vec<&str> = src.lines().collect();
    let lexed = lex_file(&lines);
    let is_test = test_mask(&lines, &lexed, false);
    let refs: Vec<String> = extract_crate_refs(&lexed, &is_test)
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    assert_eq!(refs, vec!["actions", "council", "dock", "shell", "chat"]);

    let code = "use gpui_kit::base::{Button}; base::x(database::y(), dock::z())";
    assert_eq!(OLD_PATHS.map(|head| paths_through(code, head)), [2, 0, 1]);

    assert_eq!(count_px_gt_one(".px(space::MD).h(px(0.)).w(px(1.0))"), 0);
    assert_eq!(
        count_px_gt_one("size(px(1400.), gpui_kit::px(88.)).border(px(1.5))"),
        3
    );
    assert_eq!(
        word_occurrences("use a::{CLAUDE, CODEX, CLAUDE};", "CLAUDE"),
        2
    );
    assert_eq!(word_occurrences("CLAUDE_CODE", "CLAUDE"), 0);
}

#[test]
fn hands_off_and_not_run_wiring() {
    let root = repo_root();
    let scripts = root.join("scripts");
    for name in ["hands-off.sh", "hands-off-panel.js", "LICENSE-shellio.txt"] {
        assert!(scripts.join(name).is_file(), "missing scripts/{name}");
    }
    let read = |path: PathBuf| {
        fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
    };

    let hands_off = read(scripts.join("hands-off.sh"));
    for needle in [
        "HANDS_OFF",
        "HANDS_OFF_DRY",
        "hands-off-panel.js",
        "not_run:",
    ] {
        assert!(
            hands_off.contains(needle),
            "scripts/hands-off.sh missing `{needle}`"
        );
    }

    let e2e = read(scripts.join("e2e-app.sh"));
    let pkg = e2e
        .find("scripts/package.sh")
        .expect("e2e-app builds packages");
    let gate = e2e
        .rfind("hands-off.sh --gate")
        .expect("e2e-app runs hands-off gate");
    let open = e2e.find("open -n -W").expect("e2e-app launches app");
    assert!(
        pkg < gate && gate < open,
        "e2e-app must gate after build and before open"
    );
    assert!(
        e2e.contains("hands-off.sh --release"),
        "e2e-app missing release call"
    );
    assert!(e2e.contains("not_run:"), "e2e-app missing not_run:");

    let makefile = read(root.join("Makefile"));
    let recipe = |target: &str| {
        makefile
            .lines()
            .skip_while(|&l| l != target)
            .take_while(|l| !l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    };
    let drive = recipe("drive:");
    assert!(
        drive.contains("hands-off.sh"),
        "Makefile drive missing hands-off.sh"
    );
    assert!(
        drive.contains("not_run:"),
        "Makefile drive missing not_run:"
    );
    let smoke = recipe("smoke:");
    assert!(
        smoke.contains("not_run:"),
        "Makefile smoke missing not_run:"
    );

    for name in [
        "check-linux-docker.sh",
        "check-linux.sh",
        "linux-stand.sh",
        "ratchet.sh",
        "agent-ci.sh",
    ] {
        let text = read(scripts.join(name));
        assert!(text.contains("not_run:"), "scripts/{name} missing not_run:");
    }
}
