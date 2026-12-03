use std::collections::HashMap;
use std::sync::Mutex;

use crate::error::Result;

pub trait TokenStore: Send + Sync {
    fn get(&self, id: &str) -> Result<Option<String>>;
    fn set(&self, id: &str, token: &str) -> Result<()>;
    fn delete(&self, id: &str) -> Result<()>;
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
}

#[cfg(target_os = "macos")]
mod native {
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
    use security_framework::passwords::{
        PasswordOptions, delete_generic_password, generic_password, set_generic_password,
    };

    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::SERVICE;
    use crate::error::{Error, Result};

    const ITEM_NOT_FOUND: i32 = -25300;
    /// One item holds every secret, so the Keychain asks once instead of once per item. The older
    /// per-id items are copied into it at the first read and kept, which keeps a downgrade working.
    const ALL: &str = "all";
    static ITEMS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    fn keychain<T>(
        r: std::result::Result<T, security_framework::base::Error>,
    ) -> Result<Option<T>> {
        match r {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
            Err(e) => Err(Error::Other(format!("Keychain: {e}"))),
        }
    }

    fn read(account: &str) -> Result<Option<String>> {
        let item = generic_password(PasswordOptions::new_generic_password(SERVICE, account));
        Ok(keychain(item)?.map(|b| String::from_utf8_lossy(&b).into_owned()))
    }

    /// The accounts of the older per-id items; listing them does not ask for the password.
    fn accounts() -> Result<Vec<String>> {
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
            .filter(|a| a != ALL)
            .collect())
    }

    /// Runs `f` on every secret, read once per process; a failed read is retried next time and
    /// never overwritten.
    fn with<T>(f: impl FnOnce(&mut HashMap<String, String>) -> Result<T>) -> Result<T> {
        let mut items = ITEMS.lock().unwrap();
        if items.is_none() {
            *items = Some(match read(ALL)? {
                Some(json) => serde_json::from_str(&json)
                    .map_err(|e| Error::Other(format!("Keychain: {e}")))?,
                None => {
                    let mut all = HashMap::new();
                    for account in accounts().unwrap_or_default() {
                        if let Some(token) = read(&account)? {
                            all.insert(account, token);
                        }
                    }
                    if !all.is_empty() {
                        save(&all)?;
                    }
                    all
                }
            });
        }
        f(items.as_mut().unwrap())
    }

    fn save(items: &HashMap<String, String>) -> Result<()> {
        let json = serde_json::to_string(items).map_err(|e| Error::Other(e.to_string()))?;
        keychain(set_generic_password(SERVICE, ALL, json.as_bytes())).map(drop)
    }

    pub fn get(id: &str) -> Result<Option<String>> {
        with(|items| {
            if let Some(token) = items.get(id) {
                return Ok(Some(token.clone()));
            }
            let Some(token) = read(id)? else {
                return Ok(None);
            };
            items.insert(id.into(), token.clone());
            save(items)?;
            Ok(Some(token))
        })
    }

    pub fn set(id: &str, token: &str) -> Result<()> {
        with(|items| {
            items.insert(id.into(), token.into());
            save(items)
        })
    }

    pub fn delete(id: &str) -> Result<()> {
        with(|items| {
            if items.remove(id).is_some() {
                save(items)?;
            }
            keychain(delete_generic_password(SERVICE, id)).map(drop)
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod native {
    #[cfg(not(target_os = "linux"))]
    use keyring::{Entry, Error as K};
    #[cfg(target_os = "linux")]
    use keyring_core::{Entry, Error as K, api::CredentialStoreApi};

    use super::SERVICE;
    use crate::error::{Error, Result};

    fn fail(e: K) -> Error {
        Error::Other(format!("Credential store: {e}"))
    }

    #[cfg(target_os = "linux")]
    fn entry(id: &str) -> Result<Entry> {
        use zbus_secret_service_keyring_store::Store;

        Store::new()
            .and_then(|store| store.build(SERVICE, id, None))
            .map_err(fail)
    }

    #[cfg(not(target_os = "linux"))]
    fn entry(id: &str) -> Result<Entry> {
        Entry::new(SERVICE, id).map_err(fail)
    }

    pub fn get(id: &str) -> Result<Option<String>> {
        match entry(id)?.get_password() {
            Ok(t) => Ok(Some(t)),
            Err(K::NoEntry) => Ok(None),
            Err(e) => Err(fail(e)),
        }
    }

    pub fn set(id: &str, token: &str) -> Result<()> {
        entry(id)?.set_password(token).map_err(fail)
    }

    pub fn delete(id: &str) -> Result<()> {
        match entry(id)?.delete_credential() {
            Ok(()) | Err(K::NoEntry) => Ok(()),
            Err(e) => Err(fail(e)),
        }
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
