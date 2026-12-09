use detached_core::processes::gate::Status;
use detached_core::sessions::acceptance::{Merge, Row};

pub(super) fn can_merge(row: &Row) -> bool {
    row.can_merge() && row.commit.is_ok() && row.target.is_ok()
}

pub(super) fn needs_sharing(row: &Row) -> bool {
    matches!(&row.gate, Err(reason) if reason == "Accept it on the Sharing page first.")
        && !matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged))
}

pub(super) fn next_steps(row: &Row) -> Vec<String> {
    if can_merge(row) {
        return Vec::new();
    }
    if let Err(reason) = &row.commit {
        return vec![reason.clone()];
    }
    match row.merge {
        Ok(Merge::NoCommits) => return vec!["No commits ahead".into()],
        Ok(Merge::AlreadyMerged) => return vec!["Already merged".into()],
        _ => {}
    }
    let mut steps = Vec::new();
    match &row.gate {
        Ok(Status::Needed) => steps.push("Run the repository check".into()),
        Ok(Status::Failed(_)) => steps.push("Fix the failing check and run it again".into()),
        Err(_) if needs_sharing(row) => {
            steps.push("Accept the check in Settings → Sharing".into());
        }
        Err(reason) => steps.push(reason.clone()),
        _ => {}
    }
    match &row.merge {
        Ok(Merge::Rebase { .. }) => {
            if let Ok(target) = &row.target {
                steps.push(format!("Rebase onto {target}"));
            }
        }
        Err(reason) => {
            if let Some(branch) = reason.strip_suffix("'s checkout has changes or has moved.") {
                steps.push(format!(
                    "{branch} checkout changed or moved. Verify the branch, commit or stash changes, then refresh"
                ));
            } else if !steps.contains(reason) {
                steps.push(reason.clone());
            }
        }
        _ => {}
    }
    steps
}

pub(super) fn summary(rows: &[Row]) -> String {
    let available = rows.iter().filter(|row| can_merge(row)).count();
    let total = rows.len();
    let noun = if total == 1 { "repo" } else { "repos" };
    let mut parts = vec![format!("{available}/{total} {noun} can merge")];
    for step in rows.iter().flat_map(next_steps) {
        if !parts.contains(&step) {
            parts.push(step);
        }
    }
    parts.join(" · ")
}
