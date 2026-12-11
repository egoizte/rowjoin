//! Connection passwords live in the system store: Windows Credential Manager, macOS Keychain,
//! Secret Service on Linux (GNOME Keyring, KWallet, KeePassXC). Only `secret_id` stays in the config:
//! a random entry name by which the password is found in the store.
//!
//! If there is no store (Linux without Secret Service, WSL, an SSH session), the password isn't saved
//! and is asked for on connect. Tests use an in-memory store instead of the system one,
//! so tests don't touch the user's credentials.

use std::sync::OnceLock;

/// All of the program's entries live under this service name.
const SERVICE: &str = "RowJoin";

/// Account name of the store entry; on Windows the entry shows as `connection-<id>.RowJoin`.
fn account(id: &str) -> String {
    format!("connection-{id}")
}

trait Backend: Send + Sync {
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    fn set(&self, account: &str, password: &str) -> Result<(), String>;
    fn delete(&self, account: &str) -> Result<(), String>;
    /// Whether the store can be used; `Err` explains why not.
    fn probe(&self) -> Result<(), String>;
}

/// System store via the `keyring` crate; the field is the service name.
struct Os(&'static str);

impl Os {
    fn entry(&self, account: &str) -> Result<keyring::Entry, keyring::Error> {
        keyring::Entry::new(self.0, account)
    }
}

impl Backend for Os {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        match self.entry(account).and_then(|e| e.get_password()) {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, account: &str, password: &str) -> Result<(), String> {
        self.entry(account).and_then(|e| e.set_password(password)).map_err(|e| e.to_string())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        match self.entry(account).and_then(|e| e.delete_credential()) {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }

    fn probe(&self) -> Result<(), String> {
        keyring::Entry::store_status().as_ref().map_err(|e| e.to_string())?;
        // the store may connect but not work (no Secret Service, WSL):
        // reading a nonexistent entry must give "no entry", not an error
        self.get("availability-probe").map(|_| ())
    }
}

#[cfg(test)]
mod memory {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::sync::Mutex;

    thread_local! {
        /// A test can "disable" the store for its thread without disturbing parallel tests.
        pub static UNAVAILABLE: Cell<bool> = const { Cell::new(false) };
    }

    #[derive(Default)]
    pub struct Memory(Mutex<HashMap<String, String>>);

    impl Memory {
        fn check() -> Result<(), String> {
            if UNAVAILABLE.with(Cell::get) { Err("no store (test)".into()) } else { Ok(()) }
        }
    }

    impl super::Backend for Memory {
        fn get(&self, account: &str) -> Result<Option<String>, String> {
            Self::check()?;
            Ok(self.0.lock().unwrap().get(account).cloned())
        }

        fn set(&self, account: &str, password: &str) -> Result<(), String> {
            Self::check()?;
            self.0.lock().unwrap().insert(account.to_string(), password.to_string());
            Ok(())
        }

        fn delete(&self, account: &str) -> Result<(), String> {
            Self::check()?;
            self.0.lock().unwrap().remove(account);
            Ok(())
        }

        fn probe(&self) -> Result<(), String> {
            Self::check()
        }
    }
}

fn backend() -> &'static dyn Backend {
    #[cfg(not(test))]
    {
        static CURRENT: Os = Os(SERVICE);
        &CURRENT
    }
    #[cfg(test)]
    {
        static MEMORY: OnceLock<memory::Memory> = OnceLock::new();
        MEMORY.get_or_init(Default::default)
    }
}

/// Whether the store is available; `Err` explains why not. Checked once per launch.
pub fn status() -> Result<(), String> {
    #[cfg(test)]
    {
        backend().probe()
    }
    #[cfg(not(test))]
    {
        static STATUS: OnceLock<Result<(), String>> = OnceLock::new();
        STATUS.get_or_init(|| backend().probe()).clone()
    }
}

pub fn available() -> bool {
    status().is_ok()
}

/// The entry's password; `None` means no entry.
pub fn get(id: &str) -> Result<Option<String>, String> {
    backend().get(&account(id))
}

/// Write the password and read it back: the entry counts as saved only if the same value reads back.
pub fn set(id: &str, password: &str) -> Result<(), String> {
    backend().set(&account(id), password)?;
    match backend().get(&account(id))? {
        Some(p) if p == password => Ok(()),
        _ => Err(t!("secrets-verify-failed")),
    }
}

/// Delete the entry; a missing entry is not an error.
pub fn delete(id: &str) -> Result<(), String> {
    backend().delete(&account(id))
}

/// A new random entry name. Random rather than a connection number: after a settings reset numbers
/// start over, and a new connection must not find an old connection's password.
pub fn new_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    format!("{:016x}", h.finish())
}

/// The "save password" checkbox label with this system's store name.
pub fn store_tip() -> String {
    if cfg!(windows) {
        t!("secrets-store-windows")
    } else if cfg!(target_os = "macos") {
        t!("secrets-store-macos")
    } else {
        t!("secrets-store-linux")
    }
}

#[cfg(test)]
pub use memory::UNAVAILABLE as TEST_UNAVAILABLE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_delete_round_trip() {
        let id = new_id();
        assert_eq!(get(&id), Ok(None));
        set(&id, "секрет").unwrap();
        assert_eq!(get(&id), Ok(Some("секрет".into())));
        set(&id, "").unwrap();
        assert_eq!(get(&id), Ok(Some(String::new())), "an empty password is a saved password too");
        delete(&id).unwrap();
        assert_eq!(get(&id), Ok(None));
        delete(&id).unwrap();
    }

    #[test]
    fn ids_are_unique() {
        let ids: std::collections::HashSet<_> = (0..1000).map(|_| new_id()).collect();
        assert_eq!(ids.len(), 1000);
    }

    #[test]
    fn unavailable_store_reports_errors() {
        TEST_UNAVAILABLE.with(|u| u.set(true));
        assert!(!available());
        assert!(set(&new_id(), "x").is_err());
        TEST_UNAVAILABLE.with(|u| u.set(false));
        assert!(available());
    }

    /// Check of this system's real store: writes, reads and deletes the entry `connection-test-…`.
    /// Not run by default: `cargo test os_store -- --ignored`.
    #[test]
    #[ignore]
    fn os_store_round_trip() {
        let os = Os(SERVICE);
        os.probe().expect("store unavailable");
        let acc = account(&format!("test-{}", new_id()));
        os.set(&acc, "пароль-проверка").unwrap();
        assert_eq!(os.get(&acc).unwrap().as_deref(), Some("пароль-проверка"));
        os.delete(&acc).unwrap();
        assert_eq!(os.get(&acc).unwrap(), None);
    }
}
