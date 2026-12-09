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
                    Err(e) => eprintln!("Keychain: skipped {account}: {e}"),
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
                eprintln!("Keychain: {e}");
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

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    use super::combined::{ALL, Combined, Keychain};
    use crate::error::{Error, Result};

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
}
