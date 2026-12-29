use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
    GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    WaitNamedPipeW,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub type Conn = File;

pub struct Listener {
    name: Vec<u16>,
    sd: PSECURITY_DESCRIPTOR,
    pipe: HANDLE,
}

// SAFETY: the handle and the descriptor are used from the accept thread alone.
unsafe impl Send for Listener {}

fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.encode_wide().chain([0]).collect()
}

fn check(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn win(r: u32) -> io::Result<()> {
    match r {
        0 => Ok(()),
        r => Err(io::Error::from_raw_os_error(r as i32)),
    }
}

pub fn listen(path: &Path) -> io::Result<Listener> {
    let name = wide(path.as_os_str());
    let sd = owner_only()?;
    // A former owner that ends holds the pipe a moment and answers nobody.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let pipe = loop {
        match create(&name, sd, true) {
            Ok(pipe) => break pipe,
            Err(e)
                if e.kind() == io::ErrorKind::PermissionDenied
                    && unsafe { WaitNamedPipeW(name.as_ptr(), 1) } == 0
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => {
                unsafe { LocalFree(sd) };
                return Err(e);
            }
        }
    };
    Ok(Listener { name, sd, pipe })
}

pub fn connect(path: &Path) -> io::Result<Conn> {
    let open = || File::options().read(true).write(true).open(path);
    for _ in 0..3 {
        match open() {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => unsafe {
                WaitNamedPipeW(wide(path.as_os_str()).as_ptr(), 2000);
            },
            r => return r,
        }
    }
    open()
}

pub fn set_timeouts(
    _conn: &Conn,
    _read: Option<std::time::Duration>,
    _write: Option<std::time::Duration>,
) -> io::Result<()> {
    Ok(())
}

impl Listener {
    pub fn accept(&mut self) -> io::Result<(Conn, Option<u32>)> {
        let ok = unsafe { ConnectNamedPipe(self.pipe, null_mut()) };
        let err = unsafe { GetLastError() };
        if ok == 0 && err != ERROR_PIPE_CONNECTED && err != ERROR_NO_DATA {
            return Err(io::Error::from_raw_os_error(err as i32));
        }
        let next = create(&self.name, self.sd, false)?;
        let conn = std::mem::replace(&mut self.pipe, next);
        let mut pid = 0;
        let known = unsafe { GetNamedPipeClientProcessId(conn, &mut pid) } != 0;
        Ok((unsafe { File::from_raw_handle(conn) }, known.then_some(pid)))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.pipe);
            LocalFree(self.sd);
        }
    }
}

fn create(name: &[u16], sd: PSECURITY_DESCRIPTOR, first: bool) -> io::Result<HANDLE> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };
    let first = if first {
        FILE_FLAG_FIRST_PIPE_INSTANCE
    } else {
        0
    };
    let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    let pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX | first,
            mode,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            &sa,
        )
    };
    if pipe == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(pipe)
}

/// Adds `dir` to the user's Path as it is stored, unexpanded, and tells running programs.
pub fn add_to_user_path(dir: &str) -> io::Result<()> {
    if add_to_reg_path("Environment", "Path", dir)? {
        broadcast_env_change();
    }
    Ok(())
}

fn add_to_reg_path(subkey: &str, value: &str, dir: &str) -> io::Result<bool> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_EXPAND_SZ, REG_SZ, RegCloseKey,
        RegCreateKeyExW, RegQueryValueExW, RegSetValueExW,
    };
    let (subkey, name) = (wide(subkey.as_ref()), wide(value.as_ref()));
    let mut key = null_mut();
    win(unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            null(),
            0,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            null(),
            &mut key,
            null_mut(),
        )
    })?;
    let added = (|| -> io::Result<bool> {
        let (mut kind, mut len) = (0, 0);
        let query = |kind: &mut u32, data: *mut u8, len: &mut u32| unsafe {
            RegQueryValueExW(key, name.as_ptr(), null(), kind, data, len)
        };
        let old = match query(&mut kind, null_mut(), &mut len) {
            ERROR_FILE_NOT_FOUND => None,
            r => {
                win(r)?;
                let mut buf = vec![0u16; len as usize / 2 + 1];
                win(query(&mut kind, buf.as_mut_ptr().cast(), &mut len))?;
                buf.truncate(len as usize / 2);
                let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                Some(String::from_utf16_lossy(&buf[..n]))
            }
        };
        let old = old.as_deref().map(|p| (p, kind == REG_EXPAND_SZ));
        let Some((path, expand)) = super::path_with(old, dir) else {
            return Ok(false);
        };
        let data = wide(path.as_ref());
        let kind = if expand { REG_EXPAND_SZ } else { REG_SZ };
        let len = (data.len() * 2) as u32;
        win(unsafe { RegSetValueExW(key, name.as_ptr(), 0, kind, data.as_ptr().cast(), len) })?;
        Ok(true)
    })();
    unsafe { RegCloseKey(key) };
    added
}

fn broadcast_env_change() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE,
    };
    let env = wide("Environment".as_ref());
    let mut r = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            &mut r,
        );
    }
}

fn current_user_sid() -> io::Result<String> {
    unsafe {
        let mut token = null_mut();
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        // Aligned for TOKEN_USER's pointer.
        let mut buf = [0usize; 64];
        let (size, mut len) = (size_of_val(&buf) as u32, 0);
        let got = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), size, &mut len);
        CloseHandle(token);
        check(got)?;
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut sid = null_mut();
        check(ConvertSidToStringSidW(user.User.Sid, &mut sid))?;
        let n = (0..).take_while(|&i| *sid.add(i) != 0).count();
        let sid_text = String::from_utf16_lossy(std::slice::from_raw_parts(sid, n));
        LocalFree(sid.cast());
        Ok(sid_text)
    }
}

/// A DACL that grants the current user alone, and no one inherits.
fn owner_only() -> io::Result<PSECURITY_DESCRIPTOR> {
    let sid_text = current_user_sid()?;
    let sddl = wide(format!("D:P(A;;GA;;;{sid_text})").as_ref());
    let mut sd = null_mut();
    check(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            null_mut(),
        )
    })?;
    Ok(sd)
}

#[cfg(test)]
mod tests;
