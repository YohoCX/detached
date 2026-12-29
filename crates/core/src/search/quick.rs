//! Quick open: cached file lists per (repo, rev), ranked with nucleo.

use std::path::Path;
use std::sync::{Arc, Mutex};

use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::capped::CapMap;
use crate::env::Env;
use crate::error::Result;
use crate::git::files;
use crate::state::Cancel;
use crate::types::FileMatch;

const CAP: usize = 256;

type Key = (String, Option<String>);

#[derive(Default)]
struct Cached {
    map: CapMap<Key, Arc<Vec<String>>, CAP>,
    rev: u64,
}

/// File lists per (repo, rev), cleared per repo on every status refresh (after each operation and
/// on focus).
#[derive(Default)]
pub struct Cache(Mutex<Cached>);

impl Cache {
    pub fn paths(&self, env: &Env, repo: &str, rev: Option<&str>) -> Result<Arc<Vec<String>>> {
        self.paths_with(env, repo, rev, None)
    }

    pub(crate) fn paths_with(
        &self,
        env: &Env,
        repo: &str,
        rev: Option<&str>,
        cancel: Option<&Cancel>,
    ) -> Result<Arc<Vec<String>>> {
        self.get_or_walk(repo, rev, || {
            files::paths_with(env, Path::new(repo), rev, cancel)
        })
    }

    fn get_or_walk(
        &self,
        repo: &str,
        rev: Option<&str>,
        walk: impl FnOnce() -> Result<Vec<String>>,
    ) -> Result<Arc<Vec<String>>> {
        let key = (repo.to_string(), rev.map(String::from));
        let before = {
            let cached = self.0.lock().unwrap();
            if let Some(p) = cached.map.get(&key) {
                return Ok(p.clone());
            }
            cached.rev
        };
        let p = Arc::new(walk()?);
        let mut cached = self.0.lock().unwrap();
        if cached.rev == before {
            cached.map.insert(key, p.clone());
        }
        Ok(p)
    }

    pub fn invalidate(&self, repo: &str) {
        let mut cached = self.0.lock().unwrap();
        cached.rev = cached.rev.wrapping_add(1);
        cached.map.retain(|(r, _), _| r != repo);
    }
}

/// The best `limit` matches across `lists` of `(repo, paths)`; ties go to the shorter path.
pub fn rank(lists: &[(&str, Arc<Vec<String>>)], query: &str, limit: usize) -> Vec<FileMatch> {
    let pattern = Pattern::parse(query, CaseMatching::Ignore, Normalization::Smart);
    let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
    let mut buf = vec![];
    let mut hits: Vec<(u32, &str, &str)> = vec![];
    for (repo, paths) in lists {
        for p in paths.iter() {
            if let Some(score) = pattern.score(Utf32Str::new(p, &mut buf), &mut matcher) {
                hits.push((score, repo, p));
            }
        }
    }
    let order = |a: &(u32, &str, &str), b: &(u32, &str, &str)| {
        (b.0.cmp(&a.0))
            .then(a.2.len().cmp(&b.2.len()))
            .then(a.2.cmp(b.2))
    };
    if hits.len() > limit && limit > 0 {
        hits.select_nth_unstable_by(limit - 1, order);
    }
    hits.truncate(limit);
    hits.sort_unstable_by(order);
    hits.into_iter()
        .map(|(_, repo, path)| {
            let mut indices = vec![];
            pattern.indices(Utf32Str::new(path, &mut buf), &mut matcher, &mut indices);
            indices.sort_unstable();
            indices.dedup();
            FileMatch {
                repo: repo.into(),
                path: path.into(),
                indices,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;
    use std::time::{Duration, Instant};

    fn list(paths: &[&str]) -> Arc<Vec<String>> {
        Arc::new(paths.iter().map(|p| p.to_string()).collect())
    }

    #[test]
    fn ranks_and_highlights_across_repos() {
        let a = list(&[
            "src/main.rs",
            "src/lib/domain.rs",
            "README.md",
            "docs/manual/index.md",
        ]);
        let b = list(&["web/src/Main.svelte", "Makefile"]);
        let m = rank(&[("a", a), ("b", b)], "main", 10);
        let found: Vec<_> = m
            .iter()
            .map(|m| (m.repo.as_str(), m.path.as_str()))
            .collect();
        assert_eq!(
            found[..2],
            [("a", "src/main.rs"), ("b", "web/src/Main.svelte")]
        );
        assert!(!found.contains(&("a", "README.md")));
        assert_eq!(m[0].indices, [4, 5, 6, 7]);

        let m = rank(
            &[(
                "a",
                list(&["src/components/FileTree.svelte", "src/lib/fuzzy.ts"]),
            )],
            "ftree",
            1,
        );
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].path, "src/components/FileTree.svelte");
        let chars: String = m[0]
            .indices
            .iter()
            .map(|&i| m[0].path.chars().nth(i as usize).unwrap())
            .collect();
        assert_eq!(chars.to_lowercase(), "ftree");
    }

    #[test]
    fn lists_are_cached_per_repo_and_rev() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        sb.commit(&work, ".gitignore", "*.log\n", "ignore");
        std::fs::write(work.join("x.log"), "").unwrap();
        std::fs::write(work.join("new.txt"), "").unwrap();
        let (env, repo) = (sb.state.env(), work.to_str().unwrap());
        let cache = Cache::default();
        assert_eq!(
            *cache.paths(&env, repo, None).unwrap(),
            [".gitignore", "f", "new.txt"]
        );
        assert_eq!(*cache.paths(&env, repo, Some("HEAD~1")).unwrap(), ["f"]);
        std::fs::write(work.join("later.txt"), "").unwrap();
        let has_later = || {
            cache
                .paths(&env, repo, None)
                .unwrap()
                .contains(&"later.txt".to_string())
        };
        assert!(!has_later());
        cache.invalidate(repo);
        assert!(has_later());
    }

    #[test]
    fn sixty_repos_stay_cached_across_queries() {
        let sb = Sandbox::new();
        let env = sb.state.env();
        let cache = Cache::default();
        let repos: Vec<String> = (0..60)
            .map(|i| {
                let dir = sb.path(&format!("r-{i:02}"));
                std::fs::create_dir(&dir).unwrap();
                std::fs::write(dir.join("a.txt"), "").unwrap();
                dir.display().to_string()
            })
            .collect();
        for repo in &repos {
            assert_eq!(*cache.paths(&env, repo, None).unwrap(), ["a.txt"]);
        }
        for repo in &repos {
            std::fs::write(Path::new(repo).join("later.txt"), "").unwrap();
        }
        let rewalked = repos
            .iter()
            .filter(|repo| {
                cache
                    .paths(&env, repo, None)
                    .unwrap()
                    .contains(&"later.txt".to_string())
            })
            .count();
        assert_eq!(rewalked, 0);

        let op = sb.state.ops.id();
        sb.state.ops.cancel(op);
        assert!(matches!(
            crate::api::quick_open_op(&sb.state, &repos, None, "a", 10, op),
            Err(crate::error::Error::Cancelled)
        ));
    }

    #[test]
    fn cache_evicts_oldest_entries_past_cap() {
        let cache = Cache::default();
        {
            let mut cached = cache.0.lock().unwrap();
            let map = &mut cached.map;
            for i in 0..(CAP + 4) {
                map.insert((format!("repo-{i}"), None), list(&["a.rs"]));
            }
            assert_eq!(map.len(), CAP);
            assert!(!map.contains_key(&("repo-0".to_string(), None)));
            assert!(!map.contains_key(&("repo-3".to_string(), None)));
            assert!(map.contains_key(&("repo-4".to_string(), None)));
        }
        cache.invalidate("repo-4");
        assert!(
            !cache
                .0
                .lock()
                .unwrap()
                .map
                .contains_key(&("repo-4".to_string(), None))
        );
    }

    #[test]
    fn an_invalidate_during_a_walk_does_not_cache_the_stale_list() {
        let sb = Sandbox::new();
        let work = sb.clone_pair("work");
        let (env, repo) = (sb.state.env(), work.to_str().unwrap());
        let cache = Cache::default();

        let stale = cache
            .get_or_walk(repo, None, || {
                let list = files::paths_with(&env, &work, None, None)?;
                std::fs::write(work.join("made.txt"), "").unwrap();
                cache.invalidate(repo);
                Ok(list)
            })
            .unwrap();
        assert!(!stale.contains(&"made.txt".to_string()));
        assert!(
            cache
                .paths(&env, repo, None)
                .unwrap()
                .contains(&"made.txt".to_string())
        );
    }

    #[test]
    #[ignore = "a benchmark: run it alone, in release, on an idle machine"]
    fn fifty_thousand_files_rank_in_under_100_ms() {
        let dirs = [
            "src",
            "app/components",
            "lib/util",
            "tests/integration",
            "packages/core/src",
        ];
        let names = [
            "index", "button", "parser", "config", "router", "store", "view", "model",
        ];
        let paths: Vec<String> = (0..50_000)
            .map(|i| format!("{}/m{}/{}{}.ts", dirs[i % 5], i / 40, names[i % 8], i % 97))
            .collect();
        let lists = [("repo", Arc::new(paths))];
        rank(&lists, "warm", 50);
        let start = Instant::now();
        let m = rank(&lists, "compbutton", 50);
        let took = start.elapsed();
        eprintln!("quick open over 50,000 files: {took:?}");
        assert_eq!(m.len(), 50);
        assert!(m[0].path.starts_with("app/components/"));
        assert!(took < Duration::from_millis(100), "{took:?}");
    }
}
