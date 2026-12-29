//! Gives a variable its value: in an env file, in the env store or in memory.

use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::de::{DeserializeOwned, IgnoredAny};
use serde_json::Value;

use super::env::{self, PUBLIC_FILE};
use crate::error::{Error, Result};
use crate::git::diff::{TextWrite, save_text_in, text_version};
use crate::plugins::files::Keep;
use crate::secrets::{self, Place};
use crate::settings::repo_defaults::{self, At};
use crate::state::AppState;

/// Gives the variable `name` a value in `environment` for the files beside `path`.
pub fn keep<'a>(
    state: &AppState,
    at: impl Into<At<'a>>,
    environment: Option<&str>,
    (name, value): (&str, &str),
    to: Keep,
) -> Result<()> {
    let at = at.into();
    let odd = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '{' | '}');
    if name.is_empty() || name.contains(odd) {
        let why = "A variable's name has no spaces and no braces";
        return Err(Error::Other(why.into()));
    }
    let environment = environment.unwrap_or_default();
    if environment.is_empty() && to != Keep::Once {
        return Err(Error::Other("Choose an environment first".into()));
    }
    let mut left = Ok(());
    match to {
        Keep::File => save_to_file(state, at, environment, (name, value))?,
        Keep::Secret => {
            let set = [(name.into(), value.into())];
            // Only a repository of no workspace has no level of its own.
            let settings = state.get_settings();
            let place = match (repo_defaults::place(&settings, at), at.workspace) {
                (None, _) => Place::Everywhere,
                (Some(_), Some(ws)) if !ws.is_empty() => Place::repository(&settings, ws, at.path)?,
                (Some((ws, repo)), _) => Place::Repository(ws, repo),
            };
            secrets::change(state, &place, environment, &set, &[])?;
            left = take_from_files(state, at.path, environment, name);
        }
        Keep::Once => {}
    }
    // A value for this time would stand before the one that is saved.
    let once = (to == Keep::Once).then_some(value);
    let repo = env::repo_key(state, at.path);
    (state.plugin_files).keep_once(repo, environment, name, once);
    left
}

/// Takes the plain value of what is a secret from now on out of the files that go into commits, and
/// fails with where one stays.
fn take_from_files(state: &AppState, path: &Path, environment: &str, name: &str) -> Result<()> {
    let mut shared = vec![];
    for dir in dirs_of(path) {
        let file = dir.join(PUBLIC_FILE);
        let stays = |why: String| {
            let file = file.display();
            Error::Other(format!(
                "`{name}` is kept in Detached, but {file} still has a value of it: {why}"
            ))
        };
        let Some((text, json)) = env::read_file(&file).map_err(|e| stays(e.to_string()))? else {
            continue;
        };
        if let Some(left) = without_variable(&text, environment, name) {
            match save_text_in(state, &file, &left, Some(Some(text_version(&text)))) {
                Ok(TextWrite::Saved(_)) => {}
                Ok(TextWrite::Conflict(_)) => return Err(stays("it has just changed".into())),
                Err(e) => return Err(stays(e.to_string())),
            }
        }
        if json[env::SHARED_ENV].get(name).is_some() {
            shared.push(stays("other environments use it from `$shared`".into()));
        }
    }
    shared.into_iter().next().map_or(Ok(()), Err)
}

/// The folders whose env files `path` reads, from the root of its repository down.
fn dirs_of(path: &Path) -> Vec<PathBuf> {
    env::env_dirs(
        env::repo_root(path).as_deref(),
        env::existing_dir(path).as_deref(),
    )
}

fn save_to_file(state: &AppState, at: At, environment: &str, variable: (&str, &str)) -> Result<()> {
    let path = at.path;
    let envs = env::load_all(state, at)?;
    let now = envs.iter().find(|env| env.name == environment);
    if let Some(place) = now.and_then(|env| env.saved_secret(variable.0)) {
        let why = format!("`{}` is a secret already: {place}", variable.0);
        return Err(Error::Other(why));
    }
    let dirs = dirs_of(path);
    let nearest = dirs
        .last()
        .ok_or_else(|| Error::Other(format!("{} has no folder", path.display())))?;
    let mut found = None;
    for dir in dirs.iter().rev() {
        let file = dir.join(PUBLIC_FILE);
        let Some((text, json)) = env::read_file(&file)? else {
            continue;
        };
        let has = json.get(environment).is_some();
        if has || found.is_none() {
            found = Some((file, text));
        }
        if has {
            break;
        }
    }
    let base = found.as_ref().map(|(_, text)| text_version(text));
    let (file, text) = found.unwrap_or_else(|| (nearest.join(PUBLIC_FILE), "{}\n".into()));
    let text = with_variable(&text, environment, variable).ok_or_else(|| {
        let file = file.display();
        Error::Other(format!("`{environment}` in {file} is not a JSON object"))
    })?;
    match save_text_in(state, &file, &text, Some(base))? {
        TextWrite::Saved(_) => Ok(()),
        TextWrite::Conflict(_) => Err(Error::Other(format!(
            "{} has just changed, try again",
            file.display()
        ))),
    }
}

/// `text` with one more value; all else in it stays as it is written.
fn with_variable(text: &str, environment: &str, (name, value): (&str, &str)) -> Option<String> {
    let value = Value::from(value).to_string();
    match find(&members(text, 0)?, environment) {
        Some(env) => with_member(text, env.value.start, (name, &value), "  "),
        None => {
            let env = format!("{{\n    {}: {value}\n  }}", Value::from(name));
            with_member(text, 0, (environment, &env), "")
        }
    }
}

/// Sets a member of the object at `at`, whose lines begin with `indent`.
fn with_member(text: &str, at: usize, (key, value): (&str, &str), indent: &str) -> Option<String> {
    let members = members(text, at)?;
    let new = format!("{}: {value}", Value::from(key));
    let (span, new) = if let Some(old) = find(&members, key) {
        (old.value.clone(), value.to_owned())
    } else if let Some(last) = members.last() {
        let before = text[..last.start].trim_end().len();
        let gap = &text[before..last.start];
        (last.value.end..last.value.end, format!(",{gap}{new}"))
    } else {
        let start = at + text[at..].find('{')? + 1;
        let end = start + text[start..].find('}')?;
        (start..end, format!("\n{indent}  {new}\n{indent}"))
    };
    Some(format!("{}{new}{}", &text[..span.start], &text[span.end..]))
}

/// `text` without the variable, however often it is written; `None` when it has none.
fn without_variable(text: &str, environment: &str, name: &str) -> Option<String> {
    let mut left = None;
    loop {
        let text = left.as_deref().unwrap_or(text);
        let next = members(text, 0)?
            .iter()
            .filter(|env| env.key == environment)
            .find_map(|env| without_member(text, env.value.start, name));
        match next {
            Some(next) => left = Some(next),
            None => return left,
        }
    }
}

fn without_member(text: &str, at: usize, key: &str) -> Option<String> {
    let members = members(text, at)?;
    let n = members.iter().position(|member| member.key == key)?;
    let span = match (n.checked_sub(1), members.get(n + 1)) {
        (Some(before), _) => members[before].value.end..members[n].value.end,
        (None, Some(next)) => members[n].start..next.start,
        (None, None) => {
            let end = members[n].value.end;
            at + 1..end + text[end..].find('}')?
        }
    };
    Some(format!("{}{}", &text[..span.start], &text[span.end..]))
}

struct Member {
    key: String,
    start: usize,
    value: Range<usize>,
}

/// The last of a name counts, as for all who read JSON.
fn find<'a>(members: &'a [Member], key: &str) -> Option<&'a Member> {
    members.iter().rfind(|member| member.key == key)
}

/// The members of the object at `at`, by their places in `text`; `None` when it is no object.
fn members(text: &str, at: usize) -> Option<Vec<Member>> {
    let skip = |at: usize| text.len() - text[at..].trim_start().len();
    let mut at = skip(at);
    let mut members = Vec::new();
    if !text[at..].starts_with('{') {
        return None;
    }
    loop {
        let start = skip(at + 1);
        if text[start..].starts_with('}') {
            return Some(members);
        }
        let (key, end) = json_at::<String>(text, start)?;
        let value = skip(skip(end) + 1);
        let (_, end) = json_at::<IgnoredAny>(text, value)?;
        members.push(Member {
            key,
            start,
            value: value..end,
        });
        at = skip(end);
        if !text[at..].starts_with(',') {
            return Some(members);
        }
    }
}

/// The JSON that begins at `at`, and where it ends.
fn json_at<T: DeserializeOwned>(text: &str, at: usize) -> Option<(T, usize)> {
    let mut stream = serde_json::Deserializer::from_str(&text[at..]).into_iter();
    let json = stream.next()?.ok()?;
    Some((json, at + stream.byte_offset()))
}
