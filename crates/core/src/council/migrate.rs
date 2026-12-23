//! 0.6.0 shipped Council as "Panels": what an install holds under that name moves once, at boot or
//! a repo's first use; each step does nothing when done.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::state::AppState;

/// The settings block `panels`.
pub(crate) fn run(core: &AppState) -> Result<()> {
    let settings = core.get_settings();
    if settings.block::<super::marks::Council>("panels").is_some()
        && (!settings.other.contains_key(super::marks::BLOCK)
            || settings
                .block::<super::marks::Council>(super::marks::BLOCK)
                .is_some())
    {
        core.update(|s| {
            if let Some(old) = s.other.remove("panels") {
                s.other.entry(super::marks::BLOCK.into()).or_insert(old);
            }
            Ok(())
        })?;
    }
    super::marks::migrate(core).map(drop)
}

/// `<git common dir>/detached/council`, with the repo's `detached/panels` moved in on first use.
pub fn records(common: &Path) -> PathBuf {
    let (old, new) = (
        common.join("detached/panels"),
        common.join("detached/council"),
    );
    if old.is_dir() && !new.exists() {
        // A failed move leaves the old records unlisted, never lost; the next use tries again.
        _ = fs::rename(&old, &new);
    }
    new
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::council::{marks, run as runs};
    use crate::git::testutil::Sandbox;

    #[test]
    fn the_panels_block_moves_once() {
        let sb = Sandbox::new();
        sb.state.set_block("panels", json!({"cap": 2})).unwrap();
        run(&sb.state).unwrap();
        run(&sb.state).unwrap();
        assert!(!sb.state.get_settings().other.contains_key("panels"));
        assert_eq!(marks::load(&sb.state).cap, Some(2));
    }

    #[test]
    fn the_old_default_limit_goes_and_one_set_later_stays() {
        let sb = Sandbox::new();
        sb.state
            .set_block("council", json!({"cap": 4, "stall": 90}))
            .unwrap();
        run(&sb.state).unwrap();
        let council = marks::load(&sb.state);
        assert_eq!((council.cap, council.stall), (None, 90));
        marks::change(&sb.state, |c| c.cap = Some(4)).unwrap();
        run(&sb.state).unwrap();
        assert_eq!(marks::load(&sb.state).cap, Some(4));
    }

    #[test]
    fn what_council_already_has_wins_and_is_not_written_again() {
        let sb = Sandbox::new();
        sb.state.set_block("panels", json!({"cap": 2})).unwrap();
        sb.state.set_block("council", json!({"cap": 6})).unwrap();
        run(&sb.state).unwrap();
        assert!(!sb.state.get_settings().other.contains_key("panels"));
        assert_eq!(marks::load(&sb.state).cap, Some(6));
        let revision = sb.state.revision();
        run(&sb.state).unwrap();
        assert_eq!(sb.state.revision(), revision, "settings.json not rewritten");
    }

    #[test]
    fn a_repo_s_records_move_on_first_use() {
        let sb = Sandbox::new();
        let repo = sb.path("r");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let run_dir = repo.join(".git/detached/panels/feat/review-1");
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("events.jsonl"), "").unwrap();

        for _ in 0..2 {
            let all = runs::records(&sb.state, &repo).unwrap();
            assert_eq!(all.len(), 1);
            assert_eq!((all[0].0.as_str(), all[0].1.as_str()), ("feat", "review-1"));
            assert!(all[0].2.ends_with("detached/council/feat/review-1"));
        }
        assert!(!repo.join(".git/detached/panels").exists());
    }
}
