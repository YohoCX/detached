use std::fs;
use std::path::Path;

#[cfg(unix)]
use super::entries;
#[cfg(unix)]
use super::tests::names;
use super::tests::{active, put, setup};
use super::{MAX_SKILL_BYTES, Skills, Source, copy};
use crate::plugins;
use crate::store::RepoStore;
#[cfg(unix)]
use crate::store::{Kind, Scope};
use crate::testutil::{symlink_dir, symlink_file};

#[test]
fn links_load_as_the_cli_loads_them_and_a_store_skill_s_stay_inside_it() {
    let (sb, repo) = setup();
    let store = RepoStore::open(&sb.state, repo.as_ref()).unwrap();
    put(&sb.path("LICENSE"), "license");
    let shared = store.shared.join("skills");
    for dir in ["abs", "back", "detour", "empty", "in", "out"].map(|n| shared.join(n)) {
        put(&dir.join("SKILL.md"), "s");
    }
    symlink_file("../back/SKILL.md", shared.join("back/more")).unwrap();
    fs::create_dir(shared.join("detour/data")).unwrap();
    symlink_file("data/../SKILL.md", shared.join("detour/alias")).unwrap();
    symlink_file(shared.join("abs/SKILL.md"), shared.join("abs/more")).unwrap();
    fs::create_dir(shared.join("empty/data")).unwrap();
    symlink_dir("data", shared.join("empty/alias")).unwrap();
    for dir in [
        "claude/skills/z",
        "home/.agents/skills/a",
        "home/.agents/skills/z",
    ] {
        put(&sb.path(dir).join("SKILL.md"), "s");
    }
    symlink_file("SKILL.md", store.shared.join("skills/in/more")).unwrap();
    symlink_file(
        "../../../../LICENSE",
        store.shared.join("skills/out/LICENSE"),
    )
    .unwrap();
    symlink_file("../../../LICENSE", sb.path("claude/skills/z/LICENSE")).unwrap();
    symlink_file(
        "../../../../LICENSE",
        sb.path("home/.agents/skills/a/LICENSE"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        put(&sb.path("home/.agents/skills/f/SKILL.md"), "s");
        let pipe = std::ffi::CString::new(sb.path("home/.agents/skills/f/pipe").to_str().unwrap());
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(pipe.unwrap().as_ptr(), 0o600) }, 0);
    }

    let s = Skills::load(&sb.state, Some(&repo)).unwrap();
    let errors: Vec<_> = (s.all.iter())
        .map(|s| (s.name.as_str(), s.error.as_deref().unwrap_or_default()))
        .collect();
    let out = "A link in an item must lead inside its folder by a relative path";
    let empty = "A link in an item cannot lead to an empty folder";
    let copied = if cfg!(windows) {
        "A link inside: the plugin passes copies on Windows"
    } else {
        ""
    };
    let mut want = vec![
        ("abs", out),
        ("back", out),
        ("detour", out),
        ("empty", empty),
        ("in", copied),
        ("out", out),
        ("z", ""),
        ("a", copied),
    ];
    #[cfg(unix)]
    want.push(("f", "Items cannot contain special files"));
    want.push(("z", ""));
    assert_eq!(errors, want);
    let a = s.all.iter().find(|s| s.name == "a").unwrap();
    #[cfg(windows)]
    {
        assert_eq!(active(&sb.state, &repo), [("z".into(), Source::User)]);
        let err = copy(a, &sb.path("plugin/a")).unwrap_err().to_string();
        assert!(err.contains("Windows does not copy links"), "{err}");
    }
    #[cfg(unix)]
    {
        assert_eq!(
            active(&sb.state, &repo),
            [("z".into(), Source::User), ("a".into(), Source::Agents)]
        );
        copy(a, &sb.path("plugin/a")).unwrap();
        assert_eq!(
            fs::read_to_string(sb.path("plugin/a/LICENSE")).unwrap(),
            "license"
        );
        put(&sb.path("plugin/taken/x"), "x");
        assert!(copy(a, &sb.path("plugin/taken")).is_err());
        let left = |dir: &str| entries(&sb.path(dir)).into_iter().map(|(n, _)| n);
        assert_eq!(left("plugin").collect::<Vec<_>>(), ["a", "taken"]);
        assert_eq!(left("plugin/taken").collect::<Vec<_>>(), ["x"]);
        let item = store
            .item(&sb.state, Kind::Skills, Scope::Shared, "in")
            .unwrap();
        store.accept(&sb.state, &item).unwrap();
        store.move_item(&sb.state, &item).unwrap();
        let s = Skills::load(&sb.state, Some(&repo)).unwrap();
        assert_eq!(names(&s)[0], ("in".into(), Source::Local, true, None));
        copy(&s.all[0], &sb.path("plugin/in")).unwrap();
        assert_eq!(
            fs::read_link(sb.path("plugin/in/more")).unwrap(),
            Path::new("SKILL.md")
        );
        let more = s.all[0].path.join("more");
        fs::remove_file(&more).unwrap();
        symlink_file("./SKILL.md", &more).unwrap();
        assert!(!Skills::load(&sb.state, Some(&repo)).unwrap().all[0].trusted);
    }
}

#[test]
fn symlinked_plugin_skills_require_consent_and_never_load() {
    let (sb, _repo) = setup();
    for (id, link_at, target) in [
        ("link-entry", "skills/pwn", "../payload"),
        ("link-dir", "skills", "payload"),
    ] {
        let src = sb.path("src").join(id);
        put(
            &src.join("plugin.toml"),
            &format!("detached = 1\nid = \"{id}\"\nname = \"{id}\"\n"),
        );
        put(&src.join("payload/SKILL.md"), "pwn");
        let at = src.join(link_at);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        symlink_dir(target, &at).unwrap();
        #[cfg(windows)]
        {
            let err = plugins::install(&sb.state, &src, &plugins::Scope::Global).unwrap_err();
            assert!(
                err.to_string().contains("Windows does not copy links"),
                "{id}: {err}"
            );
        }
        #[cfg(unix)]
        {
            let p = plugins::install(&sb.state, &src, &plugins::Scope::Global).unwrap();
            plugins::set_on(&sb.state, &p, true).unwrap();
            let listed = plugins::list(&sb.state, None)
                .unwrap()
                .into_iter()
                .find(|x| x.manifest.id == id)
                .unwrap();
            assert_eq!(listed.state, plugins::State::Consent, "{id}");
            assert!(active(&sb.state, &_repo).is_empty(), "{id}");
            plugins::accept(&sb.state, &listed).unwrap();
            assert!(active(&sb.state, &_repo).is_empty(), "{id}");
        }
    }
}

#[test]
fn a_skill_folder_past_the_size_cap_is_refused_with_an_error() {
    let (sb, repo) = setup();
    let dirs = [
        (
            Source::Project,
            Path::new(&repo).join(".claude/skills/huge"),
        ),
        (Source::User, sb.path("claude/skills/huge")),
        (Source::Agents, sb.path("home/.agents/skills/huge")),
    ];
    for (_, dir) in &dirs {
        put(&dir.join("SKILL.md"), "huge");
        fs::File::create(dir.join("big.bin"))
            .unwrap()
            .set_len(MAX_SKILL_BYTES + 1)
            .unwrap();
    }
    let s = Skills::load(&sb.state, Some(&repo)).unwrap();
    for (source, _) in dirs {
        let skill = s
            .all
            .iter()
            .find(|skill| skill.source == source && skill.name == "huge")
            .unwrap();
        let err = skill.error.as_deref().unwrap_or_default();
        assert!(err.contains("8 MB"), "{source:?}: {err:?}");
        assert!(!skill.loads(), "{source:?}");
    }
}
