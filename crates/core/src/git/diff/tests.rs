use super::*;
use crate::git::testutil::Sandbox;
use std::path::PathBuf;

fn side(rev: &str) -> Side {
    Side::Rev { rev: rev.into() }
}

fn text(c: Content) -> String {
    match c {
        Content::Text { text, .. } => text,
        c => panic!("not text: {c:?}"),
    }
}

fn summary(changes: &[FileChange]) -> Vec<(String, char, char, Option<String>)> {
    let mut v: Vec<_> = changes
        .iter()
        .map(|c| (c.path.clone(), c.index, c.worktree, c.orig_path.clone()))
        .collect();
    v.sort();
    v
}

fn row(path: &str, x: char, y: char) -> (String, char, char, Option<String>) {
    (path.into(), x, y, None)
}

#[test]
fn working_counts_distinguish_a_rename_binary_and_untracked_file() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("work");
    sb.git(&repo, &["mv", "f", "renamed file"]);
    std::fs::write(repo.join("image.bin"), [0, 42]).unwrap();
    std::fs::write(repo.join("tracked.txt"), "first\n").unwrap();
    sb.git(&repo, &["add", "image.bin", "tracked.txt"]);
    std::fs::write(repo.join("tracked.txt"), "first\nsecond\n").unwrap();
    std::fs::write(repo.join("untracked"), "new\n").unwrap();
    let counts = working_line_counts(&sb.state.env(), &repo).unwrap();
    assert_eq!(counts.len(), 4);
    assert_eq!(counts["untracked"], Some((1, 0)));
    assert_eq!(counts["renamed file"], Some((0, 0)));
    assert_eq!(counts["image.bin"], None);
    assert_eq!(counts["tracked.txt"], Some((2, 0)));
}

#[test]
fn counts_from_a_base_include_committed_and_worktree_edits() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("work");
    sb.commit(&repo, "tracked.txt", "committed\n", "topic");
    std::fs::write(repo.join("tracked.txt"), "committed\nworking\n").unwrap();
    let env = sb.state.env();
    let counts = |base| line_counts(&env, &repo, base).unwrap();
    assert_eq!(counts("HEAD^")["tracked.txt"], Some((2, 0)));
    std::fs::write(repo.join("new"), "new\n").unwrap();
    assert_eq!(counts("HEAD")["tracked.txt"], Some((1, 0)));
    assert!(!counts("HEAD^..HEAD").contains_key("new"));
}

#[test]
fn worktree_index_and_head_changes() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    std::fs::write(work.join("f"), "changed\n").unwrap();
    std::fs::write(work.join("g"), "staged\n").unwrap();
    sb.git(&work, &["add", "g"]);
    std::fs::write(work.join("u"), "untracked\n").unwrap();
    let env = sb.state.env();
    let list = |a, b| summary(&list_changes(&env, &work, &a, &b).unwrap());

    assert_eq!(
        list(Side::Head, Side::Worktree),
        [row("f", '.', 'M'), row("g", 'A', '.'), row("u", '?', '?')]
    );
    assert_eq!(
        list(Side::Index, Side::Worktree),
        [row("f", '.', 'M'), row("u", '?', '?')]
    );
    assert_eq!(list(Side::Head, Side::Index), [row("g", 'A', '.')]);
    assert_eq!(list(Side::Head, Side::Head), []);
}

#[test]
fn two_revs_with_a_rename_and_a_rev_against_the_worktree() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let a = sb.commit(&work, "doc.txt", "one\ntwo\nthree\nfour\n", "doc");
    sb.git(&work, &["mv", "doc.txt", "moved.txt"]);
    sb.commit(&work, "h", "h\n", "move");
    let b = sb.git(&work, &["rev-parse", "HEAD"]);
    let env = sb.state.env();

    let changes = list_changes(&env, &work, &side(&a), &side(&b)).unwrap();
    assert_eq!(
        summary(&changes),
        [
            row("h", 'A', '.'),
            ("moved.txt".into(), 'R', '.', Some("doc.txt".into()))
        ]
    );

    std::fs::write(work.join("f"), "changed\n").unwrap();
    let changes = list_changes(&env, &work, &side(&b), &Side::Worktree).unwrap();
    assert_eq!(summary(&changes), [row("f", 'M', '.')]);
    let reversed = list_changes(&env, &work, &Side::Worktree, &side(&a)).unwrap();
    assert_eq!(
        summary(&reversed),
        [
            ("doc.txt".into(), 'R', '.', Some("moved.txt".into())),
            row("f", 'M', '.'),
            row("h", 'D', '.'),
        ]
    );
    assert!(list_changes(&env, &work, &side("--output=x"), &Side::Worktree).is_err());
}

#[test]
fn diff_sides_of_a_modified_renamed_and_missing_file() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    std::fs::write(work.join("f"), "worktree\n").unwrap();
    let d = file_diff(&sb.state, &work, "f", None, &Side::Head, &Side::Worktree).unwrap();
    assert_eq!(
        (text(d.left), text(d.right)),
        ("initial\n".into(), "worktree\n".into())
    );

    sb.git(&work, &["add", "f"]);
    sb.git(&work, &["mv", "f", "g"]);
    let d = file_diff(&sb.state, &work, "g", Some("f"), &Side::Head, &Side::Index).unwrap();
    assert_eq!(
        (text(d.left), text(d.right)),
        ("initial\n".into(), "worktree\n".into())
    );

    let d = file_diff(&sb.state, &work, "g", None, &Side::Head, &Side::Worktree).unwrap();
    assert_eq!(d.left, Content::Missing);
    let d = file_diff(&sb.state, &work, "f", None, &side("HEAD"), &Side::Worktree).unwrap();
    assert_eq!(d.right, Content::Missing);
    assert_eq!(
        content(&sb.state, &work, &Side::Index, "f").unwrap(),
        Content::Missing
    );
}

#[test]
fn filters_apply_to_rev_and_index_sides() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    sb.commit(
        &work,
        ".gitattributes",
        "* ident\n*.txt eol=crlf\n",
        "attrs",
    );
    sb.commit(&work, "a.txt", "$Id$\nline\n", "ident");
    let sha = sb.git(&work, &["rev-parse", "HEAD:a.txt"]);
    let want = format!("$Id: {sha} $\r\nline\r\n");
    assert_eq!(
        text(content(&sb.state, &work, &Side::Head, "a.txt").unwrap()),
        want
    );
    assert_eq!(
        text(content(&sb.state, &work, &Side::Index, "a.txt").unwrap()),
        want
    );
    std::fs::remove_file(work.join("a.txt")).unwrap();
    sb.git(&work, &["checkout", "--", "a.txt"]);
    assert_eq!(
        text(content(&sb.state, &work, &Side::Worktree, "a.txt").unwrap()),
        want
    );
}

#[test]
fn conflicted_binary_and_too_large() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    sb.git(&work, &["switch", "-qc", "side"]);
    sb.commit(&work, "f", "side\n", "side");
    sb.git(&work, &["switch", "-q", "main"]);
    sb.commit(&work, "f", "main\n", "main");
    let env = sb.state.env();
    run(
        &env,
        &work,
        &["merge", "side"],
        Kind::Write,
        Opts::default(),
    )
    .unwrap();
    for s in [Side::Worktree, Side::Index] {
        match content(&sb.state, &work, &s, "f").unwrap() {
            Content::Conflicted {
                text,
                deleted: false,
            } => {
                assert!(text.contains("<<<<<<<") && text.contains("side\n"))
            }
            c => panic!("{c:?}"),
        }
    }
    assert_eq!(
        text(content(&sb.state, &work, &Side::Head, "f").unwrap()),
        "main\n"
    );
    std::fs::write(work.join("f"), b"<<<<<<< a\x80\n").unwrap();
    assert!(matches!(
        content(&sb.state, &work, &Side::Worktree, "f").unwrap(),
        Content::Conflicted { .. }
    ));
    sb.git(&work, &["merge", "--abort"]);

    std::fs::write(work.join("bin"), b"abc\0def").unwrap();
    sb.git(&work, &["add", "bin"]);
    sb.git(&work, &["commit", "-qm", "bin"]);
    let big = vec![b'x'; MAX_SIZE as usize + 1];
    std::fs::write(work.join("big"), &big).unwrap();
    sb.git(&work, &["add", "big"]);
    sb.git(&work, &["commit", "-qm", "big"]);
    for s in [Side::Head, Side::Index, Side::Worktree] {
        assert_eq!(
            content(&sb.state, &work, &s, "bin").unwrap(),
            Content::Binary
        );
        assert_eq!(
            content(&sb.state, &work, &s, "big").unwrap(),
            Content::TooLarge { size: MAX_SIZE + 1 }
        );
    }
}

#[test]
fn submodule_gitlink_shows_its_commit() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let sub: PathBuf = work.join("sub");
    sb.git(&work, &["init", "-q", "sub"]);
    let old = sb.commit(&sub, "x", "1\n", "one");
    sb.git(&work, &["add", "sub"]);
    sb.git(&work, &["commit", "-qm", "add sub"]);
    let new = sb.commit(&sub, "x", "2\n", "two");

    let d = file_diff(&sb.state, &work, "sub", None, &Side::Head, &Side::Worktree).unwrap();
    assert_eq!(
        d.left,
        Content::Submodule {
            commit: old.clone()
        }
    );
    assert_eq!(d.right, Content::Submodule { commit: new });
    assert_eq!(
        content(&sb.state, &work, &Side::Index, "sub").unwrap(),
        Content::Submodule { commit: old }
    );
}

#[test]
fn unborn_head_is_missing() {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "empty"]);
    let repo = sb.path("empty");
    std::fs::write(repo.join("a"), "a\n").unwrap();
    assert_eq!(
        content(&sb.state, &repo, &Side::Head, "a").unwrap(),
        Content::Missing
    );
}

#[test]
fn images_as_data_urls() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    std::fs::create_dir(work.join("img")).unwrap();
    sb.commit(&work, "img/a.svg", "<svg/>", "svg");
    std::fs::write(work.join("img/a.svg"), "<svg></svg>").unwrap();
    let img = |rev, path| image(&sb.state, &work, rev, path).unwrap();
    assert_eq!(
        img(Some("HEAD"), "img/a.svg").unwrap(),
        "data:image/svg+xml;base64,PHN2Zy8+"
    );
    assert_eq!(
        img(None, "img/a.svg").unwrap(),
        "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="
    );
    assert_eq!(img(Some("HEAD"), "img/b.png"), None);
    assert_eq!(img(None, "img"), None);
    assert_eq!(img(None, "img/../img/a.svg"), None);
    assert_eq!(img(None, "/etc/a.svg"), None);
    assert!(image(&sb.state, &work, Some("-x"), "img/a.svg").is_err());
}
#[test]
fn worktree_images_stay_in_the_selected_checkout() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let nested = work.join("nested");
    fs::create_dir(&nested).unwrap();
    let rev = sb.commit(&work, "nested/image.svg", "<svg/>", "svg");
    sb.git(&work, &["rm", "nested/image.svg"]);
    sb.git(&work, &["commit", "-qm", "remove svg"]);
    sb.git(
        &work,
        &["worktree", "add", "--detach", nested.to_str().unwrap()],
    );
    fs::write(nested.join("image.svg"), "<svg></svg>").unwrap();
    fs::write(work.join("local.svg"), "<svg/>").unwrap();

    let img = |rev, path| image(&sb.state, &work, rev, path).unwrap();
    let svg = Some("data:image/svg+xml;base64,PHN2Zy8+".into());
    assert_eq!(img(None, "nested/image.svg"), None);
    assert_eq!(img(Some(&rev), "nested/image.svg"), svg);
    assert_eq!(img(None, "local.svg"), svg);
    assert!(
        image(&sb.state, &nested, None, "image.svg")
            .unwrap()
            .is_some()
    );

    crate::testutil::symlink_file("nested/image.svg", work.join("into.svg")).unwrap();
    crate::testutil::symlink_file("../local.svg", nested.join("out.svg")).unwrap();
    crate::testutil::symlink_file("local.svg", work.join("alias.svg")).unwrap();
    assert_eq!(img(None, "into.svg"), None);
    assert_eq!(img(None, "nested/out.svg"), None);
    assert_eq!(img(None, "alias.svg"), svg);
}

#[test]
fn repo_reads_keep_symlinks_at_the_checkout_boundary_and_skip_special_files() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let outside = sb.path("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret.svg"), "<svg/>").unwrap();
    crate::testutil::symlink_dir(&outside, work.join("linked")).unwrap();
    crate::testutil::symlink_file(outside.join("secret.svg"), work.join("linked.svg")).unwrap();
    let read = |path| content(&sb.state, &work, &Side::Worktree, path).unwrap();
    assert_eq!(read("linked/secret.svg"), Content::Missing);
    assert_eq!(
        read("linked.svg"),
        Content::Text {
            text: outside.join("secret.svg").display().to_string(),
            fixed: Some("It is a link, so it can only be read.".into()),
        }
    );
    assert_eq!(
        image_bytes(&sb.state, &work, None, "linked.svg").unwrap(),
        None
    );
    assert_eq!(read(".git/config"), Content::Missing);
    #[cfg(unix)]
    {
        let pipe = work.join("pipe");
        let fifo = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: a NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(read("pipe"), Content::Missing);
        assert!(loose(&pipe).is_err());
    }
}

#[test]
fn a_checked_save_keeps_a_changed_or_deleted_file_and_accepts_an_already_written_edit() {
    let sb = Sandbox::new();
    let file = sb.path("notes.txt");
    fs::write(&file, "newer\r\n").unwrap();
    let base = Some(Some(text_version("old\r\n")));

    assert!(matches!(
        save_text(&file, "edit", base).unwrap(),
        TextWrite::Conflict(Some(text)) if text == "newer\r\n"
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "newer\r\n");
    fs::remove_file(&file).unwrap();
    assert!(matches!(
        save_text(&file, "edit", base).unwrap(),
        TextWrite::Conflict(None)
    ));
    assert!(!file.exists());

    assert!(matches!(
        save_text(&file, "edit", Some(None)).unwrap(),
        TextWrite::Saved(text) if text == "edit"
    ));
    assert!(matches!(
        save_text(&file, "edit", base).unwrap(),
        TextWrite::Saved(text) if text == "edit"
    ));
}

#[test]
fn a_save_keeps_crlf_and_the_final_newline() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f");
    std::fs::write(&f, "a\r\nb\r\n").unwrap();
    let save = |text| save_text(&f, text, None);
    assert!(matches!(save("a\nx\nb"), Ok(TextWrite::Saved(t)) if t == "a\r\nx\r\nb\r\n"));
    assert_eq!(std::fs::read(&f).unwrap(), b"a\r\nx\r\nb\r\n");
    std::fs::write(&f, "a\nb").unwrap();
    assert!(matches!(save("a\nc"), Ok(TextWrite::Saved(t)) if t == "a\nc"));
    std::fs::write(&f, [0xff, 0xfe]).unwrap();
    assert!(save("x").is_err());
    assert_eq!(std::fs::read(&f).unwrap(), [0xff, 0xfe]);
}

#[test]
fn save_text_keeps_hardlinks() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    let hard = dir.path().join("b.txt");
    fs::write(&file, "old\n").unwrap();
    fs::hard_link(&file, &hard).unwrap();
    save_text(&file, "new", None).unwrap();
    assert_eq!(fs::read_to_string(&hard).unwrap(), "new\n");
}

#[cfg(unix)]
#[test]
fn save_text_keeps_permissions_and_hardlinks() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("script.sh");
    fs::write(&file, "#!/bin/sh\necho old\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    let orig_ino = fs::metadata(&file).unwrap().ino();

    let saved = save_text(&file, "#!/bin/sh\necho new", None).unwrap();
    assert!(matches!(saved, TextWrite::Saved(t) if t == "#!/bin/sh\necho new\n"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "#!/bin/sh\necho new\n");
    assert_ne!(fs::metadata(&file).unwrap().ino(), orig_ino);
    assert_eq!(
        fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o755
    );

    let hard = dir.path().join("hard.sh");
    fs::hard_link(&file, &hard).unwrap();
    let ino = fs::metadata(&file).unwrap().ino();
    save_text(&file, "#!/bin/sh\necho both", None).unwrap();
    assert_eq!(fs::metadata(&file).unwrap().ino(), ino);
    assert_eq!(fs::read_to_string(&hard).unwrap(), "#!/bin/sh\necho both\n");
}

#[test]
fn save_text_refuses_read_only_files() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("ro.txt");
    fs::write(&file, "old\n").unwrap();
    let orig = fs::metadata(&file).unwrap().permissions();
    let mut ro = orig.clone();
    ro.set_readonly(true);
    fs::set_permissions(&file, ro).unwrap();

    let err = save_text(&file, "new", None).unwrap_err();
    assert!(matches!(
        err,
        Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), "old\n");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

    fs::set_permissions(&file, orig).unwrap();
}

#[test]
fn save_text_keeps_symlink_and_writes_target() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("real.txt");
    let link = dir.path().join("link.txt");
    fs::write(&target, "old\n").unwrap();
    #[cfg(unix)]
    fs::set_permissions(&target, std::os::unix::fs::PermissionsExt::from_mode(0o750)).unwrap();
    crate::testutil::symlink_file(&target, &link).unwrap();

    let saved = save_text(&link, "new", None).unwrap();
    assert!(matches!(saved, TextWrite::Saved(t) if t == "new\n"));
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read_link(&link).unwrap(), target);
    assert_eq!(fs::read_to_string(&target).unwrap(), "new\n");
    #[cfg(unix)]
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&target).unwrap().permissions())
            & 0o777,
        0o750
    );

    let broken = dir.path().join("broken.txt");
    crate::testutil::symlink_file(dir.path().join("missing.txt"), &broken).unwrap();
    assert!(save_text(&broken, "new", None).is_err());
    assert!(fs::symlink_metadata(&broken).unwrap().is_symlink());
}

#[test]
fn loose_files_are_text_binary_or_too_large() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f");
    std::fs::write(&f, "hi").unwrap();
    assert_eq!(
        loose(&f).unwrap(),
        Content::Text {
            text: "hi".into(),
            fixed: None,
        }
    );
    std::fs::write(&f, [0xff, 0xfe]).unwrap();
    assert_eq!(loose(&f).unwrap(), Content::Binary);
    std::fs::write(&f, vec![b'x'; MAX_SIZE as usize + 1]).unwrap();
    assert_eq!(loose(&f).unwrap(), Content::TooLarge { size: MAX_SIZE + 1 });
}

#[test]
fn loose_images_read_bytes_up_to_the_viewer_limit() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("image.png");
    assert_eq!(loose_image(dir.path()).unwrap(), None);
    assert_eq!(loose_image(&file).unwrap(), None);
    fs::write(&file, [0xff, 0x00]).unwrap();
    assert_eq!(loose_image(&file).unwrap(), Some(vec![0xff, 0x00]));
    fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(MAX_SIZE + 1)
        .unwrap();
    assert_eq!(loose_image(&file).unwrap(), None);
}

#[test]
fn smudged_blob_exceeding_max_size_is_refused_without_reading_it_whole() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    // git buffers a filter's whole output itself; the cap keeps us from reading it all.
    let smudge = "sh -c \"dd if=/dev/zero bs=65536 count=400 2>/dev/null\"";
    sb.git(&work, &["config", "filter.huge.smudge", smudge]);
    sb.commit(&work, ".gitattributes", "*.big filter=huge\n", "attrs");
    sb.commit(&work, "ptr.big", "pointer\n", "ptr");

    for side in [Side::Head, Side::Index] {
        assert_eq!(
            content(&sb.state, &work, &side, "ptr.big").unwrap(),
            Content::TooLarge { size: MAX_SIZE + 1 }
        );
    }
    assert_eq!(
        image_bytes(&sb.state, &work, Some("HEAD"), "ptr.big").unwrap(),
        None
    );
}

#[test]
fn an_emptied_file_stays_empty_and_mixed_endings_stay_as_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("f");
    let save = |old: &str, text: &str| {
        fs::write(&f, old).unwrap();
        save_text(&f, text, None).unwrap();
        fs::read_to_string(&f).unwrap()
    };
    assert_eq!(save("a\n", ""), "");
    assert_eq!(save("a\r\nb\nc\n", "a\r\nb\nd\n"), "a\r\nb\nd\n");
}

#[test]
fn a_file_that_went_with_its_folder_is_written_again_only_in_a_repository() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let again = |file: &Path| save_text(file, "mine\n", Some(None));
    let file = repo.join("src/deep/f.rs");
    assert!(matches!(again(&file), Ok(TextWrite::Saved(_))));
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine\n");
    assert!(again(&sb.path("gone/f.rs")).is_err());
    assert!(!sb.path("gone").exists());
}

#[test]
fn lines_are_counted_before_the_first_commit() {
    let sb = Sandbox::new();
    let repo = sb.path("new");
    fs::create_dir_all(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    fs::write(repo.join("staged"), "a\nb\n").unwrap();
    sb.git(&repo, &["add", "staged"]);
    fs::write(repo.join("untracked"), "a\n").unwrap();
    let counts = working_line_counts(&sb.state.env(), &repo).unwrap();
    assert_eq!(counts["staged"], Some((2, 0)));
    assert_eq!(counts["untracked"], Some((1, 0)));
}

#[test]
fn file_reads_and_diffs_avoid_repeated_lfs_and_conflict_checks() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    sb.commit(&work, "a.txt", "one\n", "add a");
    sb.commit(&work, "b.txt", "two\n", "add b");
    fs::write(work.join("a.txt"), "one edited\n").unwrap();
    fs::write(work.join("b.txt"), "two staged\n").unwrap();
    sb.git(&work, &["add", "b.txt"]);

    let trace = sb.path("git.trace");
    sb.state
        .env
        .write()
        .unwrap()
        .vars
        .push(("GIT_TRACE".into(), trace.display().to_string()));

    let d1 = file_diff(
        &sb.state,
        &work,
        "a.txt",
        None,
        &Side::Head,
        &Side::Worktree,
    )
    .unwrap();
    assert_eq!(
        (text(d1.left), text(d1.right)),
        ("one\n".into(), "one edited\n".into())
    );
    let d2 = file_diff(&sb.state, &work, "b.txt", None, &Side::Head, &Side::Index).unwrap();
    assert_eq!(
        (text(d2.left), text(d2.right)),
        ("two\n".into(), "two staged\n".into())
    );
    assert_eq!(
        text(content(&sb.state, &work, &Side::Worktree, "a.txt").unwrap()),
        "one edited\n"
    );

    let ran: Vec<String> = fs::read_to_string(&trace)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once("built-in: ").map(|(_, c)| c.to_owned()))
        .collect();
    let all = ran.join("\n");
    let count = |needle: &str| ran.iter().filter(|c| c.contains(needle)).count();
    assert_eq!(count("git rev-parse"), 0, "rev-parse runs:\n{all}");
    assert!(count("git grep") <= 1, "grep runs:\n{all}");
    assert!(count("ls-files -u") <= 1, "ls-files -u runs:\n{all}");

    sb.commit(&work, ".gitattributes", "*.bin filter=lfs\n", "lfs");
    assert!(crate::git::remotes::lfs_in_play(&sb.state.env(), &work, "HEAD").unwrap());

    sb.git(&work, &["switch", "-qc", "conflict-side"]);
    sb.commit(&work, "a.txt", "side\n", "side");
    sb.git(&work, &["switch", "-q", "main"]);
    sb.commit(&work, "a.txt", "main\n", "main");
    let env = sb.state.env();
    run(
        &env,
        &work,
        &["merge", "conflict-side"],
        Kind::Write,
        Opts::default(),
    )
    .unwrap();
    assert!(matches!(
        content(&sb.state, &work, &Side::Worktree, "a.txt").unwrap(),
        Content::Conflicted { deleted: false, .. }
    ));
}

#[test]
fn a_rev_against_the_worktree_includes_untracked_and_conflicted_files() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    let base = sb.git(&work, &["rev-parse", "HEAD"]);
    sb.git(&work, &["switch", "-qc", "side"]);
    sb.commit(&work, "f", "side\n", "side");
    sb.git(&work, &["switch", "-q", "main"]);
    sb.commit(&work, "committed.txt", "c\n", "committed");
    sb.commit(&work, "f", "main\n", "main");
    let env = sb.state.env();
    run(
        &env,
        &work,
        &["merge", "side"],
        Kind::Write,
        Opts::default(),
    )
    .unwrap();
    fs::write(work.join("untracked.txt"), "new\n").unwrap();

    let changes = list_changes(&env, &work, &side(&base), &Side::Worktree).unwrap();
    let all = changes.iter().map(|c| (&*c.path, c.index, c.conflicted));
    let mut all: Vec<_> = all.collect();
    all.sort();
    let want = [
        ("committed.txt", 'A', false),
        ("f", 'U', true),
        ("untracked.txt", '?', false),
    ];
    assert_eq!(all, want);
}

#[test]
fn folders_read_as_folder_instead_of_missing() {
    let sb = Sandbox::new();
    let work = sb.clone_pair("work");
    sb.commit(&work, "sub/a.txt", "a\n", "sub");
    for side in [Side::Worktree, Side::Head] {
        for path in ["sub", "sub/"] {
            assert_eq!(
                content(&sb.state, &work, &side, path).unwrap(),
                Content::Folder,
                "{side:?} {path}"
            );
        }
    }
    assert_eq!(loose(&work.join("sub")).unwrap(), Content::Folder);
}
