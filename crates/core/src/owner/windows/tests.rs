use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW,
    ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
    SE_KERNEL_OBJECT,
};
use windows_sys::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};

use super::super::{
    Ask, Bound, DisplayEnv, Handler, REFUSED, Tabs, ask, bind, install_path, install_target,
    is_in_use, open, show, socket,
};
use super::{add_to_reg_path, check, current_user_sid, listen, wide, win};
use crate::env::Env;
use crate::os;

unsafe fn wide_to_string(ptr: *const u16) -> String {
    // SAFETY: caller passes a NUL-terminated UTF-16 string from Win32.
    unsafe {
        let n = (0..).take_while(|&i| *ptr.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, n))
    }
}

fn dacl_sddl(sd: PSECURITY_DESCRIPTOR) -> String {
    let mut ptr = null_mut();
    check(unsafe {
        ConvertSecurityDescriptorToStringSecurityDescriptorW(
            sd,
            SDDL_REVISION_1,
            DACL_SECURITY_INFORMATION,
            &mut ptr,
            null_mut(),
        )
    })
    .unwrap();
    let sddl = unsafe { wide_to_string(ptr) };
    unsafe { LocalFree(ptr.cast()) };
    sddl
}

fn roundtrip_sddl(sddl: &str) -> String {
    let wide_sddl = wide(sddl.as_ref());
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide_sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    })
    .unwrap();
    let out = dacl_sddl(sd);
    unsafe { LocalFree(sd) };
    out
}

fn rebind_pipe(path: &Path) -> Bound {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match bind(path) {
            Err(e) if is_in_use(&e) && Instant::now() < deadline => std::thread::yield_now(),
            bound => return bound.unwrap(),
        }
    }
}

struct ThrowawayKey(Vec<u16>);

impl Drop for ThrowawayKey {
    fn drop(&mut self) {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, self.0.as_ptr()) };
    }
}

fn set_reg_value(subkey: &str, value: &str, text: &str, kind: u32) {
    let (subkey, name, data) = (
        wide(subkey.as_ref()),
        wide(value.as_ref()),
        wide(text.as_ref()),
    );
    let mut key = null_mut();
    win(unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            null(),
            0,
            KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        )
    })
    .unwrap();
    let res = win(unsafe {
        RegSetValueExW(
            key,
            name.as_ptr(),
            0,
            kind,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    });
    unsafe { RegCloseKey(key) };
    res.unwrap();
}

fn read_reg_value(subkey: &str, value: &str) -> Option<(String, u32)> {
    let (subkey, name) = (wide(subkey.as_ref()), wide(value.as_ref()));
    let mut key = null_mut();
    match unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_QUERY_VALUE,
            &mut key,
        )
    } {
        ERROR_FILE_NOT_FOUND => return None,
        r => win(r).unwrap(),
    }
    let result = (|| -> Option<(String, u32)> {
        let (mut kind, mut len) = (0, 0);
        match unsafe {
            RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, null_mut(), &mut len)
        } {
            ERROR_FILE_NOT_FOUND => return None,
            r => win(r).unwrap(),
        }
        let mut buf = vec![0u16; len as usize / 2 + 1];
        win(unsafe {
            RegQueryValueExW(
                key,
                name.as_ptr(),
                null(),
                &mut kind,
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        })
        .unwrap();
        buf.truncate(len as usize / 2);
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some((String::from_utf16_lossy(&buf[..n]), kind))
    })();
    unsafe { RegCloseKey(key) };
    result
}

#[test]
fn pipe_dacl_grants_the_current_user_alone() {
    let sid = current_user_sid().unwrap();
    assert!(sid.starts_with("S-1-"), "{sid}");

    let expected = roundtrip_sddl(&format!("D:P(A;;GA;;;{sid})"));
    let trustee = expected
        .strip_prefix("D:P(A;;GA;;;")
        .and_then(|rest| rest.strip_suffix(')'))
        .unwrap_or_else(|| panic!("unexpected canonical SDDL for {sid}: {expected}"));

    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let listener = listen(&path).unwrap();

    assert_eq!(dacl_sddl(listener.sd), expected);

    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    win(unsafe {
        GetSecurityInfo(
            listener.pipe,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            &mut sd,
        )
    })
    .unwrap();
    let actual = dacl_sddl(sd);
    unsafe { LocalFree(sd) };

    assert_eq!(actual.matches('(').count(), 1, "extra ACEs: {actual}");
    assert_eq!(actual.matches(')').count(), 1, "extra ACEs: {actual}");
    let after_prefix = ["D:P(A;;", "D:PAI(A;;", "D:(A;;"]
        .into_iter()
        .find_map(|prefix| actual.strip_prefix(prefix))
        .unwrap_or_else(|| panic!("unexpected DACL: {actual}"));
    let body = after_prefix
        .strip_suffix(&format!(";;;{trustee})"))
        .unwrap_or_else(|| panic!("DACL {actual} did not match owner {trustee}"));
    assert!(
        matches!(body, "FA" | "GA" | "0x1f01ff"),
        "unexpected rights {body} in {actual}"
    );

    let err = listen(&path).err().expect("second pipe instance must fail");
    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{err}");
    assert!(is_in_use(&err.into()));
}

#[test]
fn second_instance_hands_off_show_and_open_and_reclaims_after_drop() {
    const CHILD_DATA: &str = "DETACHED_WIN_HANDOFF_DATA";
    const TEST_NAME: &str =
        "owner::windows::tests::second_instance_hands_off_show_and_open_and_reclaims_after_drop";

    let expected_env = DisplayEnv {
        activation_token: Some("win-handoff".into()),
        session_id: Some(3),
        ..DisplayEnv::default()
    };
    if let Ok(data) = std::env::var(CHILD_DATA) {
        let data = PathBuf::from(data);
        let err = bind(&socket(&data)).err().expect("pipe must be in use");
        assert!(is_in_use(&err), "{err}");
        show(&data, expected_env).unwrap();
        open(&data, vec![data.join("notes.md")]).unwrap();
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let path = socket(data);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let capture = seen.clone();
    let server = bind(&path)
        .unwrap()
        .serve(
            Arc::default(),
            Box::new(move |tab, ask| {
                capture.lock().unwrap().push((tab, ask));
                Ok(Value::Null)
            }),
        )
        .unwrap();

    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME])
        .env(CHILD_DATA, data)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let got = std::mem::take(&mut *seen.lock().unwrap());
    assert_eq!(
        got,
        vec![
            (None, Ask::Show(expected_env)),
            (None, Ask::Open(vec![data.join("notes.md")])),
        ]
    );

    drop(server);
    let _reclaimed = rebind_pipe(&path);
}

#[test]
fn pipe_accepts_a_job_child_and_grandchild_and_refuses_a_sibling() {
    const ROLE: &str = "DETACHED_WIN_JOB_PIPE_ROLE";
    const PIPE: &str = "DETACHED_WIN_JOB_PIPE_PATH";
    const TEST_NAME: &str =
        "owner::windows::tests::pipe_accepts_a_job_child_and_grandchild_and_refuses_a_sibling";

    if let Ok(role) = std::env::var(ROLE) {
        let path = PathBuf::from(std::env::var_os(PIPE).unwrap());
        match role.as_str() {
            "child" => {
                println!("DETACHED_READY");
                io::stdout().flush().unwrap();
                let mut go = String::new();
                io::stdin().read_line(&mut go).unwrap();
                let reply = ask(&path, &Ask::Q("child".into())).unwrap();
                assert_eq!(reply["tab"], 42);
                let out = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", TEST_NAME, "--nocapture"])
                    .env(ROLE, "grandchild")
                    .env(PIPE, &path)
                    .output()
                    .unwrap();
                assert!(
                    out.status.success(),
                    "{}{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                println!("DETACHED_ADMITTED");
                io::stdout().flush().unwrap();
                go.clear();
                io::stdin().read_line(&mut go).unwrap();
                let err = ask(&path, &Ask::Q("after-drop".into()))
                    .unwrap_err()
                    .to_string();
                assert_eq!(err, REFUSED);
            }
            "grandchild" => {
                let reply = ask(&path, &Ask::Q("grandchild".into())).unwrap();
                assert_eq!(reply["tab"], 42);
            }
            "sibling" => {
                let err = ask(&path, &Ask::Q("outside".into()))
                    .unwrap_err()
                    .to_string();
                assert_eq!(err, REFUSED);
                let opened = ask(&path, &Ask::Open(vec![PathBuf::from("a.rs")])).unwrap();
                assert_eq!(opened["tab"], Value::Null);
            }
            other => panic!("unexpected role: {other}"),
        }
        return;
    }

    let dir = tempfile::tempdir().unwrap();
    let path = socket(dir.path());
    let tabs = Arc::new(Tabs::default());
    let handle: Handler = Box::new(|tab, ask| Ok(serde_json::json!({ "tab": tab, "ask": ask })));
    let _server = bind(&path).unwrap().serve(tabs.clone(), handle).unwrap();

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env(ROLE, "child")
        .env(PIPE, &path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut read_marker = |marker: &str| {
        let mut line = String::new();
        loop {
            line.clear();
            assert!(
                stdout.read_line(&mut line).unwrap() > 0,
                "child exited before {marker}"
            );
            if line.trim() == marker {
                break;
            }
        }
    };
    read_marker("DETACHED_READY");

    let session = Arc::new(os::Session::new(child.id()));
    tabs.add(42, &session);

    let sibling = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env(ROLE, "sibling")
        .env(PIPE, &path)
        .output()
        .unwrap();
    assert!(
        sibling.status.success(),
        "{}{}",
        String::from_utf8_lossy(&sibling.stdout),
        String::from_utf8_lossy(&sibling.stderr)
    );

    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "go").unwrap();
    stdin.flush().unwrap();
    read_marker("DETACHED_ADMITTED");

    drop(session);
    writeln!(stdin, "after-drop").unwrap();
    drop(stdin);

    let mut rest = String::new();
    let _ = stdout.read_to_string(&mut rest);

    let child_out = child.wait_with_output().unwrap();
    assert!(
        child_out.status.success(),
        "{rest}{}",
        String::from_utf8_lossy(&child_out.stderr)
    );
}

#[test]
fn add_to_reg_path_writes_deduplicates_and_preserves_expand_sz_on_a_throwaway_key() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let subkey = format!(r"Software\DetachedTestPath-{}-{nonce}", std::process::id());
    let _cleanup = ThrowawayKey(wide(subkey.as_ref()));
    let dir = r"C:\Program Files\Detached";

    assert!(add_to_reg_path(&subkey, "Path", dir).unwrap());
    assert_eq!(
        read_reg_value(&subkey, "Path"),
        Some((dir.into(), REG_EXPAND_SZ))
    );
    assert!(!add_to_reg_path(&subkey, "Path", dir).unwrap());
    assert!(!add_to_reg_path(&subkey, "Path", r"c:\program files\detached\").unwrap());

    let unexpanded = r"%USERPROFILE%\AppData\Local\Tools";
    set_reg_value(&subkey, "Path", &format!("{unexpanded};"), REG_EXPAND_SZ);
    assert!(add_to_reg_path(&subkey, "Path", dir).unwrap());
    assert_eq!(
        read_reg_value(&subkey, "Path"),
        Some((format!("{unexpanded};{dir}"), REG_EXPAND_SZ))
    );

    set_reg_value(&subkey, "PlainPath", r"C:\Tools", REG_SZ);
    assert!(add_to_reg_path(&subkey, "PlainPath", dir).unwrap());
    assert_eq!(
        read_reg_value(&subkey, "PlainPath"),
        Some((format!(r"C:\Tools;{dir}"), REG_SZ))
    );

    let temp = tempfile::tempdir().unwrap();
    let exe_dir = temp.path().join("bin");
    let env = Env::default();
    assert_eq!(
        install_path(&exe_dir, &env).unwrap(),
        exe_dir.join("detached-cli.exe")
    );
    assert!(install_target(&exe_dir, &env, None).is_err());
}
