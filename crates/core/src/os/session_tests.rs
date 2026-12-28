use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdout, Command, Stdio};

use super::Session;

fn read_until(reader: &mut BufReader<ChildStdout>, prefix: &str) -> String {
    let mut line = String::new();
    loop {
        line.clear();
        assert!(
            reader.read_line(&mut line).unwrap() > 0,
            "child exited before emitting {prefix}"
        );
        if let Some(rest) = line.trim().strip_prefix(prefix) {
            return rest.to_owned();
        }
    }
}

fn finish(child: Child, mut stdout: BufReader<ChildStdout>) {
    let mut rest = String::new();
    let _ = stdout.read_to_string(&mut rest);
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{rest}{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn session_holds_its_child_and_grandchild_but_not_outside_processes() {
    const ROLE: &str = "DETACHED_WIN_SESSION_HOLDS_ROLE";
    const TEST_NAME: &str =
        "os::session_tests::session_holds_its_child_and_grandchild_but_not_outside_processes";

    let spawn_role = |role: &str| {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST_NAME, "--nocapture"])
            .env(ROLE, role)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        read_until(&mut stdout, "DETACHED_READY");
        (child, stdout)
    };

    if let Ok(role) = std::env::var(ROLE) {
        match role.as_str() {
            "grandchild" => {
                println!("DETACHED_READY");
                io::stdout().flush().unwrap();
                let mut eof = String::new();
                let _ = io::stdin().read_to_string(&mut eof);
            }
            "child" => {
                println!("DETACHED_READY");
                io::stdout().flush().unwrap();
                let mut go = String::new();
                io::stdin().read_line(&mut go).unwrap();
                let (mut grand, grand_out) = spawn_role("grandchild");
                println!("DETACHED_PID={}", grand.id());
                io::stdout().flush().unwrap();
                let mut eof = String::new();
                let _ = io::stdin().read_to_string(&mut eof);
                drop(grand.stdin.take());
                finish(grand, grand_out);
            }
            other => panic!("unexpected role: {other}"),
        }
        return;
    }

    let (mut child, mut child_out) = spawn_role("child");
    let (mut sibling, sibling_out) = spawn_role("grandchild");

    let session = Session::new(child.id());
    assert!(session.holds(child.id()));
    assert!(!session.holds(std::process::id()));
    assert!(!session.holds(sibling.id()));
    assert!(!session.holds(0));

    let mut child_in = child.stdin.take().unwrap();
    writeln!(child_in, "go").unwrap();
    child_in.flush().unwrap();

    let grand_pid: u32 = read_until(&mut child_out, "DETACHED_PID=").parse().unwrap();
    assert!(session.holds(grand_pid));
    assert!(session.has_children());
    assert!(!session.holds(sibling.id()));

    drop(child_in);
    drop(sibling.stdin.take());
    finish(child, child_out);
    finish(sibling, sibling_out);
}

#[test]
fn shell_preserves_multiple_quoted_arguments() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("with space");
    std::fs::create_dir_all(&sub).unwrap();
    let exe = sub.join("c.exe");
    std::fs::copy(std::env::var("COMSPEC").unwrap(), &exe).unwrap();
    let script = format!("\"{}\" /C echo \"ok\"", exe.display());
    let out = super::shell(&script).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "\"ok\"");
}
