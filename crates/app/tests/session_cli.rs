//! `detached --session`, the debug builds' way to `kernel::Session`, on the fake CLI.
#![cfg(debug_assertions)]

use std::io::Write;
use std::process::{Command, Stdio};

use detached_core::adapters::{BLOCK, CLAUDE, Config};
use detached_core::git::testutil::Sandbox;
use detached_core::logger;

const USAGE: &str =
    "usage: detached --session <repo> [prompt] [--past | --resume <id> | --delete <id>]
stdin: prompts, y/a/n to an ask, /mode <ask|edits|plan|auto>, /model <name>, /stop <task id>";

/// A sandbox with a repo and `fake_claude` as Claude's CLI.
fn sandbox() -> Sandbox {
    let sb = Sandbox::new();
    let fake = detached_core::testutil::claude::fake();
    let cli = [(CLAUDE.id.into(), fake.display().to_string())].into();
    sb.state
        .set_block(
            BLOCK,
            Config {
                cli,
                ..Config::default()
            },
        )
        .unwrap();
    let repo = sb.path("repo");
    std::fs::create_dir(&repo).unwrap();
    sb.git(&repo, &["init", "-q"]);
    sb.commit(&repo, "README.md", "hi\n", "init");
    sb
}

/// `detached --session <repo> <args>` with `stdin`: its stdout and exit code.
fn session(sb: &Sandbox, args: &[&str], stdin: &str) -> (String, i32) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_detached"));
    c.arg("--session").arg(sb.path("repo")).args(args);
    c.envs(sb.state.env().vars);
    for (k, p) in [
        ("CLAUDE_CONFIG_DIR", "claude"),
        ("XDG_CONFIG_HOME", "home/.config"),
    ] {
        c.env(k, sb.path(p));
    }
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

#[test]
fn a_session_runs_a_turn_answers_its_ask_from_stdin_resumes_with_its_history_lists_and_deletes() {
    let sb = sandbox();
    let (out, code) = session(&sb, &["ask; say done"], "y\n");
    assert_eq!(code, 0, "{out}");
    for line in [
        "[session] ",
        "> ask; say done",
        "[ask] Write notes.txt: y once, a always, n reject",
        "picked allow\ndone\n[end] Some(EndTurn)",
        "[usage] 1200 of 200000 tokens, cost $0.0100",
        "[limits] 5h 12.5%",
        "[account] - on Anthropic API",
        "[ended] Closed",
    ] {
        assert!(out.contains(line), "{line:?} in {out}");
    }
    let id = out
        .split("[session] ")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();

    // No prompt: the prompts come from stdin until its end.
    let (out, code) = session(&sb, &["--resume", id], "say again\n");
    assert_eq!(code, 0, "{out}");
    let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s:?} in {out}"));
    assert!(at(&format!("[session] {id}")) < at("> ask; say done"));
    assert!(
        at("[tool] Write notes.txt (completed)")
            < at("picked allow\ndone\n[model] claude-sonnet-9\n> say again")
    );
    assert!(out[at("> say again")..].contains("\nagain\n[end]"), "{out}");

    let (out, code) = session(&sb, &["--past"], "");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.starts_with(id) && out.trim_end().ends_with("ask; say done"),
        "{out}"
    );
    let (out, code) = session(&sb, &["--delete", id], "");
    assert_eq!((out.trim(), code), (format!("deleted {id}").as_str(), 0));
    assert_eq!(session(&sb, &["--past"], ""), (String::new(), 0));
}

#[test]
fn mode_and_model_switch_between_turns_and_an_unknown_one_is_refused() {
    let sb = sandbox();
    let stdin = "/mode auto\nmodel\n/model nope\n/mode yolo\n/model haiku\nmodel\n/stop task-1\n";
    let (out, code) = session(&sb, &[], stdin);
    assert_eq!(code, 0, "{out}");
    let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s:?} in {out}"));
    assert!(at("[config] mode ask, model default") < at("[config] mode auto, model default"));
    assert!(at("> model\ndefault auto\n") < at("[refused] this session offers no model nope"));
    assert!(at("[refused] no mode yolo") < at("[config] mode auto, model haiku"));
    assert!(out.contains("> model\nhaiku auto\n"), "{out}");
}

#[test]
fn an_old_chat_prints_its_transcript_and_cannot_be_deleted() {
    let sb = sandbox();
    let (out, code) = session(&sb, &["say earlier"], "");
    assert_eq!(code, 0, "{out}");
    let id = out
        .split("[session] ")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();
    let index = sb.state.data_dir.join("sessions.json");
    std::fs::write(
        &index,
        serde_json::json!({(id): {"archived": false}}).to_string(),
    )
    .unwrap();
    let (out, code) = session(&sb, &["--resume", id], "say newer\n");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains("You: say earlier") && !out.contains("newer"),
        "{out}"
    );
    assert_eq!(session(&sb, &["--delete", id], "").1, 1);
    assert!(session(&sb, &["--past"], "").0.starts_with(id));
}

#[test]
fn an_unknown_answer_asks_again_and_a_cyrillic_y_allows() {
    let sb = sandbox();
    let (out, code) = session(&sb, &["ask; say done"], "yes\n\u{443}\n");
    assert_eq!(code, 0, "{out}");
    let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s:?} in {out}"));
    assert!(at("[ask] \"yes\": y once") < at("[answer] Once"));
    assert!(at("[answer] Once") < at("picked allow\ndone"));
}

#[test]
fn a_missing_id_a_mistyped_flag_or_two_actions_print_the_usage_and_open_nothing() {
    let sb = sandbox();
    for args in [
        &["--resume"][..],
        &["--delete", "--past"],
        &["--pats"],
        &["--past", "--delete", "x"],
    ] {
        let (out, code) = session(&sb, args, "");
        assert_eq!((out.trim(), code), (USAGE, 2), "{args:?}");
    }
}

#[test]
fn the_log_file_tells_the_day_without_a_word_of_the_chat() {
    let sb = sandbox();
    let (out, _) = session(&sb, &["say tulips"], "");
    let id = out.split("[session] ").nth(1).unwrap().get(..8).unwrap();
    let log = std::fs::read_to_string(logger::path(&sb.state.data_dir)).unwrap();
    let mut rest = log.as_str();
    for part in [
        "info  app     Detached ",
        " starts as one session of the console on ",
        "info  agent   Started ",
        &format!(" chat {id} in repo: works"),
        &format!(" chat {id} in repo: ended"),
        "info  app     The session ends with code 0",
    ] {
        let at = rest.find(part);
        let at = at.unwrap_or_else(|| panic!("{part:?} is not next in {log}"));
        rest = &rest[at + part.len()..];
    }
    assert!(!log.contains("tulips"), "{log}");
}

#[test]
fn questions_print_choices_and_submit_answers_and_refused_answers_report_errors() {
    let sb = sandbox();
    let (out, code) = session(&sb, &["question two; say done"], "\n1\n2\n");
    assert_eq!(code, 0, "{out}");
    for part in [
        "[ask] 1. [Pick] Which one?",
        "  1) Left - l",
        "  2) Right - r",
        "[ask] 2. [Then] And then?",
        "  1) Up",
        "  2) Down",
        "[refused] Enter an answer",
        "[answer] Left; Down",
        r#"answered {"And then?":"Down","Which one?":"Left"}"#,
        "done",
    ] {
        assert!(out.contains(part), "{part:?} in {out}");
    }

    let (out, code) = session(&sb, &["question multi; say done"], "1,2\n");
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(r#"answered {"Which one?":"Left, Right"}"#),
        "{out}"
    );

    let (out, code) = session(&sb, &["bash gh auth token; say done"], "a\ny\n");
    assert_eq!(code, 0, "{out}");
    let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s:?} in {out}"));
    assert!(at("[refused] This always asks: allow it once.") < at("[answer] Once"));
    assert!(
        out.contains("picked allow: The owner allowed it.\ndone"),
        "{out}"
    );
}
