use super::lines::{LINE, strip, tidy};
use std::sync::mpsc;

use super::*;
use crate::git::testutil::Sandbox;

/// What `values` and readiness pattern `ready` make of `chunks`, read one by one.
fn lines(values: &[(&str, &str)], ready: Option<&str>, chunks: &[&[u8]]) -> Vec<Output> {
    let got = Mutex::new(vec![]);
    let out = |o: Output| got.lock().unwrap().push(o);
    let values: Vec<_> = values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let mut lines = Lines {
        pending: vec![],
        skipping: false,
        redact: redactions(values.iter().map(|(_, v)| v.as_str())),
        ready: ready.map(|r| Regex::new(r).unwrap()),
    };
    chunks.iter().for_each(|c| lines.feed(c, &out));
    lines.flush(&out);
    got.into_inner().unwrap()
}

fn text(got: &[Output]) -> String {
    got.iter()
        .map(|o| match o {
            Output::Line(l) => format!("{l}|"),
            _ => String::new(),
        })
        .collect()
}

#[test]
fn a_line_loses_its_escapes_and_what_a_carriage_return_overwrote() {
    let plain = |s: &str| tidy(&strip(s));
    assert_eq!(plain("\x1b[1;32mready\x1b[0m in 3 ms"), "ready in 3 ms");
    assert_eq!(plain("10%\r20%\r30%"), "30%");
    assert_eq!(plain("\x1b]0;title\x07a\tb  \r"), "a\tb");
}

#[test]
fn strip_removes_osc_st_hyperlinks_and_charset_escapes() {
    let plain = |s: &str| tidy(&strip(s));
    assert_eq!(
        plain("\x1b]8;;https://example.com\x1b\\link\x1b]8;;\x1b\\"),
        "link"
    );
    assert_eq!(plain("a\x1b(Bb\x1b)0c"), "abc");
    assert_eq!(plain("left\x1b]0;unterminated"), "left");
}

#[test]
fn lines_are_redacted_and_readiness_fires_once_on_the_line_as_printed() {
    let got = lines(
        &[("T", "s3cr3t-value"), ("P", "42"), ("PORT", "3000")],
        Some("listening on \\d+"),
        &[
            b"token s3cr3t-",
            b"value port 42\r\nlistening on 3000\nlistening on 3001\npartial",
        ],
    );
    let line = |s: &str| Output::Line(s.into());
    assert_eq!(
        got,
        [
            line("token [redacted] port 42"),
            line("listening on [redacted]"),
            Output::Ready,
            line("listening on 3001"),
            line("partial"),
        ]
    );
}

#[test]
fn a_line_not_ended_is_shown_redacted_and_again_when_it_ends() {
    let got = Mutex::new(vec![]);
    let out = |o: Output| got.lock().unwrap().push(o);
    let mut lines = Lines {
        pending: vec![],
        skipping: false,
        redact: redactions(["s3cr3t-token"]),
        ready: Some(Regex::new("proceed").unwrap()),
    };
    lines.feed(b"Ok to proceed? s3cr3t-", &out);
    assert!(lines.is_open());
    lines.show_open(&out);
    lines.feed(b"token (y)\n", &out);
    assert!(!lines.is_open());
    lines.feed(&[b'a'; LINE + 32], &out);
    assert!(!lines.is_open(), "the rest of a cut line");
    let got = got.into_inner().unwrap();
    assert_eq!(
        got[..3],
        [
            Output::Open("Ok to proceed? [redacted]".into()),
            Output::Ready,
            Output::Line("Ok to proceed? [redacted] (y)".into()),
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_run_that_asks_for_the_cursor_gets_no_words_typed() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let def = Definition {
        name: "cursor".into(),
        command: r"printf '\033[6n'; sleep 0.3; echo end".into(),
        ..Default::default()
    };
    let got = printed(&sb, &repo, &def);
    assert_eq!(got, [Output::Line("end".into()), Output::Exit(Some(0))]);
}

#[test]
fn a_value_at_a_blank_edge_or_split_by_an_escape_is_redacted() {
    let got = lines(
        &[("A", "hunter2 "), ("B", "  lead99"), ("C", "ABCDEFGH")],
        None,
        &[b"pw hunter2 \r\nx  lead99\nABCD\x1b[0mEFGH ok\n"],
    );
    assert_eq!(text(&got), "pw [redacted]|x[redacted]|[redacted] ok|");
}

#[test]
fn a_long_line_keeps_its_start_with_a_value_across_the_cut_redacted() {
    let secret = "SPLITSECRET-9x7q";
    let mut long = vec![b'a'; LINE - 4];
    long.extend_from_slice(secret.as_bytes());
    long.extend_from_slice(&[b'b'; 9000]);
    let got = text(&lines(&[("T", secret)], None, &[&long, b"rest\nnext\n"]));
    let end = &got[got.len() - 40..];
    assert!(!got.contains("SPLIT") && !got.contains("9x7q"), "{end}");
    assert!(
        !got.contains("rest") && got.ends_with("a[red … (line cut)|next|"),
        "{end}"
    );
    let line = got.split('|').next().unwrap();
    assert!(line.len() <= LINE + " … (line cut)".len(), "{}", line.len());
}

#[test]
fn a_value_repeated_across_a_long_line_never_shows_a_piece() {
    let secret = "Zq9#Kx2!wP";
    let long = format!("{}\n", secret.repeat(LINE)).into_bytes();
    let chunks: Vec<&[u8]> = long.chunks(8192).collect();
    let got = text(&lines(&[("T", secret)], None, &chunks));
    assert!(
        !got.contains("Zq") && !got.contains("wP"),
        "{}",
        &got[..200]
    );
    assert!(
        got.ends_with(" … (line cut)|"),
        "{}",
        &got[got.len() - 40..]
    );
}

/// What `def` prints in `repo`, empty lines left out, to its exit.
fn printed(sb: &Sandbox, repo: &Path, def: &Definition) -> Vec<Output> {
    let (tx, rx) = mpsc::channel();
    let _run = start(&sb.state, repo, def, move |o| _ = tx.send(o)).unwrap();
    let mut got = vec![];
    let shown = |o: &Output| !matches!(o, Output::Open(_)) && *o != Output::Line(String::new());
    for o in rx.iter().filter(shown) {
        let exit = matches!(o, Output::Exit(_));
        got.push(o);
        if exit {
            break;
        }
    }
    got
}

#[cfg(windows)]
#[test]
fn cmd_runs_in_a_folder_whose_path_holds_its_metacharacters() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let folder = "a&b ^c (100%)";
    std::fs::create_dir_all(repo.join(folder)).unwrap();
    let def = Definition {
        name: "cd".into(),
        // `%CD%` would reach cmd's parser expanded, so `cd` prints it instead.
        command: "cd".into(),
        folder: folder.into(),
        ..Default::default()
    };
    let got = printed(&sb, &repo, &def);
    let [Output::Line(cd), Output::Exit(Some(0))] = &got[..] else {
        panic!("{got:?}")
    };
    assert!(cd.ends_with(&format!("\\{folder}")), "{cd}");
}

#[cfg(windows)]
#[test]
fn cmd_runs_a_quoted_program_path_and_expands_its_dynamic_variables() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let dir = repo.join("with space");
    std::fs::create_dir_all(&dir).unwrap();
    let comspec = std::env::var("COMSPEC").unwrap();
    std::fs::copy(comspec, dir.join("c.exe")).unwrap();
    let def = |command: String| Definition {
        name: "cmd".into(),
        command,
        ..Default::default()
    };
    let quoted = format!(
        "\"{}\" /C echo said-hi && exit 4",
        dir.join("c.exe").display()
    );
    assert_eq!(
        printed(&sb, &repo, &def(quoted)),
        [Output::Line("said-hi".into()), Output::Exit(Some(4))]
    );
    let got = printed(&sb, &repo, &def("echo cd=%CD% && echo r=%RANDOM%".into()));
    let [Output::Line(cd), Output::Line(r), Output::Exit(Some(0))] = &got[..] else {
        panic!("{got:?}")
    };
    assert!(cd.to_lowercase().ends_with("\\repo"), "{cd}");
    let digits = r.strip_prefix("r=").unwrap();
    assert!(
        !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()),
        "{r}"
    );
}

#[cfg(windows)]
#[test]
fn every_line_after_a_batch_file_runs() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    std::fs::write(repo.join("say.cmd"), "@echo %1\r\n").unwrap();
    let def = Definition {
        name: "lines".into(),
        command: "say one && \".\\say.cmd\" two\necho \"three && say\"".into(),
        ..Default::default()
    };
    let line = |l: &str| Output::Line(l.into());
    assert_eq!(
        printed(&sb, &repo, &def),
        [
            line("one"),
            line("two"),
            line("\"three && say\""),
            Output::Exit(Some(0))
        ]
    );
}

#[test]
fn a_missing_folder_fails_the_start() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let def = Definition {
        name: "web".into(),
        command: "echo ran > ran.txt".into(),
        folder: "web".into(),
        ..Default::default()
    };
    let e = start(&sb.state, &repo, &def, |_| {})
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("is not a folder"), "{e}");
    assert!(!repo.join("ran.txt").exists());
}

#[test]
fn create_does_not_shadow_or_replace_a_shared_process() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let store = RepoStore::open(&sb.state, &repo).unwrap();
    store
        .set_default(&sb.state, Kind::Processes, Scope::Shared)
        .unwrap();
    let original = Definition {
        name: "dev".into(),
        command: "make serve".into(),
        agents: Agents::Read,
        ..Default::default()
    };
    create(&sb.state, &repo, &original).unwrap();
    let item = store
        .item(&sb.state, Kind::Processes, Scope::Shared, "dev.toml")
        .unwrap();
    let bytes = std::fs::read(&item.path).unwrap();
    let draft = Definition {
        name: "dev".into(),
        command: "make watch".into(),
        ..Default::default()
    };
    store
        .set_default(&sb.state, Kind::Processes, Scope::Local)
        .unwrap();
    for trusted in [false, true] {
        if trusted {
            store.accept(&sb.state, &item).unwrap();
        }
        let grants = store::accepted_items(&sb.state.get_settings());
        assert!(
            matches!(create(&sb.state, &repo, &draft), Err(Error::ProcessExists(n)) if n == "dev")
        );
        assert_eq!(std::fs::read(&item.path).unwrap(), bytes);
        assert_eq!(store::accepted_items(&sb.state.get_settings()), grants);
        assert_eq!(store.list(&sb.state, Kind::Processes).unwrap().len(), 1);
    }
    assert_eq!(get(&sb.state, &repo, "dev").unwrap(), original);
}

#[test]
fn concurrent_creates_keep_the_winning_process_definition() {
    let first = Sandbox::new();
    let second = Sandbox::new();
    let repo = first.clone_pair("repo");
    let a = Definition {
        name: "dev".into(),
        command: "echo first".into(),
        agents: Agents::Read,
        ..Default::default()
    };
    let b = Definition {
        command: "echo second".into(),
        agents: Agents::Start,
        ..a.clone()
    };
    let barrier = std::sync::Barrier::new(2);
    let attempt = |state: &AppState, def: &Definition| {
        barrier.wait();
        create(state, &repo, def)
    };
    let (one, two) = std::thread::scope(|s| {
        let one = s.spawn(|| attempt(&first.state, &a));
        let two = attempt(&second.state, &b);
        (one.join().unwrap(), two)
    });
    let (state, winner) = match (one, two) {
        (Ok(()), Err(Error::ProcessExists(n))) if n == "dev" => (&first.state, a),
        (Err(Error::ProcessExists(n)), Ok(())) if n == "dev" => (&second.state, b),
        results => panic!("expected one creation and one name conflict: {results:?}"),
    };
    assert_eq!(get(state, &repo, "dev").unwrap(), winner);
}

#[test]
fn a_change_is_refused_over_a_newer_definition_but_access_is_set_on_it() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let web = |command: &str, agents| Definition {
        name: "web".into(),
        command: command.into(),
        agents,
        ..Default::default()
    };
    let was = web("old", Agents::Start);
    save(&sb.state, &repo, &web("new", Agents::Start)).unwrap();
    assert!(change(&sb.state, &repo, &was, &web("mine", Agents::Start)).is_err());
    assert!(change(&sb.state, &repo, &was, &was).is_err());
    for agents in [Agents::Closed, Agents::Read] {
        change(&sb.state, &repo, &was, &web("old", agents)).unwrap();
        assert_eq!(get(&sb.state, &repo, "web").unwrap(), web("new", agents));
    }
}

#[test]
fn a_process_is_open_to_agents_until_a_person_closes_it() {
    for (line, agents) in [
        ("", Agents::Start),
        // What 0.11.3 wrote without being asked.
        ("agents = \"off\"", Agents::Start),
        ("agents = \"start\"", Agents::Start),
        ("agents = \"read\"", Agents::Read),
        ("agents = \"closed\"", Agents::Closed),
    ] {
        let def = from_file(format!("command = \"make\"\n{line}").as_bytes()).unwrap();
        assert_eq!(def.agents, agents, "{line}");
        let named = Definition {
            name: "web".into(),
            ..def.clone()
        };
        let files = definition_file(&named).unwrap();
        assert_eq!(from_file(&files[Path::new("")]).unwrap(), def, "{line}");
        // The words a computer on 0.11.3 knows.
        let told = serde_json::to_value(agents).unwrap();
        assert!(["off", "read", "start"].contains(&told.as_str().unwrap()));
        assert_eq!(serde_json::from_value::<Agents>(told).unwrap(), agents);
        assert_eq!(def.allows(Agents::Start).is_ok(), agents == Agents::Start);
        assert_eq!(def.allows(Agents::Read).is_ok(), agents != Agents::Closed);
    }
}

#[test]
fn a_definition_round_trips_and_a_bad_one_is_refused() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let def = Definition {
        name: "web".into(),
        command: "npm run dev".into(),
        folder: "web".into(),
        profile: Some("dev".into()),
        ready: Some("ready in".into()),
        agents: Agents::Read,
    };
    save(&sb.state, &repo, &def).unwrap();
    assert_eq!(get(&sb.state, &repo, "web").unwrap(), def);
    let start = Definition {
        agents: Agents::Start,
        ..def.clone()
    };
    save(&sb.state, &repo, &start).unwrap();
    assert_eq!(get(&sb.state, &repo, "web").unwrap().agents, Agents::Start);
    for bad in [
        Definition {
            name: "../x".into(),
            ..def.clone()
        },
        Definition {
            folder: "../out".into(),
            ..def.clone()
        },
        Definition {
            ready: Some("(".into()),
            ..def.clone()
        },
    ] {
        assert!(save(&sb.state, &repo, &bad).is_err(), "{bad:?}");
    }
    let shared = repo.join(".detached/processes/team.toml");
    std::fs::create_dir_all(shared.parent().unwrap()).unwrap();
    std::fs::write(&shared, "command = \"make serve\"\nagents = \"start\"\n").unwrap();
    let e = get(&sb.state, &repo, "team").unwrap_err().to_string();
    assert!(e.contains("Accept it"), "{e}");
    let dotted = Definition {
        name: "web.toml".into(),
        ..def.clone()
    };
    save(&sb.state, &repo, &dotted).unwrap();
    assert_eq!(get(&sb.state, &repo, "web.toml").unwrap().name, "web.toml");
    assert_eq!(get(&sb.state, &repo, "web").unwrap().agents, Agents::Start);
    remove(&sb.state, &repo, "web.toml").unwrap();
    remove(&sb.state, &repo, "web").unwrap();
    let names: Vec<_> = list(&sb.state, &repo)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["team"]);
}

#[test]
fn a_run_gets_its_profile_prints_redacted_and_shows_its_exit() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let secret = "not-a-real-secret-0042";
    secrets::save(&sb.state, "dev", &[("API_TOKEN".into(), secret.into())]).unwrap();
    let command = if cfg!(windows) {
        "echo token=%API_TOKEN% && echo up && exit 3"
    } else {
        "echo \"token=$API_TOKEN\" && echo up && exit 3"
    };
    let def = Definition {
        name: "echo".into(),
        command: command.into(),
        profile: Some("dev".into()),
        ready: Some("^up$".into()),
        ..Default::default()
    };
    assert_eq!(
        printed(&sb, &repo, &def),
        [
            Output::Line("token=[redacted]".into()),
            Output::Line("up".into()),
            Output::Ready,
            Output::Exit(Some(3)),
        ]
    );
}

#[cfg(unix)]
#[test]
fn stop_ends_the_process_and_what_it_started() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let def = Definition {
        name: "sleepy".into(),
        command: "sleep 30 & echo started; wait".into(),
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let run = start(&sb.state, &repo, &def, move |o| _ = tx.send(o)).unwrap();
    assert_eq!(rx.recv().unwrap(), Output::Line("started".into()));
    run.stop();
    assert!(matches!(rx.recv().unwrap(), Output::Exit(_)));
    // SAFETY: signal 0 only checks that the group has a process.
    assert_ne!(unsafe { libc::killpg(run.pid() as i32, 0) }, 0);
}

#[cfg(unix)]
#[test]
fn stop_still_ends_what_outlived_the_leader() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let def = Definition {
        name: "daemon".into(),
        // The leader exits once its child ignores the hangup that exit sends.
        command: "(trap '' HUP; touch ready; exec sleep 60) >/dev/null 2>&1 & \
            until [ -e ready ]; do :; done; echo started"
            .into(),
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let run = start(&sb.state, &repo, &def, move |o| _ = tx.send(o)).unwrap();
    assert_eq!(rx.recv().unwrap(), Output::Line("started".into()));
    // SAFETY: signal 0 only checks that the group has a process.
    let group = || unsafe { libc::killpg(run.pid() as i32, 0) } == 0;
    assert!(group());
    run.stop();
    assert!(!group());
    assert!(matches!(rx.recv().unwrap(), Output::Exit(_)));
}

#[cfg(unix)]
#[test]
fn stop_ends_a_child_with_a_group_of_its_own() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let def = Definition {
        name: "server".into(),
        command: "set -m; sleep 60 & echo $!; wait".into(),
        ..Default::default()
    };
    let (tx, rx) = mpsc::channel();
    let run = start(&sb.state, &repo, &def, move |o| _ = tx.send(o)).unwrap();
    let Output::Line(pid) = rx.recv().unwrap() else {
        panic!("no pid");
    };
    let pid = pid.trim().parse().unwrap();
    assert!(crate::testutil::alive(pid));
    run.stop();
    assert!(!crate::testutil::alive(pid));
}

#[test]
fn a_run_gets_the_login_shell_s_environment() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let login = vec![("LOGIN_ONLY_TEST".to_string(), "from-zprofile".to_string())];
    sb.state.env.write().unwrap().login = Arc::new(login);
    let command = match cfg!(windows) {
        true => "echo got-%LOGIN_ONLY_TEST%",
        false => "echo got-$LOGIN_ONLY_TEST",
    };
    let def = Definition {
        name: "env".into(),
        command: command.into(),
        ..Default::default()
    };
    let got = printed(&sb, &repo, &def);
    assert_eq!(got[0], Output::Line("got-from-zprofile".into()));
}

#[test]
fn remove_enforces_trust_and_deletes_folder_definitions() {
    let sb = Sandbox::new();
    let repo = sb.clone_pair("repo");
    let store = RepoStore::open(&sb.state, &repo).unwrap();

    let shared_file = repo.join(".detached/processes/team.toml");
    std::fs::create_dir_all(shared_file.parent().unwrap()).unwrap();
    std::fs::write(&shared_file, "command = \"echo team\"\n").unwrap();
    let err = remove(&sb.state, &repo, "team").unwrap_err().to_string();
    assert!(err.contains("Accept"), "{err}");
    assert!(shared_file.is_file());

    let item = store
        .item(&sb.state, Kind::Processes, Scope::Shared, "team.toml")
        .unwrap();
    store.accept(&sb.state, &item).unwrap();
    remove(&sb.state, &repo, "team").unwrap();
    assert!(!shared_file.exists());
    assert!(
        !store::accepted_items(&sb.state.get_settings())
            .contains_key(item.path.to_string_lossy().as_ref())
    );

    let folder = repo.join(".detached/processes/grouped.toml");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("child.toml"), "command = \"echo group\"\n").unwrap();
    let err = remove(&sb.state, &repo, "grouped").unwrap_err().to_string();
    assert!(err.contains("Accept"), "{err}");
    assert!(folder.is_dir());

    let item = store
        .item(&sb.state, Kind::Processes, Scope::Shared, "grouped.toml")
        .unwrap();
    store.accept(&sb.state, &item).unwrap();
    remove(&sb.state, &repo, "grouped").unwrap();
    assert!(!folder.exists());
    assert!(list(&sb.state, &repo).unwrap().is_empty());
}

#[test]
fn a_cancelled_check_keeps_the_earlier_verdict() {
    use std::sync::atomic::Ordering;

    let sb = Sandbox::new();
    let repo = crate::os::canonical(&sb.clone_pair("repo")).unwrap();
    crate::council::marks::mark_repo(&sb.state, repo.to_str().unwrap()).unwrap();
    let hold = sb.path("hold");
    let started = sb.path("started");
    let command = if cfg!(windows) {
        format!(
            "if exist \"{}\" (echo 1>\"{}\" & ping -n 60 127.0.0.1 >NUL)",
            hold.display(),
            started.display()
        )
    } else {
        format!(
            "if [ -f '{}' ]; then : > '{}' && sleep 60; fi",
            hold.display(),
            started.display()
        )
    };
    let def = Definition {
        name: gate::NAME.into(),
        command,
        agents: Agents::Start,
        ..Default::default()
    };
    save(&sb.state, &repo, &def).unwrap();
    let head = sb.git(&repo, &["rev-parse", "HEAD"]);
    assert_eq!(
        gate::run_for_review(&sb.state, (&repo).into(), &Cancel::default())
            .unwrap()
            .exit_code,
        Some(0)
    );
    assert_eq!(
        gate::status(&sb.state, &repo, "main", &head),
        Ok(gate::Status::Passed)
    );

    std::fs::write(&hold, "").unwrap();
    let cancel = Cancel::default();
    let (c, s) = (cancel.clone(), started.clone());
    let stopper = std::thread::spawn(move || {
        crate::testutil::eventually("the check started", || s.exists());
        c.store(true, Ordering::SeqCst);
    });
    let ran = gate::run_for_review(&sb.state, (&repo).into(), &cancel);
    stopper.join().unwrap();
    assert!(matches!(ran, Err(Error::Cancelled)), "{ran:?}");
    assert_eq!(
        gate::status(&sb.state, &repo, "main", &head),
        Ok(gate::Status::Passed)
    );
}
