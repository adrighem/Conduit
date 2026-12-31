//! One Secret Service entry for Conduit's single workspace cache.
//! The store worker unlocks it. Shell search never prompts on the GTK thread.
use std::path::Path;
use std::sync::OnceLock;

use keyring::Entry;
use rand::TryRngCore;
use rusqlite::Connection;

use super::{database_path, Result, StoreError};
use crate::config::{APPLICATION_ID, ENCRYPTED_STATE};

type Key = [u8; 32];
pub(super) static KEY: OnceLock<Option<Key>> = OnceLock::new();

pub(super) fn enabled(directory: &Path) -> bool {
    directory.ends_with(ENCRYPTED_STATE)
}

pub(super) fn reader_key(directory: &Path) -> Result<Option<&'static Key>> {
    if !enabled(directory) {
        return Ok(None);
    }
    KEY.get()
        .and_then(Option::as_ref)
        .map(Some)
        .ok_or(StoreError::HistoryLocked)
}

pub(super) fn writer_key(directory: &Path) -> Result<Option<&'static Key>> {
    if !enabled(directory) || KEY.get().is_some() {
        return reader_key(directory);
    }
    // Serialize first use across processes before creating the SQLite file.
    let lock = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join("key.lock"))?;
    lock.lock()?;
    remember_unlock(&KEY, || {
        let entry =
            Entry::new(APPLICATION_ID, "history-key-v1").map_err(|_| StoreError::HistoryLocked)?;
        load_key(&entry, &database_path(directory))
    })?;
    reader_key(directory)
}

// Called under the file lock. A dismissed Secret Service dialog must not
// reopen on the next background write. A restart allows another attempt.
fn remember_unlock(slot: &OnceLock<Option<Key>>, load: impl FnOnce() -> Result<Key>) -> Result<()> {
    if slot.get().is_none() {
        let key = match load() {
            Ok(key) => Some(key),
            Err(StoreError::HistoryLocked) => None,
            Err(error) => return Err(error),
        };
        let _ = slot.set(key);
    }
    slot.get()
        .and_then(Option::as_ref)
        .map(|_| ())
        .ok_or(StoreError::HistoryLocked)
}

fn load_key(entry: &Entry, database: &Path) -> Result<Key> {
    match entry.get_secret() {
        Ok(bytes) => bytes.try_into().map_err(|_| StoreError::HistoryLocked),
        Err(keyring::Error::NoEntry) if !database.try_exists()? => {
            let mut key = [0; 32];
            rand::rngs::OsRng
                .try_fill_bytes(&mut key)
                .map_err(|_| StoreError::HistoryLocked)?;
            entry
                .set_secret(&key)
                .map_err(|_| StoreError::HistoryLocked)?;
            Ok(key)
        }
        _ => Err(StoreError::HistoryLocked),
    }
}

pub(super) fn unlock(connection: &Connection, key: &Key) -> Result<()> {
    // SQLCipher's raw key syntax takes 64 hex digits. Never propagate SQL
    // errors containing the key. Verify the codec and read before schema setup.
    use std::fmt::Write;
    let mut raw = String::with_capacity(67);
    raw.push_str("x'");
    for byte in key {
        write!(raw, "{byte:02x}").expect("writing to a String");
    }
    raw.push('\'');
    connection
        .pragma_update_and_check(None, "key", raw, |_| Ok(()))
        .map_err(|_| StoreError::HistoryLocked)?;
    let _: String = connection
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .map_err(|_| StoreError::HistoryLocked)?;
    connection.pragma_update(None, "temp_store", "MEMORY")?;
    connection
        .query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .map_err(StoreError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tests::temp_cache_dir;
    use keyring::mock::MockCredential;

    #[test]
    fn cancelled_unlock_is_not_retried_on_the_next_write() {
        let slot = OnceLock::new();
        assert!(matches!(
            remember_unlock(&slot, || Err(StoreError::HistoryLocked)),
            Err(StoreError::HistoryLocked)
        ));
        assert!(matches!(
            remember_unlock(&slot, || panic!("prompted again")),
            Err(StoreError::HistoryLocked)
        ));
    }

    #[test]
    fn only_a_new_database_can_provision_a_key() {
        let directory = temp_cache_dir("history-key");
        std::fs::create_dir_all(&directory).unwrap();
        let db = database_path(&directory);
        let entry = Entry::new_with_credential(Box::<MockCredential>::default());
        let key = load_key(&entry, &db).unwrap();
        std::fs::write(&db, b"existing database").unwrap();
        assert_eq!(key, load_key(&entry, &db).unwrap());
        entry.set_secret(b"invalid").unwrap();
        assert!(matches!(
            load_key(&entry, &db),
            Err(StoreError::HistoryLocked)
        ));
        entry.delete_credential().unwrap();
        assert!(matches!(
            load_key(&entry, &db),
            Err(StoreError::HistoryLocked)
        ));
        assert!(matches!(entry.get_secret(), Err(keyring::Error::NoEntry)));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
