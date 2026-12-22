use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::{Cache, CachedTurn, Source};
use crate::error::Result;
use crate::run_record::TurnRecord;
use crate::run_record::summary::{self, TurnSummary};
use crate::state::AppState;
use crate::store;

type Entry = (Option<(String, String)>, TurnRecord);

impl Cache {
    fn read_cached(
        &self,
        dir: &Path,
        parse: impl Fn(&[u8]) -> Option<Entry>,
        out: &mut Vec<Entry>,
    ) -> Result<()> {
        if store::no_links(dir).is_err() {
            return Ok(());
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                self.entries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .retain(|path, _| path.parent() != Some(dir));
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let mut scanned = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let Ok(mtime) = meta.modified() else { continue };
            scanned.push((path, mtime, meta.len()));
        }

        let mut keep = HashSet::with_capacity(scanned.len());
        let mut misses = Vec::new();
        {
            let cache = self.entries.lock().unwrap_or_else(|e| e.into_inner());
            for (path, mtime, len) in scanned {
                if let Some(hit) = cache.get(&path)
                    && hit.mtime == mtime
                    && hit.len == len
                {
                    out.push((hit.repo.clone(), hit.record.clone()));
                    keep.insert(path);
                } else {
                    misses.push((path, mtime, len));
                }
            }
        }

        let mut loaded = Vec::with_capacity(misses.len());
        for (path, mtime, len) in misses {
            let Ok(bytes) = fs::read(&path) else { continue };
            let Some((repo, record)) = parse(&bytes) else {
                continue;
            };
            out.push((repo.clone(), record.clone()));
            keep.insert(path.clone());
            loaded.push((
                path,
                CachedTurn {
                    mtime,
                    len,
                    repo,
                    record,
                },
            ));
        }

        let mut cache = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|path, _| path.parent() != Some(dir) || keep.contains(path));
        cache.extend(loaded);
        Ok(())
    }

    pub(super) fn read_turns(&self, dir: &Path, out: &mut Vec<TurnRecord>) -> Result<()> {
        let mut items = Vec::new();
        self.read_cached(
            dir,
            |bytes| Some((None, serde_json::from_slice(bytes).ok()?)),
            &mut items,
        )?;
        out.extend(items.into_iter().map(|(_, rec)| rec));
        Ok(())
    }

    pub(super) fn read_summaries(&self, dir: &Path, out: &mut Vec<Entry>) -> Result<()> {
        self.read_cached(
            dir,
            |bytes| {
                let s: TurnSummary = serde_json::from_slice(bytes).ok()?;
                Some((Some((s.repo_path, s.repo_name)), s.turn))
            },
            out,
        )
    }
}

type Loaded = (Vec<Source>, Vec<(usize, TurnRecord)>);

pub(super) fn load_all(core: &AppState) -> Result<Loaded> {
    let mut srcs = super::sources(core)?;
    let mut seen_turns = HashSet::new();
    let mut loaded = Vec::new();
    for (src_idx, src) in srcs.iter().enumerate() {
        let mut records = Vec::new();
        core.usage.read_turns(&src.turns_dir, &mut records)?;
        for rec in records {
            if seen_turns.insert(rec.id.clone()) {
                loaded.push((src_idx, rec));
            }
        }
    }
    let summary_dir = summary::dir(core)?;
    let mut summaries = Vec::new();
    core.usage.read_summaries(&summary_dir, &mut summaries)?;
    let mut repo_indices: HashMap<String, usize> = srcs
        .iter()
        .enumerate()
        .map(|(i, s)| (s.repo_key.clone(), i))
        .collect();
    for (repo, rec) in summaries {
        if !seen_turns.insert(rec.id.clone()) {
            continue;
        }
        let (repo_key, repo_label) = repo.unwrap_or_else(|| (String::new(), "Global".into()));
        let src_idx = *repo_indices.entry(repo_key.clone()).or_insert_with(|| {
            let idx = srcs.len();
            srcs.push(Source {
                turns_dir: PathBuf::new(),
                repo_key,
                repo_label,
            });
            idx
        });
        loaded.push((src_idx, rec));
    }
    loaded.sort_by(|(_, a), (_, b)| (a.finished_at_ms, &a.id).cmp(&(b.finished_at_ms, &b.id)));
    Ok((srcs, loaded))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::super::{Period, report_at, seen_models};
    use crate::backend::StopReason;
    use crate::git::testutil::Sandbox;
    use crate::run_record::{Metrics, Store, TurnKind, TurnOutcome, TurnRecord, delete_chat_turns};

    #[test]
    fn usage_keeps_turn_records_after_repo_leaves_workspace_and_is_deleted() {
        let sb = Sandbox::new();
        let ws = sb.path("ws");
        let repo = ws.join("departed");
        fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a.txt", "hi\n", "init");
        let ws_str = ws.display().to_string();
        sb.state.add_folder(None, ws_str.clone()).unwrap();

        let at = 1_765_000_000_000i64;
        let rec = TurnRecord {
            id: "dep-1".into(),
            session: "sess-dep".into(),
            provider: "claude".into(),
            kind: TurnKind::Chat,
            finished_at_ms: at,
            metrics: Metrics {
                model: Some("claude-sonnet-5-5".into()),
                tokens: Some((1_200, 300)),
                cache_read: Some(50),
                cache_write: None,
                duration_ms: 900,
                limit_share: vec![],
            },
            outcome: TurnOutcome::Stopped(StopReason::EndTurn),
            cost: Some(0.04),
            cost_per_turn: true,
            scope: None,
            effort: None,
            mission: None,
        };
        Store::open(&sb.state, &repo)
            .unwrap()
            .save_turn(&rec)
            .unwrap();

        let while_present = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(while_present.totals.turns, 1);
        assert_eq!(while_present.by_repo.len(), 1);
        assert_eq!(while_present.by_repo[0].label, "departed");

        let ws_id = sb.state.get_settings().workspaces[0].id.clone();
        sb.state.remove_folder(ws_id, ws_str).unwrap();
        fs::remove_dir_all(&repo).unwrap();
        assert!(sb.state.all_repos().is_empty());

        let after_removed = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(after_removed.totals.turns, 1);
        assert_eq!(after_removed.totals.input_tokens, 1_200);
        assert_eq!(after_removed.totals.output_tokens, 300);
        assert_eq!(after_removed.totals.reported_cost, Some(0.04));
        assert_eq!(after_removed.by_repo.len(), 1);
        assert_eq!(after_removed.by_repo[0].label, "departed");
        assert_eq!(seen_models(&sb.state).unwrap(), ["claude-sonnet-5-5"]);

        let deleted = delete_chat_turns(&sb.state, "sess-dep", &[repo.as_path()]).unwrap();
        assert_eq!(deleted, 0);
        let after_delete = report_at(&sb.state, Period::All, at).unwrap();
        assert_eq!(after_delete.totals, after_removed.totals);
    }
}
