//! Listening TCP sockets on this machine.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{LazyLock, Mutex};

use crate::error::Result;

static OWN_PORTS: LazyLock<Mutex<HashMap<u16, usize>>> = LazyLock::new(Default::default);

/// Marks a local TCP port as owned by Detached itself until dropped.
pub struct OwnPort(u16);

impl Drop for OwnPort {
    fn drop(&mut self) {
        let mut ports = OWN_PORTS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(count) = ports.get_mut(&self.0) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                ports.remove(&self.0);
            }
        }
    }
}

pub fn register_own(port: u16) -> OwnPort {
    *OWN_PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(port)
        .or_insert(0) += 1;
    OwnPort(port)
}

pub fn is_own(port: u16) -> bool {
    OWN_PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&port)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub port: u16,
    pub addr: IpAddr,
    pub pid: Option<u32>,
    pub command: Option<String>,
}

/// Listening TCP sockets on Linux (`/proc`) and macOS (`lsof`); blocking.
pub fn listening() -> Result<Vec<Listener>> {
    #[cfg(target_os = "linux")]
    return linux::listening();
    #[cfg(target_os = "macos")]
    return mac::listening();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Ok(Vec::new())
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn finish(mut listeners: Vec<Listener>) -> Vec<Listener> {
    listeners.sort_by_key(|l| (l.port, l.addr, l.pid));
    listeners.dedup_by_key(|l| (l.port, l.addr, l.pid));
    listeners
}

#[cfg(any(target_os = "linux", test))]
mod linux {
    #[cfg(target_os = "linux")]
    use std::collections::{HashMap, HashSet};
    #[cfg(target_os = "linux")]
    use std::io::ErrorKind;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    #[cfg(target_os = "linux")]
    use super::{Listener, finish};
    #[cfg(target_os = "linux")]
    use crate::error::Result;

    #[cfg(target_os = "linux")]
    pub(super) fn listening() -> Result<Vec<Listener>> {
        let mut sockets = parse_proc_net(&std::fs::read_to_string("/proc/net/tcp")?, false);
        match std::fs::read_to_string("/proc/net/tcp6") {
            Ok(text) => sockets.extend(parse_proc_net(&text, true)),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let wanted: HashSet<u64> = sockets
            .iter()
            .filter_map(|(_, _, inode)| (*inode > 0).then_some(*inode))
            .collect();
        let pids = if wanted.is_empty() {
            HashMap::new()
        } else {
            inode_pids(&wanted)
        };
        let mut comms: HashMap<u32, Option<String>> = HashMap::new();
        let listeners = sockets
            .into_iter()
            .map(|(addr, port, inode)| {
                let pid = (inode > 0).then(|| pids.get(&inode).copied()).flatten();
                let command =
                    pid.and_then(|pid| comms.entry(pid).or_insert_with(|| read_comm(pid)).clone());
                Listener {
                    port,
                    addr,
                    pid,
                    command,
                }
            })
            .collect();
        Ok(finish(listeners))
    }

    pub(super) fn parse_proc_net(text: &str, v6: bool) -> Vec<(IpAddr, u16, u64)> {
        text.lines()
            .skip(1)
            .filter_map(|line| {
                let mut cols = line.split_ascii_whitespace();
                let local = cols.nth(1)?;
                let state = cols.nth(1)?;
                if state != "0A" {
                    return None;
                }
                let inode = cols.nth(5)?.parse::<u64>().ok()?;
                let (addr, port) = parse_proc_addr(local, v6)?;
                Some((addr, port, inode))
            })
            .collect()
    }

    fn parse_proc_addr(local: &str, v6: bool) -> Option<(IpAddr, u16)> {
        let (ip, port) = local.split_once(':')?;
        let port = u16::from_str_radix(port, 16).ok()?;
        let addr = if v6 {
            let (chunks, rem) = ip.as_bytes().as_chunks::<8>();
            if !rem.is_empty() || chunks.len() != 4 {
                return None;
            }
            let mut bytes = [0u8; 16];
            for (i, chunk) in chunks.iter().enumerate() {
                let word = u32::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
                bytes[i * 4..(i + 1) * 4].copy_from_slice(&word.to_ne_bytes());
            }
            IpAddr::V6(Ipv6Addr::from(bytes))
        } else {
            if ip.len() != 8 {
                return None;
            }
            let word = u32::from_str_radix(ip, 16).ok()?;
            IpAddr::V4(Ipv4Addr::from(word.to_ne_bytes()))
        };
        Some((addr, port))
    }

    #[cfg(target_os = "linux")]
    fn inode_pids(wanted: &HashSet<u64>) -> HashMap<u64, u32> {
        let mut map: HashMap<u64, u32> = HashMap::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return map;
        };
        for entry in entries.flatten() {
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|s| s.parse::<u32>().ok())
            else {
                continue;
            };
            let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
                continue;
            };
            for fd in fds.flatten() {
                let Ok(target) = std::fs::read_link(fd.path()) else {
                    continue;
                };
                let Some(inode) = target
                    .to_str()
                    .and_then(|s| s.strip_prefix("socket:["))
                    .and_then(|s| s.strip_suffix(']'))
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    continue;
                };
                if wanted.contains(&inode) {
                    map.entry(inode)
                        .and_modify(|p| *p = (*p).min(pid))
                        .or_insert(pid);
                }
            }
        }
        map
    }

    #[cfg(target_os = "linux")]
    fn read_comm(pid: u32) -> Option<String> {
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        let comm = comm.trim_end_matches(['\r', '\n']);
        (!comm.is_empty()).then(|| comm.to_owned())
    }
}

#[cfg(any(target_os = "macos", test))]
mod mac {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::{Listener, finish};

    #[cfg(target_os = "macos")]
    pub(super) fn listening() -> crate::error::Result<Vec<Listener>> {
        let mut cmd = std::process::Command::new("/usr/sbin/lsof");
        crate::os::group(&mut cmd)
            .args(["-nP", "-iTCP", "-sTCP:LISTEN", "-FpcnT"])
            .stdin(std::process::Stdio::null());
        let output = crate::proc::probe_output(&mut cmd, std::time::Duration::from_secs(5))?;
        if !output.status.success() {
            // lsof exits 1 with no output when no listening sockets match.
            if output.stdout.is_empty() && output.stderr.is_empty() {
                return Ok(Vec::new());
            }
            return Err(crate::error::Error::Other(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(parse_lsof(&String::from_utf8_lossy(&output.stdout)))
    }

    pub(super) fn parse_lsof(text: &str) -> Vec<Listener> {
        let mut out = Vec::new();
        let (mut pid, mut command, mut pending) = (None, None, None);
        for line in text.lines() {
            let Some((tag, rest)) = line.split_at_checked(1) else {
                continue;
            };
            match tag {
                "p" => {
                    pid = rest.parse::<u32>().ok();
                    command = None;
                    pending = None;
                }
                "c" => command = (!rest.is_empty()).then(|| rest.to_owned()),
                "f" => pending = None,
                "n" => pending = parse_lsof_addr(rest),
                "T" if rest == "ST=LISTEN" => {
                    if let Some((addr, port)) = pending.take() {
                        out.push(Listener {
                            port,
                            addr,
                            pid,
                            command: command.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        finish(out)
    }

    fn parse_lsof_addr(s: &str) -> Option<(IpAddr, u16)> {
        let (host, port) = s.rsplit_once(':')?;
        let port = port.parse::<u16>().ok()?;
        let addr = if host == "*" {
            IpAddr::V4(Ipv4Addr::UNSPECIFIED)
        } else if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
            let v6 = v6.split('%').next().unwrap_or(v6);
            IpAddr::V6(v6.parse::<Ipv6Addr>().ok()?)
        } else {
            IpAddr::V4(host.parse::<Ipv4Addr>().ok()?)
        };
        Some((addr, port))
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::*;

    #[test]
    fn parses_linux_proc_net_listen_entries() {
        let v4_lo = format!("{:08X}", u32::from_ne_bytes([127, 0, 0, 1]));
        let v4_lan = format!("{:08X}", u32::from_ne_bytes([192, 168, 1, 5]));
        let tcp = format!(
            "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
               0: {v4_lo}:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0\n\
               1: {v4_lan}:0050 00000000:0000 01 00000000:00000000 00:00000000 00000000  1000        0 9999 1 0\n"
        );
        assert_eq!(
            linux::parse_proc_net(&tcp, false),
            vec![(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080, 4242)]
        );

        let v6_lo = format!(
            "{:08X}{:08X}{:08X}{:08X}",
            u32::from_ne_bytes([0, 0, 0, 0]),
            u32::from_ne_bytes([0, 0, 0, 0]),
            u32::from_ne_bytes([0, 0, 0, 0]),
            u32::from_ne_bytes([0, 0, 0, 1]),
        );
        let tcp6 = format!(
            "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
               0: {v6_lo}:1435 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 7777 1 0\n"
        );
        assert_eq!(
            linux::parse_proc_net(&tcp6, true),
            vec![(IpAddr::V6(Ipv6Addr::LOCALHOST), 5173, 7777)]
        );
    }

    #[test]
    fn parses_macos_lsof_listen_output() {
        let output = "\
p123
cnode
f20
n127.0.0.1:5173
TST=LISTEN
TQR=0
f21
n[::1]:5173
TST=LISTEN
f22
n127.0.0.1:5173->127.0.0.1:54321
TST=ESTABLISHED
p456
cpostgres
f7
n*:5432
TST=LISTEN
f8
n[fe80::1%en0]:5432
TST=LISTEN
";
        assert_eq!(
            mac::parse_lsof(output),
            vec![
                Listener {
                    port: 5173,
                    addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    pid: Some(123),
                    command: Some("node".into()),
                },
                Listener {
                    port: 5173,
                    addr: IpAddr::V6(Ipv6Addr::LOCALHOST),
                    pid: Some(123),
                    command: Some("node".into()),
                },
                Listener {
                    port: 5432,
                    addr: IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                    pid: Some(456),
                    command: Some("postgres".into()),
                },
                Listener {
                    port: 5432,
                    addr: IpAddr::V6("fe80::1".parse().unwrap()),
                    pid: Some(456),
                    command: Some("postgres".into()),
                },
            ]
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn lists_a_bound_tcp_listener_with_this_pid() {
        use std::net::TcpListener;

        let sock = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = sock.local_addr().unwrap().port();
        let found = listening()
            .unwrap()
            .into_iter()
            .find(|l| l.port == port && l.addr == IpAddr::V4(Ipv4Addr::LOCALHOST));
        let found = found.expect("bound listener listed");
        assert_eq!(found.pid, Some(std::process::id()));
        assert!(found.command.as_deref().is_some_and(|c| !c.is_empty()));
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn fake_pg_listen_prints_its_port_and_echoes() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::{Shutdown, TcpStream};
        use std::process::{Child, Command, Stdio};

        struct Kill(Child);
        impl Drop for Kill {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        let mut child = Kill(
            Command::new(crate::testutil::fake_pg())
                .arg("listen")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut line = String::new();
        BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port: u16 = line
            .trim()
            .strip_prefix("listening ")
            .unwrap()
            .parse()
            .unwrap();

        let found = listening()
            .unwrap()
            .into_iter()
            .find(|l| l.port == port && l.pid == Some(child.0.id()));
        assert!(found.is_some(), "fake_pg listener on :{port} not listed");

        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(b"ping").unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "ping");
    }
}
