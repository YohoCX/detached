use std::collections::HashMap;
use std::sync::Mutex;

use crate::error::Result;

pub trait TokenStore: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<String>>;
    fn set(&self, id: &str, token: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;

    /// Whether `id` is surely not there; no is the answer while the store is locked.
    fn is_gone(&self, id: &str) -> bool {
        matches!(self.get(id), Ok(None))
    }
}

/// Sets the token of `id`, or deletes it without one, together with what `write` saves: when
/// either fails the old token is back.
pub(crate) fn with_token<T>(
    tokens: &dyn TokenStore,
    id: &str,
    token: Option<&str>,
    write: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let old = tokens.get(id)?;
    let put = |token: Option<&str>| match token {
        Some(token) => tokens.set(id, token),
        None => tokens.delete(id),
    };
    put(token)
        .and_then(|()| write())
        .inspect_err(|_| _ = put(old.as_deref()))
}

/// The system's credential store by account id: Keychain, Credential Manager or Secret Service.
/// Reads are cached for the session: each may prompt the user, and fetch-all would read the same
/// token once per repo.
#[derive(Default)]
pub struct SystemStore(Mutex<HashMap<String, Option<String>>>);

/// The app's former name, kept so saved tokens still resolve.
const SERVICE: &str = "workbench";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyringStatus {
    Available,
    Locked,
    Unavailable,
}

#[cfg(target_os = "linux")]
pub fn keyring_status() -> KeyringStatus {
    use secret_service::{EncryptionType, Error, blocking::SecretService};

    let locked = || -> std::result::Result<bool, Error> {
        let service = SecretService::connect(EncryptionType::Dh)?;
        if !service
            .search_items(HashMap::from([("service", SERVICE)]))?
            .locked
            .is_empty()
        {
            return Ok(true);
        }
        match service.get_default_collection() {
            Ok(collection) => collection.is_locked(),
            Err(Error::NoResult) => Ok(false),
            Err(e) => Err(e),
        }
    };
    match locked() {
        Ok(true) | Err(Error::Locked) => KeyringStatus::Locked,
        Ok(false) => KeyringStatus::Available,
        Err(_) => KeyringStatus::Unavailable,
    }
}

impl TokenStore for SystemStore {
    fn get(&self, id: &str) -> Result<Option<String>> {
        let mut cache = self.0.lock().unwrap();
        if let Some(t) = cache.get(id) {
            return Ok(t.clone());
        }
        let token = native::get(id)?;
        cache.insert(id.into(), token.clone());
        Ok(token)
    }

    fn set(&self, id: &str, token: &str) -> Result<()> {
        native::set(id, token)?;
        self.0.lock().unwrap().insert(id.into(), Some(token.into()));
        Ok(())
    }

    fn delete(&self, id: &str) -> Result<()> {
        native::delete(id)?;
        self.0.lock().unwrap().insert(id.into(), None);
        Ok(())
    }

    fn is_gone(&self, id: &str) -> bool {
        let mut cache = self.0.lock().unwrap();
        if cache.get(id).is_some_and(Option::is_some) {
            return false;
        }
        // It may have come back since it was last looked for.
        cache.remove(id);
        drop(cache);
        // Some Linux stores find nothing while they are locked.
        #[cfg(target_os = "linux")]
        if keyring_status() != KeyringStatus::Available {
            return false;
        }
        matches!(self.get(id), Ok(None))
    }
}

/// One item holds every secret, so the Keychain asks once instead of once per item. The per-id
/// items stay in step, for the fallback in `get` and for an older build.
#[cfg(any(target_os = "macos", test))]
mod combined {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use crate::error::{Error, Result};

    pub const ALL: &str = "all";

    pub trait Keychain {
        fn read(&self, account: &str) -> Result<Option<String>>;
        fn write(&self, account: &str, secret: &str) -> Result<()>;
        fn remove(&self, account: &str) -> Result<()>;
        /// Listing does not ask for the password.
        fn accounts(&self) -> Result<Vec<String>>;
    }

    pub struct Combined<K> {
        keys: K,
        items: Mutex<Option<HashMap<String, String>>>,
    }

    impl<K: Keychain> Combined<K> {
        pub const fn new(keys: K) -> Self {
            Self {
                keys,
                items: Mutex::new(None),
            }
        }

        /// The combined item, or the older per-id items copied into it; one that cannot be read
        /// is left to the fallback in `get`.
        fn load(&self) -> Result<HashMap<String, String>> {
            if let Some(json) = self.keys.read(ALL)? {
                return serde_json::from_str(&json)
                    .map_err(|e| Error::Other(format!("Keychain: {e}")));
            }
            let mut all = HashMap::new();
            for account in self.keys.accounts()?.into_iter().filter(|a| a != ALL) {
                match self.keys.read(&account) {
                    Ok(Some(token)) => drop(all.insert(account, token)),
                    Ok(None) => {}
                    Err(e) => {
                        crate::logger::again("app", format!("Keychain: skipped {account}: {e}"))
                    }
                }
            }
            if !all.is_empty() {
                self.save(&all)?;
            }
            Ok(all)
        }

        fn save(&self, items: &HashMap<String, String>) -> Result<()> {
            self.keys.write(ALL, &serde_json::to_string(items)?)
        }

        /// Applies `f` to a fresh read, as another process may have written since, and caches the
        /// result only once it is saved.
        fn change(&self, f: impl FnOnce(&mut HashMap<String, String>)) -> Result<()> {
            let mut cache = self.items.lock().unwrap();
            let mut items = self.load()?;
            f(&mut items);
            self.save(&items)?;
            *cache = Some(items);
            Ok(())
        }

        pub fn get(&self, id: &str) -> Result<Option<String>> {
            reserved(id)?;
            let load_error = {
                let mut cache = self.items.lock().unwrap();
                let error = if cache.is_none() {
                    match self.load() {
                        Ok(items) => {
                            *cache = Some(items);
                            None
                        }
                        Err(error) => Some(error),
                    }
                } else {
                    None
                };
                if let Some(token) = cache.as_ref().and_then(|items| items.get(id)) {
                    return Ok(Some(token.clone()));
                }
                error
            };
            let Some(token) = self.keys.read(id)? else {
                return load_error.map_or(Ok(None), Err);
            };
            if load_error.is_none()
                && let Err(e) = self.change(|items| drop(items.insert(id.into(), token.clone())))
            {
                crate::logger::again("app", format!("Keychain: {e}"));
            }
            Ok(Some(token))
        }

        pub fn set(&self, id: &str, token: &str) -> Result<()> {
            reserved(id)?;
            self.keys.write(id, token)?;
            self.change(|items| drop(items.insert(id.into(), token.into())))
        }

        pub fn delete(&self, id: &str) -> Result<()> {
            reserved(id)?;
            self.keys.remove(id)?;
            self.change(|items| drop(items.remove(id)))
        }
    }

    fn reserved(id: &str) -> Result<()> {
        match id {
            ALL => Err(Error::Other(format!(
                "\"{ALL}\" is reserved in the Keychain"
            ))),
            _ => Ok(()),
        }
    }
}

#[cfg(target_os = "macos")]
mod native {
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };

    use super::SERVICE;
    use super::combined::{Combined, Keychain};
    use crate::error::{Error, Result};

    const ITEM_NOT_FOUND: i32 = -25300;

    fn keychain<T>(
        r: std::result::Result<T, security_framework::base::Error>,
    ) -> Result<Option<T>> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
            Err(e) => Err(Error::Other(format!("Keychain: {e}"))),
        }
    }

    struct System;

    impl Keychain for System {
        fn read(&self, account: &str) -> Result<Option<String>> {
            let item = generic_password(PasswordOptions::new_generic_password(SERVICE, account));
            Ok(keychain(item)?.map(|b| String::from_utf8_lossy(&b).into_owned()))
        }

        fn write(&self, account: &str, secret: &str) -> Result<()> {
            keychain(set_generic_password(SERVICE, account, secret.as_bytes())).map(drop)
        }

        fn remove(&self, account: &str) -> Result<()> {
            keychain(delete_generic_password(SERVICE, account)).map(drop)
        }

        fn accounts(&self) -> Result<Vec<String>> {
            let found = ItemSearchOptions::new()
                .class(ItemClass::generic_password())
                .service(SERVICE)
                .load_attributes(true)
                .limit(Limit::All)
                .search();
            Ok(keychain(found)?
                .unwrap_or_default()
                .iter()
                .filter_map(|r| r.simplify_dict()?.remove("acct"))
                .collect())
        }
    }

    static ITEMS: Combined<System> = Combined::new(System);

    pub fn get(id: &str) -> Result<Option<String>> {
        ITEMS.get(id)
    }

    pub fn set(id: &str, token: &str) -> Result<()> {
        ITEMS.set(id, token)
    }

    pub fn delete(id: &str) -> Result<()> {
        ITEMS.delete(id)
    }
}

#[cfg(any(target_os = "linux", test))]
mod linux_format {
    use std::collections::HashMap;

    use super::SERVICE;
    use crate::error::{Error, Result};

    pub fn attrs(id: &str) -> HashMap<&str, &str> {
        HashMap::from([("service", SERVICE), ("username", id)])
    }

    pub fn label(id: &str) -> String {
        format!("keyring:{id}@{SERVICE}")
    }

    pub fn pick_unique<T>(id: &str, mut items: Vec<T>) -> Result<Option<T>> {
        match items.len() {
            0 => Ok(None),
            1 => Ok(items.pop()),
            n => Err(Error::Other(format!(
                "Credential store: multiple credentials match {id} ({n})"
            ))),
        }
    }
}

#[cfg(target_os = "linux")]
mod native {
    use secret_service::EncryptionType;
    use secret_service::blocking::{Item, SecretService};
    use zbus::zvariant::OwnedObjectPath;

    use super::linux_format::{attrs, label, pick_unique};
    use crate::error::{Error, Result};

    const CONTENT_TYPE: &str = "application/octet-stream";

    fn fail(e: impl std::fmt::Display) -> Error {
        Error::Other(format!("Credential store: {e}"))
    }

    fn connect() -> Result<SecretService<'static>> {
        SecretService::connect(EncryptionType::Dh).map_err(fail)
    }

    fn find_path<'a>(ss: &'a SecretService<'a>, id: &str) -> Result<Option<OwnedObjectPath>> {
        let found = ss.search_items(attrs(id)).map_err(fail)?;
        if !found.locked.is_empty() {
            let locked: Vec<&Item<'_>> = found.locked.iter().collect();
            ss.unlock_all(&locked).map_err(fail)?;
        }
        let paths = found
            .unlocked
            .into_iter()
            .chain(found.locked)
            .map(|item| item.item_path)
            .collect();
        pick_unique(id, paths)
    }

    pub fn get(id: &str) -> Result<Option<String>> {
        let ss = connect()?;
        let Some(path) = find_path(&ss, id)? else {
            return Ok(None);
        };
        let bytes = ss
            .get_item_by_path(path)
            .map_err(fail)?
            .get_secret()
            .map_err(fail)?;
        String::from_utf8(bytes).map(Some).map_err(fail)
    }

    pub fn set(id: &str, token: &str) -> Result<()> {
        let ss = connect()?;
        if let Some(path) = find_path(&ss, id)? {
            return ss
                .get_item_by_path(path)
                .map_err(fail)?
                .set_secret(token.as_bytes(), CONTENT_TYPE)
                .map_err(fail);
        }
        let collection = ss.get_default_collection().map_err(fail)?;
        if collection.is_locked().map_err(fail)? {
            collection.unlock().map_err(fail)?;
        }
        let name = label(id);
        collection
            .create_item(&name, attrs(id), token.as_bytes(), true, CONTENT_TYPE)
            .map(drop)
            .map_err(fail)
    }

    pub fn delete(id: &str) -> Result<()> {
        let ss = connect()?;
        let Some(path) = find_path(&ss, id)? else {
            return Ok(());
        };
        ss.get_item_by_path(path)
            .map_err(fail)?
            .delete()
            .map_err(fail)
    }
}

#[cfg(any(windows, test))]
mod win_format {
    use super::SERVICE;
    use crate::error::{Error, Result};

    pub const MAX_BLOB: usize = 2560;

    pub fn target(id: &str) -> String {
        format!("{id}.{SERVICE}")
    }

    pub fn encode_secret(token: &str) -> Result<Vec<u8>> {
        let blob: Vec<u8> = token.encode_utf16().flat_map(u16::to_le_bytes).collect();
        if blob.len() > MAX_BLOB {
            return Err(Error::Other(
                "Credential store: credential exceeds maximum size".into(),
            ));
        }
        Ok(blob)
    }

    pub fn decode_secret(blob: &[u8]) -> Result<String> {
        if !blob.len().is_multiple_of(2) {
            return Err(Error::Other(
                "Credential store: credential has invalid UTF-16 length".into(),
            ));
        }
        let units: Vec<u16> = blob
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16(&units)
            .map_err(|_| Error::Other("Credential store: credential is not valid UTF-16".into()))
    }
}

#[cfg(windows)]
mod native {
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW,
        CredDeleteW, CredFree, CredReadW, CredWriteW,
    };

    use super::win_format::{MAX_BLOB, decode_secret, encode_secret, target};
    use crate::error::{Error, Result};

    const _: () = assert!(MAX_BLOB == CRED_MAX_CREDENTIAL_BLOB_SIZE as usize);

    fn fail(code: u32) -> Error {
        Error::Other(format!("Credential store: Windows error {code}"))
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn get(id: &str) -> Result<Option<String>> {
        let name = wide(&target(id));
        let mut ptr: *mut CREDENTIALW = null_mut();
        if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) } == 0 {
            let code = unsafe { GetLastError() };
            return match code {
                ERROR_NOT_FOUND => Ok(None),
                _ => Err(fail(code)),
            };
        }
        let result = unsafe {
            let blob_ptr = (*ptr).CredentialBlob;
            let len = (*ptr).CredentialBlobSize as usize;
            if len == 0 || blob_ptr.is_null() {
                Ok(Some(String::new()))
            } else {
                let blob = std::slice::from_raw_parts_mut(blob_ptr, len);
                let out = decode_secret(blob).map(Some);
                blob.fill(0);
                out
            }
        };
        unsafe { CredFree(ptr.cast()) };
        result
    }

    pub fn set(id: &str, token: &str) -> Result<()> {
        let mut name = wide(&target(id));
        let mut user = wide(id);
        let mut blob = encode_secret(token)?;
        let cred = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: name.as_mut_ptr(),
            Comment: null_mut(),
            LastWritten: FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            },
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: if blob.is_empty() {
                null_mut()
            } else {
                blob.as_mut_ptr()
            },
            Persist: CRED_PERSIST_ENTERPRISE,
            AttributeCount: 0,
            Attributes: null_mut(),
            TargetAlias: null_mut(),
            UserName: user.as_mut_ptr(),
        };
        let ok = unsafe { CredWriteW(&cred, 0) };
        blob.fill(0);
        if ok == 0 {
            return Err(fail(unsafe { GetLastError() }));
        }
        Ok(())
    }

    pub fn delete(id: &str) -> Result<()> {
        let name = wide(&target(id));
        if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            let code = unsafe { GetLastError() };
            if code != ERROR_NOT_FOUND {
                return Err(fail(code));
            }
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod native {
    use crate::error::{Error, Result};

    fn unavailable() -> Error {
        Error::Other("Credential store is unavailable.".into())
    }

    pub fn get(_id: &str) -> Result<Option<String>> {
        Err(unavailable())
    }

    pub fn set(_id: &str, _token: &str) -> Result<()> {
        Err(unavailable())
    }

    pub fn delete(_id: &str) -> Result<()> {
        Err(unavailable())
    }
}

/// For tests and e2e.
#[derive(Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl TokenStore for MemoryStore {
    fn get(&self, id: &str) -> Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(id).cloned())
    }

    fn set(&self, id: &str, token: &str) -> Result<()> {
        self.0.lock().unwrap().insert(id.into(), token.into());
        Ok(())
    }

    fn delete(&self, id: &str) -> Result<()> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

/// Lets no token go, as a locked keychain does.
#[cfg(test)]
#[derive(Default)]
pub(crate) struct Locked(MemoryStore);

#[cfg(test)]
impl TokenStore for Locked {
    fn get(&self, id: &str) -> Result<Option<String>> {
        self.0.get(id)
    }

    fn set(&self, id: &str, token: &str) -> Result<()> {
        self.0.set(id, token)
    }

    fn delete(&self, _: &str) -> Result<()> {
        Err(crate::error::Error::Other("The keychain is locked".into()))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use super::combined::{ALL, Combined, Keychain};
    use super::{MemoryStore, TokenStore, with_token};
    use crate::error::{Error, Result};

    /// Keeps a new token and still says that it could not.
    struct Half(MemoryStore);

    impl TokenStore for Half {
        fn get(&self, id: &str) -> Result<Option<String>> {
            self.0.get(id)
        }

        fn set(&self, id: &str, token: &str) -> Result<()> {
            self.0.set(id, token)?;
            match token {
                "new" => Err(Error::Other("half done".into())),
                _ => Ok(()),
            }
        }

        fn delete(&self, id: &str) -> Result<()> {
            self.0.delete(id)
        }
    }

    #[test]
    fn a_token_saved_by_half_is_taken_back() {
        let tokens = Half(MemoryStore::default());
        for old in [None, Some("old")] {
            if let Some(old) = old {
                tokens.set("a", old).unwrap();
            }
            assert!(with_token(&tokens, "a", Some("new"), || Ok(())).is_err());
            assert_eq!(tokens.get("a").unwrap().as_deref(), old);
        }
    }

    #[derive(Clone, Default)]
    struct Fake {
        items: Arc<Mutex<HashMap<String, String>>>,
        denied: Arc<Mutex<HashSet<String>>>,
    }

    impl Fake {
        fn deny(&self, account: &str, on: bool) {
            let mut denied = self.denied.lock().unwrap();
            if on {
                denied.insert(account.into());
            } else {
                denied.remove(account);
            }
        }

        fn check(&self, account: &str) -> Result<()> {
            match self.denied.lock().unwrap().contains(account) {
                true => Err(Error::Other(format!("denied {account}"))),
                false => Ok(()),
            }
        }

        fn all(&self) -> HashMap<String, String> {
            serde_json::from_str(&self.items.lock().unwrap()[ALL]).unwrap()
        }
    }

    impl Keychain for Fake {
        fn read(&self, account: &str) -> Result<Option<String>> {
            self.check(account)?;
            Ok(self.items.lock().unwrap().get(account).cloned())
        }

        fn write(&self, account: &str, secret: &str) -> Result<()> {
            self.check(account)?;
            self.items
                .lock()
                .unwrap()
                .insert(account.into(), secret.into());
            Ok(())
        }

        fn remove(&self, account: &str) -> Result<()> {
            self.check(account)?;
            self.items.lock().unwrap().remove(account);
            Ok(())
        }

        fn accounts(&self) -> Result<Vec<String>> {
            Ok(self.items.lock().unwrap().keys().cloned().collect())
        }
    }

    #[test]
    fn an_unreadable_old_item_does_not_block_the_others() {
        let fake = Fake::default();
        fake.write("a", "ta").unwrap();
        fake.write("b", "tb").unwrap();
        fake.deny("b", true);
        let store = Combined::new(fake.clone());
        assert_eq!(store.get("a").unwrap().as_deref(), Some("ta"));
        assert_eq!(fake.all(), HashMap::from([("a".into(), "ta".into())]));
        fake.deny("b", false);
        assert_eq!(store.get("b").unwrap().as_deref(), Some("tb"));
        assert_eq!(fake.all().len(), 2);
    }

    #[test]
    fn a_denied_combined_item_leaves_readable_legacy_items_available() {
        let fake = Fake::default();
        fake.write("a", "ta").unwrap();
        fake.write(ALL, r#"{"a":"ta","b":"tb"}"#).unwrap();
        fake.deny(ALL, true);
        let store = Combined::new(fake.clone());
        assert_eq!(store.get("a").unwrap().as_deref(), Some("ta"));
        assert!(store.get("b").is_err());
        fake.deny(ALL, false);
        assert_eq!(store.get("b").unwrap().as_deref(), Some("tb"));
    }

    #[test]
    fn a_failed_save_leaves_the_cache_and_a_retry_deletes() {
        let fake = Fake::default();
        let store = Combined::new(fake.clone());
        store.set("a", "ta").unwrap();
        fake.deny(ALL, true);
        assert!(store.delete("a").is_err());
        fake.deny(ALL, false);
        assert_eq!(store.get("a").unwrap().as_deref(), Some("ta"));
        store.delete("a").unwrap();
        assert!(fake.all().is_empty());
        assert_eq!(store.get("a").unwrap(), None);
    }

    #[test]
    fn two_processes_keep_each_others_writes() {
        let fake = Fake::default();
        let (one, two) = (Combined::new(fake.clone()), Combined::new(fake.clone()));
        one.set("a", "ta").unwrap();
        assert_eq!(two.get("a").unwrap().as_deref(), Some("ta"));
        two.set("b", "tb").unwrap();
        one.set("c", "tc").unwrap();
        two.delete("a").unwrap();
        assert_eq!(
            fake.all().into_keys().collect::<HashSet<_>>(),
            HashSet::from(["b".into(), "c".into()])
        );
        assert_eq!(one.get("b").unwrap().as_deref(), Some("tb"));
        assert!(one.set(ALL, "x").is_err() && one.delete(ALL).is_err());
    }

    #[test]
    fn linux_keyring_schema_and_uniqueness_match_existing_entries() {
        use super::linux_format::{attrs, label, pick_unique};

        assert_eq!(
            attrs("acct-1"),
            HashMap::from([("service", "workbench"), ("username", "acct-1")])
        );
        assert_eq!(label("acct-1"), "keyring:acct-1@workbench");
        assert_eq!(pick_unique::<u8>("acct-1", vec![]).unwrap(), None);
        assert_eq!(pick_unique("acct-1", vec![7]).unwrap(), Some(7));
        assert!(pick_unique("acct-1", vec![1, 2]).is_err());
    }

    #[test]
    fn windows_credential_format_matches_keyring_utf16le_schema() {
        use super::win_format::{MAX_BLOB, decode_secret, encode_secret, target};

        assert_eq!(target("acct-1"), "acct-1.workbench");
        for token in ["", "ghp_secret", "päss🔑"] {
            let blob = encode_secret(token).unwrap();
            assert_eq!(decode_secret(&blob).unwrap(), token);
        }
        assert_eq!(encode_secret("ab").unwrap(), [b'a', 0, b'b', 0]);
        assert!(decode_secret(&[0]).is_err());
        assert!(decode_secret(&[0x00, 0xd8]).is_err());
        assert!(encode_secret(&"a".repeat(MAX_BLOB / 2 + 1)).is_err());
    }
}
