//! How far the mission's branches are behind the branches they go into.

use detached_core::sessions::acceptance::Row;
use gpui_kit::{App, Entity, ParentElement, Styled};
use kit::basis::{Icon, row};
use kit::controls::icon_button;
use kit::patterns::Section;

use super::super::tell::tell;
use super::Mission;
use super::card::git;
use super::facts::Facts;

const ASK: &str = "Fetch, bring what is new in the target branch into this mission's branch, resolve the conflicts and check the result.";

struct Behind {
    words: String,
    tip: String,
    /// For the agent, while there is something to bring in.
    ask: Option<String>,
}

fn target(row: &Row) -> &str {
    row.target.as_deref().unwrap_or("its target")
}

fn count(row: &Row) -> Result<u32, &str> {
    match &row.behind {
        Some(count) => count.as_ref().copied().map_err(String::as_str),
        None => Err("not counted by the older Detached there"),
    }
}

/// `12 behind main`, or why that is not known; nothing when the branch has all of it.
pub(super) fn words(row: &Row) -> Option<String> {
    match count(row) {
        Ok(0) => None,
        Ok(n) => Some(format!("{n} behind {}", target(row))),
        Err(why) => Some(why.into()),
    }
}

fn of(rows: &[(&str, &Row)]) -> Option<Behind> {
    let first = rows.iter().find_map(|(_, row)| words(row))?;
    let most = rows.iter().filter_map(|(_, row)| count(row).ok()).max();
    let whole = |row: &Row| match count(row) {
        Ok(0) => format!("up to date with {}", target(row)),
        Ok(n) => format!("{n} behind {} as it was last fetched", target(row)),
        Err(why) => format!("not known how far behind: {why}"),
    };
    let late = rows
        .iter()
        .filter(|(_, row)| count(row).is_ok_and(|n| n > 0));
    let late: Vec<_> = late
        .map(|(name, row)| format!("- {name}: `{}`", target(row)))
        .collect();
    let tip = match rows {
        [(_, row)] => whole(row),
        _ => {
            let lines = rows
                .iter()
                .map(|(name, row)| format!("{name}: {}", whole(row)));
            lines.collect::<Vec<_>>().join("\n")
        }
    };
    Some(Behind {
        words: match (rows, most) {
            ([_], _) => first,
            (_, Some(n)) if n > 0 => format!("up to {n} behind"),
            _ => "not known how far behind".into(),
        },
        tip,
        ask: (!late.is_empty()).then(|| format!("{ASK}\n\n{}", late.join("\n"))),
    })
}

/// Puts it into the heading after `words`; the section is worth showing for it alone.
pub(super) fn head(
    section: Section,
    mut words: Vec<String>,
    view: &Entity<Mission>,
    facts: &Facts,
    cx: &App,
) -> Option<Section> {
    let rows = facts.repos.iter();
    let rows: Vec<_> = rows
        .filter_map(|r| Some((r.name.as_str(), facts.row(&r.path, cx)?)))
        .collect();
    let Some(behind) = of(&rows) else {
        let section = section.summary(words.join(", "));
        return (!words.is_empty()).then(|| section.action(git(view.clone())));
    };
    words.push(behind.words);
    let section = section.summary(words.join(", ")).tip(behind.tip);
    let catch_up = behind.ask.map(|ask| {
        icon_button(
            "mission.catch-up",
            Icon::Agent,
            "Ask the agent to bring in what is new",
        )
        .on_click(move |_, _, cx| {
            tell(ask.clone(), cx).detach();
        })
    });
    let acts = row().gap_0().children(catch_up).child(git(view.clone()));
    Some(section.action(acts))
}

#[cfg(test)]
mod tests {
    use detached_core::processes::Unusable;
    use detached_core::sessions::ComparisonBase;

    use super::*;

    fn row(behind: Option<Result<u32, &str>>) -> Row {
        Row {
            repo: String::new(),
            checkout: String::new(),
            base: ComparisonBase::Unavailable(String::new()),
            commit: Err(String::new()),
            gate: Err(Unusable::NotAccepted),
            gate_log: None,
            target: Ok("main".into()),
            behind: behind.map(|n| n.map_err(Into::into)),
            merge: Err(String::new()),
            staged: Ok(None),
            merged: false,
            loose: false,
            barred: None,
        }
    }

    fn says<const N: usize>(
        rows: [Option<Result<u32, &str>>; N],
    ) -> Option<(String, String, bool)> {
        let rows = rows.map(row);
        let named: Vec<_> = ["api", "web"].into_iter().zip(&rows).collect();
        of(&named).map(|b| (b.words, b.tip, b.ask.is_some()))
    }

    #[test]
    fn each_repository_says_how_far_it_is_behind_and_no_zero_is_made_up() {
        let said = |words: &str, tip: &str, ask| Some((words.into(), tip.into(), ask));
        let never = Err("main was never fetched");
        assert_eq!(says([Some(Ok(0))]), None);
        assert_eq!(
            says([Some(Ok(12))]),
            said(
                "12 behind main",
                "12 behind main as it was last fetched",
                true
            )
        );
        assert_eq!(
            says([Some(never)]),
            said(
                "main was never fetched",
                "not known how far behind: main was never fetched",
                false
            )
        );
        assert!(says([None]).unwrap().0.contains("older"));
        assert_eq!(says([Some(Ok(0)), Some(Ok(0))]), None);
        assert_eq!(
            says([Some(Ok(3)), Some(Ok(0))]),
            said(
                "up to 3 behind",
                "api: 3 behind main as it was last fetched\nweb: up to date with main",
                true
            )
        );
        let (words, tip, ask) = says([Some(Ok(0)), Some(never)]).unwrap();
        assert_eq!((words.as_str(), ask), ("not known how far behind", false));
        assert!(tip.ends_with("web: not known how far behind: main was never fetched"));
    }
}
