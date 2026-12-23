//! The key this machine is known by to others.

use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use detached_core::error::{Error, Result};
use detached_remote::SecretKey;

pub(super) fn host_key(data: &Path) -> Result<SecretKey> {
    let path = data.join("remote-endpoint.key");
    let read = |mut file: File| {
        let metadata = file.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(Error::Other("Host endpoint key must be private".into()));
            }
        }
        if metadata.len() != 32 {
            return Err(Error::Other("Invalid host endpoint key".into()));
        }
        let mut bytes = [0; 32];
        file.read_exact(&mut bytes)?;
        Ok(SecretKey::from_bytes(&bytes))
    };
    match File::open(&path) {
        Ok(file) => return read(file),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }

    fs::create_dir_all(data)?;
    let key = SecretKey::generate();
    let mut temp = tempfile::NamedTempFile::new_in(data)?;
    temp.write_all(&key.to_bytes())?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => {
            detached_core::os::sync_dir(data)?;
            Ok(key)
        }
        Err(error) if error.error.kind() == ErrorKind::AlreadyExists => read(File::open(path)?),
        Err(error) => Err(error.error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_host_identity_survives_restart_and_a_damaged_key_is_refused() {
        let data = tempfile::tempdir().unwrap();
        let key = host_key(data.path()).unwrap();
        assert_eq!(host_key(data.path()).unwrap().public(), key.public());
        let path = data.path().join("remote-endpoint.key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(path, b"damaged").unwrap();
        assert!(host_key(data.path()).is_err());
    }
}
