//! The console client of the owner socket for tab commands and host recovery.

#[cfg(unix)]
use std::io::IsTerminal;
use std::io::Write;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use detached_app::remote::{fingerprint_for, pair::Invitation};
use detached_core::error::{Error, Result};
#[cfg(unix)]
use detached_core::owner::Recovery;
use detached_core::owner::{self, Ask};
#[cfg(unix)]
use detached_core::store::Tiers;
#[cfg(unix)]
use kernel::remote::devices::{Devices, InviteStatus, Reply};
use serde_json::Value;

const USAGE: &str = "usage: detached-cli q <query>
       detached-cli env run <profile> -- <command> [args...]
       detached-cli --version";

#[cfg(unix)]
const RECOVERY_USAGE: &str = "       detached-cli devices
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
        ["env", "run", profile, "--", cmd, rest @ ..] => run(profile, cmd, rest),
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
