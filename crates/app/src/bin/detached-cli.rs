//! The console client of the owner socket for tab commands and host recovery.

#[cfg(unix)]
use std::io::IsTerminal;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use detached_app::remote::{fingerprint_for, pair::Invitation};
use detached_core::error::{Error, Result};
use detached_core::owner::{self, Ask};
#[cfg(unix)]
use detached_core::owner::{
    ControlError, EVENTS_PER_PAGE, EventCursor, EventPage, Recovery, ShellMessage,
};
use detached_core::store::Tiers;
#[cfg(unix)]
use kernel::remote::devices::{Devices, InviteStatus, Reply};
use serde_json::Value;

const USAGE: &str = "usage: detached-cli q <query>
       detached-cli env run <profile> -- <command> [args...]
       detached-cli plugin dev <dir>
       detached-cli --version";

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
        ["host", action @ ("start" | "stop" | "status")] => {
            detached_app::owner::launchd::host(action).map(|message| {
                println!("{message}");
                ExitCode::SUCCESS
            })
        }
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
        ["plugin", "dev", dir] => plugin_dev(dir),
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
fn pair(socket: &Path) -> Result<()> {
    let stdin = std::io::stdin();
    if !stdin.is_terminal() || !std::io::stdout().is_terminal() {
        return Err(Error::Other(
            "Pairing requires an interactive terminal.".into(),
        ));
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
    println!(
        "Device fingerprint: {}",
        fingerprint_for(&knock.endpoint).join(" · ")
    );
    println!("Compare this fingerprint with the one shown on the joining device.");
    println!("Pairing grants full owner access to this host.");
    print!("Approve this device? [y/N]: ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    stdin.read_line(&mut answer)?;
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        request::<Reply>(socket, Recovery::Approve { knock: knock.id })?;
        println!("Paired {:?}.", knock.name);
    } else {
        request::<Reply>(socket, Recovery::Deny { knock: knock.id })?;
        println!("Pairing denied.");
    }
    Ok(())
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
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}
