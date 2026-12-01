use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::settings::Settings;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeepAwake {
    #[default]
    Auto,
    On,
    Off,
}

impl KeepAwake {
    pub const BLOCK: &str = "keepAwake";

    pub fn read(settings: &Settings) -> Self {
        settings.block(Self::BLOCK).unwrap_or_default()
    }
}

pub struct IdleSleepInhibitor {
    #[cfg(target_os = "macos")]
    id: u32,
    #[cfg(target_os = "linux")]
    _fd: std::os::fd::OwnedFd,
}

impl IdleSleepInhibitor {
    pub fn acquire() -> Result<Self> {
        #[cfg(target_os = "macos")]
        {
            use core_foundation::base::TCFType;
            use core_foundation::string::CFString;

            let kind = CFString::new("PreventUserIdleSystemSleep");
            let name = CFString::new("Detached keep awake");
            let mut id = 0;
            const ASSERTION_LEVEL_ON: u32 = 255;
            let status = unsafe {
                IOPMAssertionCreateWithName(
                    kind.as_concrete_TypeRef(),
                    ASSERTION_LEVEL_ON,
                    name.as_concrete_TypeRef(),
                    &mut id,
                )
            };
            if status != 0 {
                return Err(Error::Other(format!(
                    "IOKit assertion failed ({status:#x})"
                )));
            }
            Ok(Self { id })
        }
        #[cfg(target_os = "linux")]
        {
            use std::time::Duration;
            use zbus::blocking::connection::Builder;
            use zbus::zvariant::OwnedFd;

            let fd = (|| -> zbus::Result<OwnedFd> {
                let bus = Builder::system()?
                    .method_timeout(Duration::from_secs(5))
                    .build()?;
                bus.call_method(
                    Some("org.freedesktop.login1"),
                    "/org/freedesktop/login1",
                    Some("org.freedesktop.login1.Manager"),
                    "Inhibit",
                    &("idle", "Detached", "Keep the host awake", "block"),
                )?
                .body()
                .deserialize()
            })()
            .map_err(|e| Error::Other(format!("logind inhibitor failed: {e}")))?;
            Ok(Self { _fd: fd.into() })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        Err(Error::Other("Idle sleep inhibition is unavailable.".into()))
    }
}

#[cfg(target_os = "macos")]
#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: core_foundation::string::CFStringRef,
        level: u32,
        name: core_foundation::string::CFStringRef,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
}

#[cfg(target_os = "macos")]
impl Drop for IdleSleepInhibitor {
    fn drop(&mut self) {
        unsafe { IOPMAssertionRelease(self.id) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    #[test]
    fn keep_awake_defaults_to_auto_and_round_trips() {
        let sb = Sandbox::new();
        let read = || Settings::load(&sb.state.config_dir);
        assert_eq!(KeepAwake::read(&read()), KeepAwake::Auto);
        for (mode, name) in [
            (KeepAwake::On, "on"),
            (KeepAwake::Off, "off"),
            (KeepAwake::Auto, "auto"),
        ] {
            sb.state.set_block(KeepAwake::BLOCK, mode).unwrap();
            let saved = read();
            assert_eq!(
                saved.block::<String>(KeepAwake::BLOCK).as_deref(),
                Some(name)
            );
            assert_eq!(KeepAwake::read(&saved), mode);
        }
        sb.state.set_block(KeepAwake::BLOCK, "unknown").unwrap();
        let saved = read();
        assert_eq!(KeepAwake::read(&saved), KeepAwake::Auto);
        assert!(saved.invalid_blocks().contains(&KeepAwake::BLOCK));
    }
}
