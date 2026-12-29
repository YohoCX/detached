//! What a list over repositories says when it has no rows.

use detached_core::said::Setup;
use kernel::resource::Known;
use kit::controls::{Button, button};
use kit::patterns::{Empty, empty};

use crate::settings;

/// Why a list over repositories has no rows.
#[derive(Clone)]
pub(crate) enum Bare {
    Reading,
    Failed(String),
    /// What keeps the one at this path from having any, its name among several, and whether
    /// another could be read.
    Setup((String, Setup), Option<String>, bool),
    Empty,
}

impl Bare {
    /// The words for `what` it lists; `none` when there is none.
    pub fn say(self, what: &str, again: Button, none: Empty) -> Empty {
        match self {
            Bare::Reading => empty("Loading…"),
            Bare::Failed(why) => {
                let act = super::error_action("forge.accounts", &why, again);
                empty(why).button(act)
            }
            Bare::Setup(setup, name, _) => setup_empty(setup, name.as_deref(), what),
            Bare::Empty => none,
        }
    }
}

/// Why the lists of repositories, by path and name, have no rows, and what a bar tells over the
/// rows there are.
pub(crate) fn bare<'a, T: 'a>(
    lists: Vec<(String, String, Result<Known<'a, T>, Setup>)>,
) -> (Bare, Option<String>) {
    let remote = |setup: &Setup| !matches!(setup, Setup::NoRemote(_));
    let several = lists.len() > 1;
    let (mut reading, mut read) = (false, false);
    let (mut failed, mut told, mut setups) = (vec![], vec![], vec![]);
    for (path, name, list) in lists {
        let named = |why: String| match several {
            true => format!("{name}: {why}"),
            false => why,
        };
        match list {
            Ok(Known::Reading) => reading = true,
            Ok(Known::Failed(why)) => failed.push(named(why.into())),
            Ok(Known::Is(_, why)) => {
                read = true;
                told.extend(why.map(|why| named(why.into())));
            }
            Err(setup) => {
                if remote(&setup) {
                    told.push(named(setup.to_string()));
                }
                setups.push(((path, setup), several.then_some(name)));
            }
        }
    }
    told.extend(failed.iter().cloned());
    let setup = (setups.into_iter())
        .filter(|((_, setup), _)| !read || remote(setup))
        .min_by_key(|((_, setup), _)| !remote(setup));
    let why = match setup {
        _ if reading => Bare::Reading,
        _ if !failed.is_empty() => Bare::Failed(failed.join("\n")),
        Some((setup, name)) => Bare::Setup(setup, name, read),
        None => Bare::Empty,
    };
    (why, (!told.is_empty()).then(|| told.join("\n")))
}

/// Why a forge view is empty, and the way to Settings; `name` is the repository's, in a view of
/// several.
fn setup_empty((repo, problem): (String, Setup), name: Option<&str>, what: &str) -> Empty {
    let none = matches!(problem, Setup::NoAccount(_));
    let alone = matches!(problem, Setup::NoRemote(_));
    let text = match name {
        Some(name) if none => format!("Connect GitLab or GitHub to see {what} of {name}"),
        None if none => format!("Connect GitLab or GitHub to see {what}"),
        Some(_) if alone => "No repository here has a remote on GitLab or GitHub".into(),
        Some(name) => format!("{name}: {problem}"),
        None => problem.into(),
    };
    let words = if none { "Connect…" } else { "Settings…" };
    let connect = button("forge.connect", words).on_click(move |_, _, cx| match none {
        true => settings::open(cx, "accounts"),
        false => settings::open_project(cx, repo.clone()),
    });
    match alone {
        true => empty(text),
        false => empty(text).button(connect),
    }
}

#[cfg(test)]
mod tests {
    use detached_core::said::{NO_REMOTE, Setup};

    use super::{Bare, Known, bare};

    #[test]
    fn a_list_is_empty_only_when_every_repository_said_so() {
        let bare = |lists: Vec<Result<Known<'static, ()>, Setup>>| {
            let lists = lists.into_iter().zip(["api", "web", "ui"]);
            bare(lists.map(|(l, n)| (n.into(), n.into(), l)).collect())
        };
        let read = || Ok(Known::Is(&(), None));
        let failed = || Ok(Known::Failed("404"));
        let remote = || Err(Setup::NoRemote(NO_REMOTE.into()));
        let account = || Err(Setup::NoAccount("No account".into()));
        assert!(matches!(
            bare(vec![read(), Ok(Known::Reading)]).0,
            Bare::Reading
        ));
        let (why, told) = bare(vec![failed(), remote(), failed()]);
        assert!(matches!(why, Bare::Failed(why) if why == "api: 404\nui: 404"));
        assert_eq!(told.unwrap(), "api: 404\nui: 404");
        let (why, _) = bare(vec![remote(), account(), read()]);
        assert!(matches!(why, Bare::Setup((at, _), Some(_), true) if at == "web"));
        let (why, told) = bare(vec![remote(), read()]);
        assert!(matches!(why, Bare::Empty) && told.is_none());
        assert!(matches!(
            bare(vec![remote()]).0,
            Bare::Setup(_, None, false)
        ));
    }
}
