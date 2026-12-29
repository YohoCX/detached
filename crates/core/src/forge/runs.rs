use crate::types::Pipeline;

/// The runs a branch stands by: the newest of each workflow at the newest commit.
pub fn last_runs(runs: &[Pipeline]) -> Vec<&Pipeline> {
    let newest = runs.iter().max_by_key(|p| (p.created, p.id));
    let mut last: Vec<&Pipeline> = Vec::new();
    for run in runs
        .iter()
        .filter(|p| Some(&p.sha) == newest.map(|n| &n.sha))
    {
        let same =
            |p: &&mut &Pipeline| p.workflow_id == run.workflow_id && p.project == run.project;
        match last.iter_mut().find(same) {
            Some(old) if (run.created, run.id) > (old.created, old.id) => *old = run,
            Some(_) => {}
            None => last.push(run),
        }
    }
    last
}
