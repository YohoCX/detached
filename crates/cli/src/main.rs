//! The console client of the owner socket for tab commands and host recovery.

#[cfg(unix)]
use std::io::IsTerminal;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
#[cfg(unix)]
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::owner::{self, Ask};
#[cfg(unix)]
use detached_core::owner::{
    ControlError, EVENTS_PER_PAGE, EventCursor, EventPage, Recovery, ShellMessage,
};
use detached_core::plugins::check::{self as plugin_check, Template, TestOptions};
#[cfg(unix)]
use detached_core::remote::{Devices, Invitation, InviteStatus, Reply};
use detached_core::state::Cancel;
use detached_core::store::Tiers;
use serde_json::Value;

const USAGE: &str = "usage: detached-cli q <query>
       detached-cli env run <profile> -- <command> [args...]
       detached-cli plugin new <id> --template <mcp|table|hook|skills|tracker|files>
       detached-cli plugin check [dir]
       detached-cli plugin test [dir] [--env K=V]... [--call <tool> <json> | --hook <event> | --tracker-smoke]
       detached-cli plugin dev <dir>
       detached-cli --version";

const PLUGIN_USAGE: &str = "usage: detached-cli plugin new <id> --template <mcp|table|hook|skills|tracker|files>
       detached-cli plugin check [dir]
       detached-cli plugin test [dir] [--env K=V]... [--call <tool> <json> | --hook <event> | --tracker-smoke]
       detached-cli plugin dev <dir>";

#[cfg(unix)]
const RECOVERY_USAGE: &str = "       detached-cli events --follow [--after <epoch:seq>]
       detached-cli msg peers [<from>]
       detached-cli msg <from> <to> [--generation <id>] -- <message>
       detached-cli devices
       detached-cli pair
       detached-cli revoke <device name or endpoint>
       detached-cli remote on";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["--version"] => {
            println!("detached-cli {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        #[cfg(target_os = "linux")]
        ["host-update"] => match detached_core::update::deb::run_as_admin() {
            Err(Error::Cancelled) => return ExitCode::from(2),
            result => result.map(|()| ExitCode::SUCCESS),
        },
        #[cfg(target_os = "macos")]
        ["host", action @ ("start" | "stop" | "status")] => detached_core::launchd::host(action)
            .map(|message| {
                println!("{message}");
                ExitCode::SUCCESS
            }),
        ["q", query @ ..] if !query.is_empty() => ask(Ask::Q(query.join(" "))).map(|v| {
            println!("{v:#}");
            ExitCode::SUCCESS
        }),
        #[cfg(unix)]
        ["events", "--follow"] => return control_exit(follow(None)),
        #[cfg(unix)]
        ["events", "--follow", "--after", cursor] => {
            let parsed = cursor
                .split_once(':')
                .and_then(|(epoch, seq)| {
                    Some(EventCursor {
                        epoch: epoch.into(),
                        seq: seq.parse().ok()?,
                    })
                })
                .filter(|c| !c.epoch.is_empty());
            let Some(cursor) = parsed else {
                eprintln!("detached-cli: a cursor needs an epoch and sequence separated by ':'");
                return ExitCode::from(2);
            };
            return control_exit(follow(Some(cursor)));
        }
        #[cfg(unix)]
        ["msg", "peers"] => {
            return control_exit(control(Ask::Peers { from: None }).and_then(print_json));
        }
        #[cfg(unix)]
        ["msg", "peers", from] => {
            return control_exit(
                control(Ask::Peers {
                    from: Some((*from).into()),
                })
                .and_then(print_json),
            );
        }
        #[cfg(unix)]
        ["msg", from, to, "--", text] => {
            return control_exit(shell_message(from, to, text, None));
        }
        #[cfg(unix)]
        ["msg", from, to, "--generation", generation, "--", text] => {
            return control_exit(shell_message(from, to, text, Some(generation)));
        }
        ["env", "run", profile, "--", cmd, rest @ ..] => run(profile, cmd, rest),
        ["plugin", rest @ ..] => return plugin_cmd(rest),
        #[cfg(unix)]
        ["devices"] => recover(devices),
        #[cfg(unix)]
        ["pair"] => recover(pair),
        #[cfg(unix)]
        ["revoke", device] => recover(|socket| revoke(socket, device)),
        #[cfg(unix)]
        ["remote", "on"] => recover(|socket| {
            request::<Reply>(socket, Recovery::RemoteOn)?;
            println!("Remote access is on.");
            Ok(())
        }),
        _ => {
            eprintln!("{USAGE}");
            #[cfg(target_os = "macos")]
            eprintln!("       detached-cli host start|stop|status");
            #[cfg(unix)]
            eprintln!("{RECOVERY_USAGE}");
            return ExitCode::from(2);
        }
    };
    done.unwrap_or_else(|e| {
        // One write: `eprintln!` writes in pieces, which a run beside it in the tab tears apart.
        _ = std::io::stderr().write_all(format!("detached-cli: {e}\n").as_bytes());
        ExitCode::FAILURE
    })
}

fn ask(ask: Ask) -> Result<Value> {
    let socket =
        std::env::var_os(owner::SOCKET_VAR).ok_or_else(|| Error::Other(owner::REFUSED.into()))?;
    owner::ask(&PathBuf::from(socket), &ask)
}

fn plugin_dev(dir: &str) -> Result<ExitCode> {
    let dir = detached_core::os::canonical(Path::new(dir))?;
    let socket = match std::env::var_os(owner::SOCKET_VAR) {
        Some(path) => PathBuf::from(path),
        None => owner::socket(&Tiers::detect()?.data),
    };
    let value = owner::ask(&socket, &Ask::PluginDev(dir))?;
    let id = value["id"].as_str().unwrap_or_default();
    let name = value["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .unwrap_or(id);
    let path = value["dir"].as_str().unwrap_or_default();
    println!("Linked dev plugin {name} ({id}) from {path}.");
    Ok(ExitCode::SUCCESS)
}

#[cfg(unix)]
fn control(ask: Ask) -> std::result::Result<Value, ControlError> {
    let socket = std::env::var_os(owner::SOCKET_VAR)
        .ok_or_else(|| ControlError::Refused(owner::REFUSED.into()))?;
    owner::control(&PathBuf::from(socket), &ask)
}

#[cfg(unix)]
fn control_exit(result: std::result::Result<(), ControlError>) -> ExitCode {
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    let code = match error {
        ControlError::Unavailable(_) => 69,
        ControlError::Temporary(_) => 75,
        ControlError::Unconfirmed(_) => 74,
        ControlError::Refused(_) => 1,
    };
    _ = std::io::stderr().write_all(format!("detached-cli: {error}\n").as_bytes());
    ExitCode::from(code)
}

#[cfg(unix)]
fn print_json(value: Value) -> std::result::Result<(), ControlError> {
    let result = (|| -> Result<()> {
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        serde_json::to_writer(&mut out, &value)?;
        writeln!(out)?;
        out.flush()?;
        Ok(())
    })();
    result.map_err(|e| ControlError::Refused(e.to_string()))
}

#[cfg(unix)]
fn follow(mut after: Option<EventCursor>) -> std::result::Result<(), ControlError> {
    let mut connected = false;
    let mut lost = 0;
    loop {
        let value = match control(Ask::Events {
            after: after.clone(),
        }) {
            Ok(value) => value,
            Err(ControlError::Unavailable(_) | ControlError::Temporary(_))
                if connected && lost < 5 =>
            {
                lost += 1;
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(error) => return Err(error),
        };
        connected = true;
        lost = 0;
        let page: EventPage = serde_json::from_value(value.clone())
            .map_err(|e| ControlError::Unconfirmed(e.to_string()))?;
        if page.reset || !page.entries.is_empty() {
            print_json(value)?;
        }
        after = Some(page.cursor);
        if page.entries.len() < EVENTS_PER_PAGE {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

#[cfg(unix)]
fn shell_message(
    from: &str,
    to: &str,
    text: &str,
    generation: Option<&str>,
) -> std::result::Result<(), ControlError> {
    let value = control(Ask::Message(ShellMessage {
        from: from.into(),
        to: to.into(),
        text: text.into(),
        generation: generation.map(String::from),
    }))?;
    print_json(value)
}

#[cfg(unix)]
fn recover(run: impl FnOnce(&Path) -> Result<()>) -> Result<ExitCode> {
    run(&owner::socket(&Tiers::detect()?.data))?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(unix)]
fn request<T: serde::de::DeserializeOwned>(socket: &Path, request: Recovery) -> Result<T> {
    Ok(serde_json::from_value(owner::ask(
        socket,
        &Ask::Recovery(request),
    )?)?)
}

#[cfg(unix)]
fn roster(socket: &Path) -> Result<Devices> {
    match request(socket, Recovery::Devices)? {
        Reply::List(devices) => Ok(devices),
        _ => Err(Error::Other("Expected a device list.".into())),
    }
}

#[cfg(unix)]
fn devices(socket: &Path) -> Result<()> {
    let roster = roster(socket)?;
    println!(
        "Remote access is {}.",
        if roster.enabled { "on" } else { "off" }
    );
    if roster.paired.is_empty() {
        println!("No paired devices.");
    } else {
        println!("NAME\tENDPOINT");
        for (endpoint, name) in roster.paired {
            println!("{name:?}\t{endpoint:?}");
        }
    }
    Ok(())
}

#[cfg(unix)]
fn revoke(socket: &Path, device: &str) -> Result<()> {
    let roster = roster(socket)?;
    let (endpoint, name) = if let Some(entry) = roster.paired.get_key_value(device) {
        entry
    } else {
        let mut matches = roster.paired.iter().filter(|(_, name)| *name == device);
        let entry = matches
            .next()
            .ok_or_else(|| Error::Other(format!("No paired device matches {device:?}.")))?;
        if matches.next().is_some() {
            return Err(Error::Other(format!(
                "Several devices are named {device:?}. Use the endpoint from detached-cli devices."
            )));
        }
        entry
    };
    request::<Reply>(
        socket,
        Recovery::Revoke {
            endpoint: endpoint.clone(),
        },
    )?;
    println!("Revoked {name:?}.");
    Ok(())
}

#[cfg(unix)]
fn yes(question: &str) -> Result<bool> {
    print!("{question}");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    Ok(matches!(answer.as_str(), "y" | "yes"))
}

#[cfg(unix)]
fn pair(socket: &Path) -> Result<()> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !std::io::stdout().is_terminal() {
        return Err(Error::Other(
            "Pairing requires an interactive terminal.".into(),
        ));
    }
    if !roster(socket)?.enabled {
        println!("Other computers cannot connect to this one now.");
        if !yes("Let them in? [y/N]: ")? {
            return Ok(());
        }
        request::<Reply>(socket, Recovery::RemoteOn)?;
    }
    let encoded: String = request(socket, Recovery::Invite)?;
    let invite = Invitation::decode(&encoded)?;
    println!("Invitation: {encoded}");
    println!("Host fingerprint: {}", invite.fingerprint().join(" · "));
    println!("Waiting for a device to knock (Ctrl+C to stop waiting).");
    let knock = loop {
        match request(
            socket,
            Recovery::Pending {
                code: invite.code.clone(),
            },
        )? {
            InviteStatus::Waiting => std::thread::sleep(Duration::from_millis(250)),
            InviteStatus::Pending(knock) => break knock,
            InviteStatus::Repaired(name) => {
                println!("{} was already paired; reconnected", name.escape_debug());
                return Ok(());
            }
            InviteStatus::Refused(reason) => return Err(Error::Other(reason)),
        }
    };
    println!("Device: {:?}\nEndpoint: {:?}", knock.name, knock.endpoint);
    println!("Words: {}", knock.words().join(" · "));
    println!("It gets what you have here: repositories, missions, terminals and settings.");
    if !yes("Does it show the same words? [y/N]: ")? {
        request::<Reply>(socket, Recovery::Deny { knock: knock.id })?;
        println!("Nothing was connected.");
        return Ok(());
    }
    request::<Reply>(
        socket,
        Recovery::Approve {
            knock: knock.id.clone(),
        },
    )?;
    let mut told = false;
    loop {
        let roster = roster(socket)?;
        if roster.paired.contains_key(&knock.endpoint) {
            println!("Paired {:?}.", knock.name);
            return Ok(());
        }
        if !roster.pending.iter().any(|k| k.id == knock.id) {
            return Err(Error::Other(
                "Its words differ, or it went away. Nothing was connected.".into(),
            ));
        }
        if !std::mem::replace(&mut told, true) {
            println!("Now say the same on {:?}.", knock.name);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// Runs `cmd` with the profile's variables added to this environment.
fn run(profile: &str, cmd: &str, args: &[&str]) -> Result<ExitCode> {
    let Value::Object(vars) = ask(Ask::Env(profile.into()))? else {
        return Err(Error::Other("The env profile is not a map.".into()));
    };
    let vars = vars.into_iter().map(|(k, v)| match v {
        Value::String(s) => (k, s),
        v => (k, v.to_string()),
    });
    let status = Command::new(cmd).args(args).envs(vars).status()?;
    Ok(ExitCode::from(last_byte(status.code().unwrap_or(1))))
}

#[test]
fn a_failure_never_ends_well() {
    assert_eq!(
        [0, 3, 256, 0xC000_0100_u32 as i32].map(last_byte),
        [0, 3, 1, 1]
    );
}

/// A failure whose code ends in a zero byte, as Windows has them, stays a failure.
fn last_byte(code: i32) -> u8 {
    match code as u8 {
        0 if code != 0 => 1,
        byte => byte,
    }
}

fn plugin_cmd(args: &[&str]) -> ExitCode {
    match args {
        ["--help"] | ["-h"] | ["new" | "check" | "test" | "dev", "--help" | "-h"] => {
            println!("{PLUGIN_USAGE}");
            ExitCode::SUCCESS
        }
        ["new", rest @ ..] => plugin_new(rest),
        ["check"] => plugin_check_cmd(Path::new(".")),
        ["check", dir] if !dir.starts_with('-') => plugin_check_cmd(Path::new(dir)),
        ["test", rest @ ..] => plugin_test(rest),
        ["dev", dir] if !dir.starts_with('-') => plugin_dev(dir).unwrap_or_else(|e| {
            _ = std::io::stderr().write_all(format!("detached-cli: {e}\n").as_bytes());
            ExitCode::FAILURE
        }),
        _ => {
            eprintln!("{PLUGIN_USAGE}");
            ExitCode::from(2)
        }
    }
}

fn plugin_new(args: &[&str]) -> ExitCode {
    let mut id: Option<&str> = None;
    let mut template: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--template" => {
                let Some(val) = args.get(i + 1) else {
                    eprintln!("detached-cli: --template requires a value");
                    return ExitCode::from(2);
                };
                template = Some(val);
                i += 2;
            }
            arg if arg.starts_with("--template=") => {
                template = Some(&arg["--template=".len()..]);
                i += 1;
            }
            arg if arg.starts_with('-') => {
                eprintln!("detached-cli: unknown option {arg}");
                return ExitCode::from(2);
            }
            arg if id.is_none() => {
                id = Some(arg);
                i += 1;
            }
            arg => {
                eprintln!("detached-cli: unexpected argument {arg}");
                return ExitCode::from(2);
            }
        }
    }
    let (Some(id), Some(tpl)) = (id, template) else {
        eprintln!(
            "usage: detached-cli plugin new <id> --template <mcp|table|hook|skills|tracker|files>"
        );
        return ExitCode::from(2);
    };
    let result = (|| -> Result<PathBuf> {
        let tpl = Template::parse(tpl)?;
        let cwd = std::env::current_dir()?;
        plugin_check::scaffold(&cwd, id, tpl)
    })();
    match result {
        Ok(dir) => {
            println!("Created {}", dir.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("detached-cli: {e}");
            ExitCode::FAILURE
        }
    }
}

fn plugin_check_cmd(dir: &Path) -> ExitCode {
    let problems = plugin_check::check(dir);
    if problems.is_empty() {
        println!("ok: {}", dir.display());
        return ExitCode::SUCCESS;
    }
    for p in &problems {
        eprintln!("{}: {}", p.key, p.message);
    }
    ExitCode::FAILURE
}

fn plugin_test(args: &[&str]) -> ExitCode {
    let (dir, opts) = match parse_plugin_test_args(args) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("detached-cli: {msg}");
            return ExitCode::from(2);
        }
    };
    let report = match plugin_check::test_plugin(Path::new(dir), &opts, &Cancel::default()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("detached-cli: {e}");
            return ExitCode::FAILURE;
        }
    };
    print_plugin_test_report(&report)
}

fn parse_plugin_test_args<'a>(
    args: &[&'a str],
) -> std::result::Result<(&'a str, TestOptions), String> {
    let mut dir: Option<&'a str> = None;
    let mut opts = TestOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--env" => {
                let pair = args.get(i + 1).ok_or("--env requires K=V")?;
                let (k, v) = pair.split_once('=').ok_or("--env must be K=V")?;
                opts.env.push((k.into(), v.into()));
                i += 2;
            }
            arg if arg.starts_with("--env=") => {
                let pair = &arg["--env=".len()..];
                let (k, v) = pair.split_once('=').ok_or("--env must be K=V")?;
                opts.env.push((k.into(), v.into()));
                i += 1;
            }
            "--call" => {
                let (Some(tool), Some(raw_json)) = (args.get(i + 1), args.get(i + 2)) else {
                    return Err("--call requires <tool> '<json>'".into());
                };
                let parsed: Value = serde_json::from_str(raw_json)
                    .map_err(|e| format!("invalid JSON for --call: {e}"))?;
                opts.call = Some(((*tool).into(), parsed));
                i += 3;
            }
            "--hook" => {
                let event = args.get(i + 1).ok_or("--hook requires <event>")?;
                opts.hook = Some((*event).into());
                i += 2;
            }
            arg if arg.starts_with("--hook=") => {
                opts.hook = Some(arg["--hook=".len()..].into());
                i += 1;
            }
            "--tracker-smoke" => {
                opts.tracker_smoke = true;
                i += 1;
            }
            arg if arg.starts_with('-') => return Err(format!("unknown option {arg}")),
            arg if dir.is_none() => {
                dir = Some(arg);
                i += 1;
            }
            arg => return Err(format!("unexpected argument {arg}")),
        }
    }
    let modes = usize::from(opts.call.is_some())
        + usize::from(opts.hook.is_some())
        + usize::from(opts.tracker_smoke);
    if modes > 1 {
        return Err("--call, --hook, and --tracker-smoke cannot be used together".into());
    }
    Ok((dir.unwrap_or("."), opts))
}

fn print_plugin_test_report(report: &plugin_check::TestReport) -> ExitCode {
    if let Some(hook) = &report.hook {
        return print_hook_report(hook, report.total_latency);
    }
    if let Some(tracker) = &report.tracker {
        return print_tracker_report(tracker, report);
    }
    if let Some(files) = &report.files
        && report.protocol_version.is_none()
    {
        print_files_report(files);
        println!("total: {} ms", report.total_latency.as_millis());
        if !report.stderr.trim().is_empty() {
            println!("stderr:\n{}", report.stderr.trim_end());
        }
        return ExitCode::SUCCESS;
    }
    let mut exit = ExitCode::SUCCESS;
    let server = match (&report.server_name, &report.server_version) {
        (Some(n), Some(v)) => format!("{n} {v}, "),
        (Some(n), None) => format!("{n}, "),
        _ => String::new(),
    };
    println!(
        "initialize: ok ({server}{} ms)",
        report.init_latency.as_millis()
    );
    if let Some(call) = &report.call {
        let status = if call.is_error {
            exit = ExitCode::FAILURE;
            "error"
        } else {
            "ok"
        };
        println!(
            "tools/call {}: {status} ({} ms)",
            call.tool,
            report.op_latency.as_millis()
        );
        if let Ok(pretty) = serde_json::to_string_pretty(&call.result) {
            println!("{pretty}");
        }
    } else {
        println!(
            "tools/list: {} tools ({} ms)",
            report.tools.len(),
            report.op_latency.as_millis()
        );
        for tool in &report.tools {
            let mode = if tool.always_confirm {
                "always-confirm"
            } else if tool.read_only {
                "read-only"
            } else {
                "confirm"
            };
            if tool.description.is_empty() {
                println!("  {}__{} [{mode}]", report.prefix, tool.name);
            } else {
                println!(
                    "  {}__{} [{mode}] - {}",
                    report.prefix, tool.name, tool.description
                );
            }
        }
    }
    if let Some(files) = &report.files {
        print_files_report(files);
    }
    println!("total: {} ms", report.total_latency.as_millis());
    if !report.stderr.trim().is_empty() {
        println!("stderr:\n{}", report.stderr.trim_end());
    }
    exit
}

fn print_files_report(files: &plugin_check::FilesTestReport) {
    println!(
        "files: {} example(s) across {} handler(s)",
        files.cases.len(),
        files.handlers
    );
    for case in &files.cases {
        println!(
            "  {}: read ok ({} mark(s), {} color(s), {} problem(s), {} completion(s), {} ms)",
            case.path,
            case.marks,
            case.colors,
            case.problems,
            case.completions,
            case.latency.as_millis()
        );
        if let Some(run) = &case.ran {
            let state = match run.state {
                detached_core::plugins::files::RunState::Good => "good",
                detached_core::plugins::files::RunState::Warns => "warns",
                detached_core::plugins::files::RunState::Bad => "bad",
            };
            println!(
                "    run {:?}: {state} ({}, {} part(s))",
                run.mark, run.title, run.parts
            );
        }
    }
}

fn print_hook_report(
    hook: &plugin_check::HookTestReport,
    total_latency: std::time::Duration,
) -> ExitCode {
    let mut exit = ExitCode::SUCCESS;
    println!("hook {}: {} run(s)", hook.event, hook.runs.len());
    for run in &hook.runs {
        let status = match run.code {
            Some(0) => "ok".to_string(),
            Some(code) => {
                exit = ExitCode::FAILURE;
                format!("exit {code}")
            }
            None => {
                exit = ExitCode::FAILURE;
                "stopped".to_string()
            }
        };
        println!("  {}: {status} ({} ms)", run.id, run.latency.as_millis());
        if let Some(notice) = &run.notice {
            println!("    notice: {}", notice.title);
        }
        if let Some(inbox) = &run.inbox {
            println!("    inbox [{}]: {}", inbox.session, inbox.text);
        }
        if run.notice.is_none() && run.inbox.is_none() && !run.stdout.trim().is_empty() {
            println!("    stdout: {}", run.stdout.trim_end());
        }
        if !run.stderr.trim().is_empty() {
            println!("    stderr:\n{}", run.stderr.trim_end());
        }
    }
    println!("total: {} ms", total_latency.as_millis());
    exit
}

fn print_tracker_report(
    tracker: &plugin_check::TrackerSmokeReport,
    report: &plugin_check::TestReport,
) -> ExitCode {
    println!(
        "tracker/verify: ok ({}, {} ms)",
        tracker.user,
        report.init_latency.as_millis()
    );
    println!(
        "tracker/projects: {} · tracker/search: {} · tracker/boards: {} ({} ms)",
        tracker.projects,
        tracker.issues,
        tracker.boards,
        report.op_latency.as_millis()
    );
    if let Some(key) = &tracker.sample_issue {
        println!("tracker/issue {key}: ok");
    }
    println!("total: {} ms", report.total_latency.as_millis());
    if !report.stderr.trim().is_empty() {
        println!("stderr:\n{}", report.stderr.trim_end());
    }
    ExitCode::SUCCESS
}
