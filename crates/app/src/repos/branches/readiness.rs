use detached_core::processes::{Unusable, gate::Status};
use detached_core::sessions::acceptance::{Merge, Row};

use crate::repos::lands;

pub(crate) fn needs_sharing(row: &Row) -> bool {
    matches!(row.gate, Err(Unusable::NotAccepted))
        && !matches!(row.merge, Ok(Merge::NoCommits | Merge::AlreadyMerged))
}

/// Why the work cannot go into its local target branch, not even on top of it.
pub(crate) fn held(row: &Row) -> Option<String> {
    let steps = (!row.can_rebase()).then(|| next_steps(row));
    steps.into_iter().flatten().next()
}

pub(crate) fn next_steps(row: &Row) -> Vec<String> {
    if lands(row).is_some() {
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
            steps.push("Its check is new: look at it first".into());
        }
        Err(reason) => steps.push(reason.to_string()),
        _ => {}
    }
    steps.extend(
        row.merge
            .as_ref()
            .err()
            .filter(|why| !steps.contains(why))
            .cloned(),
    );
    steps
}
