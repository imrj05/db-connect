//! Where saved passwords live: the operating system's credential store
//! (Keychain on macOS, Credential Manager on Windows, Secret Service on
//! Linux), never a file of ours.
//!
//! The rest of the app talks to [`Secrets`], so tests and scratch runs can use
//! [`MemorySecrets`] instead of touching the real store.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// The service name every saved password is filed under.
const SERVICE: &str = "DB Connect";

pub trait Secrets {
    /// The password saved for `account`, or `None` if there isn't one.
    fn get(&self, account: &str) -> Result<Option<String>, String>;
    fn set(&self, account: &str, password: &str) -> Result<(), String>;
    /// Forgets `account`'s password; fine if there was none.
    fn delete(&self, account: &str) -> Result<(), String>;
}

/// The OS credential store.
pub struct Keychain;

impl Keychain {
    fn entry(account: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(SERVICE, account).map_err(|error| error.to_string())
    }
}

impl Secrets for Keychain {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        match Self::entry(account)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn set(&self, account: &str, password: &str) -> Result<(), String> {
        Self::entry(account)?
            .set_password(password)
            .map_err(|error| error.to_string())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        match Self::entry(account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Passwords kept for this run only: for tests, and for debug runs started
/// with `DB_CONNECT_SECRETS=memory`, so trying the app doesn't write to (or
/// ask for) the real Keychain.
#[derive(Default)]
pub struct MemorySecrets {
    passwords: RefCell<HashMap<String, String>>,
}

impl Secrets for MemorySecrets {
    fn get(&self, account: &str) -> Result<Option<String>, String> {
        Ok(self.passwords.borrow().get(account).cloned())
    }

    fn set(&self, account: &str, password: &str) -> Result<(), String> {
        self.passwords
            .borrow_mut()
            .insert(account.to_string(), password.to_string());
        Ok(())
    }

    fn delete(&self, account: &str) -> Result<(), String> {
        self.passwords.borrow_mut().remove(account);
        Ok(())
    }
}

/// The store this run uses: the Keychain, unless a debug build was started
/// with `DB_CONNECT_SECRETS=memory`.
pub fn default_store() -> Rc<dyn Secrets> {
    #[cfg(debug_assertions)]
    if std::env::var("DB_CONNECT_SECRETS").as_deref() == Ok("memory") {
        return Rc::new(MemorySecrets::default());
    }
    Rc::new(Keychain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_secrets_set_get_and_delete() {
        let secrets = MemorySecrets::default();
        assert_eq!(secrets.get("a"), Ok(None));
        secrets.set("a", "hunter2").unwrap();
        assert_eq!(secrets.get("a"), Ok(Some("hunter2".to_string())));
        secrets.delete("a").unwrap();
        secrets.delete("a").unwrap();
        assert_eq!(secrets.get("a"), Ok(None));
    }

    /// Writes, reads, and deletes a real Keychain item. Ignored by default:
    /// it touches the user's credential store.
    #[test]
    #[ignore]
    fn the_keychain_round_trips_a_password() {
        let account = format!("db-connect-test-{}", std::process::id());
        let keychain = Keychain;
        keychain.set(&account, "s3cret with spaces").unwrap();
        assert_eq!(
            keychain.get(&account),
            Ok(Some("s3cret with spaces".to_string()))
        );
        keychain.delete(&account).unwrap();
        assert_eq!(keychain.get(&account), Ok(None));
    }
}
