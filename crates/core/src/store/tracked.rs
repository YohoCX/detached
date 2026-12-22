use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::env::Env;
use crate::git::runner::{self, Cred, Kind, Opts};

#[derive(Default)]
pub(super) struct Tracked {
    files: BTreeSet<PathBuf>,
    dirs: BTreeSet<PathBuf>,
}

impl Tracked {
    pub(super) fn contains(&self, rel: &Path, is_dir: bool) -> bool {
        if is_dir {
            self.dirs.contains(rel)
        } else {
            self.files.contains(rel)
        }
    }
}

pub(super) fn ignored(ignores: &[Gitignore], path: &Path, is_dir: bool) -> bool {
    ignores
        .iter()
        .rev()
        .map(|g| g.matched(path, is_dir))
        .find(|m| !m.is_none())
        .is_some_and(|m| m.is_ignore())
}

pub(super) fn source_filters(root: &Path) -> (Vec<Gitignore>, Tracked) {
    let mut ignores = Vec::new();
    let exclude = root.join(".git").join("info").join("exclude");
    if fs::symlink_metadata(&exclude).is_ok_and(|m| m.is_file()) {
        let mut b = GitignoreBuilder::new(root);
        b.add(&exclude);
        if let Ok(g) = b.build() {
            ignores.push(g);
        }
    }
    (ignores, load(root))
}

fn load(root: &Path) -> Tracked {
    let Ok(root) = crate::os::canonical(root) else {
        return Tracked::default();
    };
    if !root.ancestors().any(|dir| dir.join(".git").exists()) {
        return Tracked::default();
    }
    let env = Env::from_process(None);
    let cred = Cred {
        args: vec!["-c".into(), "core.fsmonitor=false".into()],
        env: Vec::new(),
    };
    let Ok(out) = runner::run(
        &env,
        &root,
        &["ls-files", "-z"],
        Kind::Read,
        Opts {
            cred: Some(&cred),
            ..Default::default()
        },
    ) else {
        return Tracked::default();
    };
    if out.code != 0 {
        return Tracked::default();
    }
    let mut tracked = Tracked::default();
    for raw in out.stdout.split(|&b| b == 0) {
        if raw.is_empty() {
            continue;
        }
        let Ok(text) = std::str::from_utf8(raw) else {
            continue;
        };
        let mut rel = PathBuf::new();
        for comp in Path::new(text).components() {
            if let Component::Normal(part) = comp {
                rel.push(part);
            }
        }
        if rel.as_os_str().is_empty() {
            continue;
        }
        for anc in rel.ancestors().skip(1) {
            if !anc.as_os_str().is_empty() {
                tracked.dirs.insert(anc.to_path_buf());
            }
        }
        tracked.files.insert(rel);
    }
    tracked
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use crate::git::testutil::Sandbox;
    use crate::plugins::{self, Scope};
    use crate::store;

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn local_folder_install_keeps_git_tracked_files_listed_in_gitignore() {
        let sb = Sandbox::new();
        let src = sb.path("tracked-plugin");
        fs::create_dir_all(&src).unwrap();
        sb.git(&src, &["init", "-q"]);
        put(
            &src.join("plugin.toml"),
            "detached = 2\nid = \"tracked\"\nname = \"Tracked\"\n",
        );
        put(&src.join(".gitignore"), "dist/\nignored.txt\n");
        put(&src.join("dist/bundle.js"), "console.log('tracked');");
        put(&src.join("dist/cache.tmp"), "untracked-ignored");
        put(&src.join("ignored.txt"), "also-ignored");
        put(&src.join("extra.py"), "untracked-kept");
        sb.git(&src, &["add", "plugin.toml", ".gitignore"]);
        sb.git(&src, &["add", "-f", "dist/bundle.js"]);
        sb.git(&src, &["commit", "-qm", "init"]);

        let (files, _) = store::read_source(&src, 8 << 20).unwrap();
        assert!(files.contains_key(Path::new("plugin.toml")));
        assert!(files.contains_key(&Path::new("dist").join("bundle.js")));
        assert!(files.contains_key(Path::new("extra.py")));
        assert!(!files.contains_key(&Path::new("dist").join("cache.tmp")));
        assert!(!files.contains_key(Path::new("ignored.txt")));

        let installed = plugins::install(&sb.state, &src, &Scope::Global).unwrap();
        assert!(installed.dir.join("dist").join("bundle.js").is_file());
        assert!(installed.dir.join("extra.py").is_file());
        assert!(!installed.dir.join("dist").join("cache.tmp").exists());
        assert!(!installed.dir.join("ignored.txt").exists());
    }

    #[test]
    fn non_repo_folder_still_skips_gitignored_files() {
        let dir = tempfile::tempdir().unwrap();
        let src = crate::os::canonical(dir.path())
            .unwrap()
            .join("plain-plugin");
        put(
            &src.join("plugin.toml"),
            "detached = 2\nid = \"p\"\nname = \"P\"\n",
        );
        put(&src.join(".gitignore"), "dist/\n");
        put(&src.join("dist/bundle.js"), "ignored");
        put(&src.join("main.py"), "kept");

        let (files, _) = store::read_source(&src, 8 << 20).unwrap();
        assert!(files.contains_key(Path::new("main.py")));
        assert!(!files.contains_key(&Path::new("dist").join("bundle.js")));
    }
}
