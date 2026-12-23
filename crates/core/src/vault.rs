//! Per-server, per-account system-vault storage for desktop v1 sessions.
//!
//! Both the active-account pointer and the session are stored in the OS
//! credential store. No token or account index is written to a local file.
//! Operations are synchronous and must run off the interface thread.

// keyring otherwise silently selects its non-persistent mock backend on an
// unsupported target, which must never masquerade as a secure vault.
#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
compile_error!("Atlas desktop v1 vault requires Windows, macOS, or Linux");

use sha2::{Digest, Sha256};
use url::Url;
use zeroize::Zeroize;

use crate::SessionRecord;
use crate::encrypted_snapshot::SnapshotKey;

const SERVICE: &str = "com.etherealmber.AtlasCommerceDesktop.v1";

/// Vault operations intentionally expose no backend errors, paths or secrets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultError {
    /// The OS credential store could not complete an operation.
    Unavailable,
    /// A supplied scope or stored value failed validation.
    Invalid,
}

trait Store {
    fn get(&self, key: &str) -> Result<Option<String>, VaultError>;
    fn put(&self, key: &str, value: &str) -> Result<(), VaultError>;
    fn delete(&self, key: &str) -> Result<(), VaultError>;
}

struct SystemStore;

impl Store for SystemStore {
    fn get(&self, key: &str) -> Result<Option<String>, VaultError> {
        match keyring::Entry::new(SERVICE, key)
            .map_err(|_| VaultError::Unavailable)?
            .get_password()
        {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(VaultError::Unavailable),
        }
    }

    fn put(&self, key: &str, value: &str) -> Result<(), VaultError> {
        keyring::Entry::new(SERVICE, key)
            .map_err(|_| VaultError::Unavailable)?
            .set_password(value)
            .map_err(|_| VaultError::Unavailable)
    }

    fn delete(&self, key: &str) -> Result<(), VaultError> {
        match keyring::Entry::new(SERVICE, key)
            .map_err(|_| VaultError::Unavailable)?
            .delete_credential()
        {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(VaultError::Unavailable),
        }
    }
}

fn canonical_origin(raw: &str) -> Result<String, VaultError> {
    let url = Url::parse(raw).map_err(|_| VaultError::Invalid)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
    {
        return Err(VaultError::Invalid);
    }
    Ok(url.origin().ascii_serialization())
}

fn account(raw: &str) -> Result<String, VaultError> {
    let name = raw.trim().to_lowercase();
    if name.is_empty() || name.len() > 512 || name.chars().any(char::is_control) {
        return Err(VaultError::Invalid);
    }
    Ok(name)
}

fn digest(parts: &[&str]) -> String {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    hex::encode(hash.finalize())
}

fn active_key(server: &str) -> String {
    format!("active-{}", digest(&[server]))
}

fn session_key(server: &str, username: &str) -> String {
    format!("session-{}", digest(&[server, username]))
}

fn snapshot_key_slot(slot: &str) -> Result<String, VaultError> {
    let slot = slot.trim();
    if slot.is_empty() || slot.len() > 512 || slot.chars().any(char::is_control) {
        return Err(VaultError::Invalid);
    }
    Ok(format!("snapshot-key-{}", digest(&[slot])))
}

fn decode_snapshot_key(encoded: &str) -> Result<SnapshotKey, VaultError> {
    if encoded.len() != 64 || !encoded.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(VaultError::Invalid);
    }
    let mut bytes: [u8; 32] = hex::decode(encoded)
        .map_err(|_| VaultError::Invalid)?
        .try_into()
        .map_err(|_| VaultError::Invalid)?;
    let key = SnapshotKey::from_bytes(bytes);
    bytes.zeroize();
    Ok(key)
}

fn load_or_create_snapshot_key_from(
    store: &impl Store,
    slot: &str,
) -> Result<SnapshotKey, VaultError> {
    let name = snapshot_key_slot(slot)?;
    if let Some(encoded) = store.get(&name)? {
        return decode_snapshot_key(&encoded);
    }
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| VaultError::Unavailable)?;
    let key = SnapshotKey::from_bytes(bytes);
    let encoded = zeroize::Zeroizing::new(hex::encode(bytes));
    bytes.zeroize();
    store.put(&name, &encoded)?;
    // Detect a lost overwrite/lost write rather than silently continuing with
    // a key different from the one that was persisted.
    if store.get(&name)?.as_deref() != Some(encoded.as_str()) {
        return Err(VaultError::Invalid);
    }
    Ok(key)
}

fn remove_snapshot_key_from(store: &impl Store, slot: &str) -> Result<(), VaultError> {
    store.delete(&snapshot_key_slot(slot)?)
}

fn rotate_snapshot_key_from(store: &impl Store, slot: &str) -> Result<SnapshotKey, VaultError> {
    let name = snapshot_key_slot(slot)?;
    if store.get(&name)?.is_none() {
        return Err(VaultError::Invalid);
    }
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| VaultError::Unavailable)?;
    let key = SnapshotKey::from_bytes(bytes);
    let encoded = zeroize::Zeroizing::new(hex::encode(bytes));
    bytes.zeroize();
    // Replacing the only credential entry removes the old key material. This
    // single-slot write is not crash-atomic; callers must persist the newly
    // encrypted envelope only after obtaining the new key and keep a recovery
    // copy according to policy.
    store.put(&name, &encoded)?;
    if store.get(&name)?.as_deref() != Some(encoded.as_str()) {
        return Err(VaultError::Invalid);
    }
    Ok(key)
}

fn store_session(store: &impl Store, session: &SessionRecord) -> Result<(), VaultError> {
    let server = canonical_origin(&session.server_url)?;
    let username = account(&session.username)?;
    if session.token.is_empty() || session.role.trim().is_empty() {
        return Err(VaultError::Invalid);
    }
    let serialized = serde_json::to_string(session).map_err(|_| VaultError::Invalid)?;
    // Write the secret first. An interrupted write cannot point to a missing
    // new session; the account pointer itself never leaves the OS vault.
    store.put(&session_key(&server, &username), &serialized)?;
    store.put(&active_key(&server), &username)
}

fn restore_session(store: &impl Store, origin: &str) -> Result<Option<SessionRecord>, VaultError> {
    let server = canonical_origin(origin)?;
    let Some(username) = store.get(&active_key(&server))? else {
        return Ok(None);
    };
    let username = account(&username)?;
    let Some(json) = store.get(&session_key(&server, &username))? else {
        return Ok(None);
    };
    let session: SessionRecord = serde_json::from_str(&json).map_err(|_| VaultError::Invalid)?;
    if canonical_origin(&session.server_url)? != server
        || account(&session.username)? != username
        || session.token.is_empty()
        || session.role.trim().is_empty()
    {
        return Err(VaultError::Invalid);
    }
    Ok(Some(session))
}

fn remove_session(store: &impl Store, session: &SessionRecord) -> Result<(), VaultError> {
    let server = canonical_origin(&session.server_url)?;
    let username = account(&session.username)?;
    let active = active_key(&server);
    if store.get(&active)?.as_deref() == Some(username.as_str()) {
        // Remove the pointer first: failure deleting the secret cannot cause
        // a signed-out session to be restored on the next launch.
        store.delete(&active)?;
    }
    store.delete(&session_key(&server, &username))
}

/// Saves the v1 session in the system credential store. Never falls back to a file.
///
/// # Errors
/// The scope is invalid or the OS vault is unavailable.
pub fn save(session: &SessionRecord) -> Result<(), VaultError> {
    store_session(&SystemStore, session)
}

/// Restores the active v1 account for exactly this HTTPS server.
///
/// # Errors
/// The scope or stored value is invalid, or the OS vault is unavailable.
pub fn load(server: &str) -> Result<Option<SessionRecord>, VaultError> {
    restore_session(&SystemStore, server)
}

/// Removes this account and its active pointer, without touching other accounts.
///
/// # Errors
/// The scope is invalid or the OS vault is unavailable.
pub fn remove(session: &SessionRecord) -> Result<(), VaultError> {
    remove_session(&SystemStore, session)
}

/// Load the snapshot key for a non-secret scope label from the OS vault, or
/// create and store a fresh 32-byte key there. The key never goes to a file,
/// log, IPC response or the generic `LocalStore`. The OS vault remains the
/// only persistence layer. Concurrent first creation is not transactionally
/// atomic; the read-back check rejects a lost write but two processes racing
/// on a brand-new slot can still disagree and must be quiesced by the caller.
///
/// # Errors
/// The label is invalid, the OS vault is unavailable, or stored material is
/// malformed or did not persist exactly.
pub fn load_or_create_snapshot_key(slot: &str) -> Result<SnapshotKey, VaultError> {
    load_or_create_snapshot_key_from(&SystemStore, slot)
}

/// Delete one snapshot key slot from the OS vault without touching other slots.
///
/// # Errors
/// The label is invalid or the OS vault is unavailable.
pub fn remove_snapshot_key(slot: &str) -> Result<(), VaultError> {
    remove_snapshot_key_from(&SystemStore, slot)
}

/// Replace an existing snapshot key slot with a fresh random key. The old
/// slot value is overwritten; callers must have re-encrypted every envelope
/// and should persist the new envelope before treating the rotation as
/// durable. Missing slots are rejected instead of silently created.
///
/// # Errors
/// The label is invalid, the slot does not exist, or the OS vault fails or
/// fails to persist exactly.
pub fn rotate_snapshot_key(slot: &str) -> Result<SnapshotKey, VaultError> {
    rotate_snapshot_key_from(&SystemStore, slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    #[test]
    fn existing_vault_key_remains_stable_after_sha_upgrade() {
        assert_eq!(
            active_key("https://example.com"),
            "active-8a2c3bf37594cdd0e218467ebf0444f9645adc720496dd57903cc1bf6e56c3b4"
        );
    }

    #[derive(Default)]
    struct MemoryStore(RefCell<HashMap<String, String>>);
    impl Store for MemoryStore {
        fn get(&self, key: &str) -> Result<Option<String>, VaultError> {
            Ok(self.0.borrow().get(key).cloned())
        }
        fn put(&self, key: &str, value: &str) -> Result<(), VaultError> {
            self.0.borrow_mut().insert(key.into(), value.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), VaultError> {
            self.0.borrow_mut().remove(key);
            Ok(())
        }
    }

    fn session(server: &str, user: &str) -> SessionRecord {
        SessionRecord {
            server_url: server.into(),
            username: user.into(),
            role: "owner".into(),
            display_name: String::new(),
            email: String::new(),
            avatar_url: String::new(),
            token: "fictional-token".into(),
        }
    }

    #[test]
    fn servers_accounts_and_ports_are_isolated() {
        let store = MemoryStore::default();
        let first = session("https://a.example", "Alice");
        let other = session("https://a.example:8443", "Alice");
        let bob = session("https://a.example", "Bob");
        store_session(&store, &first).unwrap();
        store_session(&store, &other).unwrap();
        store_session(&store, &bob).unwrap();
        assert_eq!(
            restore_session(&store, "https://a.example/").unwrap(),
            Some(bob.clone())
        );
        assert_eq!(
            restore_session(&store, "https://a.example:8443").unwrap(),
            Some(other)
        );
        remove_session(&store, &first).unwrap();
        assert_eq!(
            restore_session(&store, "https://a.example").unwrap(),
            Some(bob.clone())
        );
        remove_session(&store, &bob).unwrap();
        assert!(
            restore_session(&store, "https://a.example")
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .0
                .borrow()
                .keys()
                .all(|key| !key.contains("alice") && !key.contains("example"))
        );
    }

    struct DeleteFailure<'a>(&'a MemoryStore);

    impl Store for DeleteFailure<'_> {
        fn get(&self, key: &str) -> Result<Option<String>, VaultError> {
            self.0.get(key)
        }
        fn put(&self, key: &str, value: &str) -> Result<(), VaultError> {
            self.0.put(key, value)
        }
        fn delete(&self, key: &str) -> Result<(), VaultError> {
            if key.starts_with("session-") {
                Err(VaultError::Unavailable)
            } else {
                self.0.delete(key)
            }
        }
    }

    #[test]
    fn failed_secret_deletion_does_not_leave_an_active_pointer() {
        let store = MemoryStore::default();
        let alice = session("https://a.example", "alice");
        store_session(&store, &alice).unwrap();
        assert_eq!(
            remove_session(&DeleteFailure(&store), &alice),
            Err(VaultError::Unavailable)
        );
        assert!(
            restore_session(&store, "https://a.example")
                .unwrap()
                .is_none()
        );
        // A backend error must not leak its details through the public error.
        assert_eq!(format!("{:?}", VaultError::Unavailable), "Unavailable");
    }

    #[test]
    fn rejects_bad_origins_and_tampered_scope() {
        let store = MemoryStore::default();
        let good = session("https://a.example", "alice");
        store_session(&store, &good).unwrap();
        for bad in [
            "http://a.example",
            "https://a.example/path",
            "https://a.example/?q=x",
            "https://user@a.example",
        ] {
            assert_eq!(
                restore_session(&store, bad).err(),
                Some(VaultError::Invalid)
            );
        }
        let other = session("https://elsewhere.example", "alice");
        store
            .put(
                &session_key("https://a.example", "alice"),
                &serde_json::to_string(&other).unwrap(),
            )
            .unwrap();
        assert_eq!(
            restore_session(&store, "https://a.example").err(),
            Some(VaultError::Invalid)
        );
    }

    #[test]
    fn snapshot_key_is_created_once_reloaded_and_removed() {
        let store = MemoryStore::default();
        let first = load_or_create_snapshot_key_from(&store, "preferences-test").unwrap();
        let sealed =
            crate::encrypted_snapshot::seal_preferences_snapshot(&first, b"fixture").unwrap();
        let second = load_or_create_snapshot_key_from(&store, "preferences-test").unwrap();
        assert_eq!(
            crate::encrypted_snapshot::open_preferences_snapshot(&second, sealed.as_bytes())
                .unwrap(),
            b"fixture"
        );
        let other = load_or_create_snapshot_key_from(&store, "preferences-other").unwrap();
        assert_eq!(
            crate::encrypted_snapshot::open_preferences_snapshot(&other, sealed.as_bytes()),
            Err(crate::encrypted_snapshot::SnapshotEnvelopeError::Authentication)
        );
        remove_snapshot_key_from(&store, "preferences-test").unwrap();
        let replacement = load_or_create_snapshot_key_from(&store, "preferences-test").unwrap();
        assert_eq!(
            crate::encrypted_snapshot::open_preferences_snapshot(&replacement, sealed.as_bytes()),
            Err(crate::encrypted_snapshot::SnapshotEnvelopeError::Authentication)
        );
        assert!(
            store
                .0
                .borrow()
                .keys()
                .all(|key| !key.contains("preferences"))
        );
    }

    #[test]
    fn snapshot_key_rejects_malformed_stored_material_and_bad_labels() {
        let store = MemoryStore::default();
        let name = snapshot_key_slot("preferences-test").unwrap();
        store.put(&name, "not-a-key").unwrap();
        assert!(matches!(
            load_or_create_snapshot_key_from(&store, "preferences-test"),
            Err(VaultError::Invalid)
        ));
        for slot in ["", "   ", "line\nbreak"] {
            assert!(matches!(
                load_or_create_snapshot_key_from(&MemoryStore::default(), slot),
                Err(VaultError::Invalid)
            ));
        }
    }

    #[test]
    fn snapshot_rotation_detects_tamper_rejects_old_keys_and_restores_preferences() {
        use crate::encrypted_snapshot::{
            SnapshotEnvelopeError, open_preferences_snapshot, reencrypt_preferences_snapshot,
            seal_preferences_snapshot,
        };
        use crate::local_store::{LocalLanguage, LocalPreferences, LocalStore, LocalTheme};

        let root = std::env::temp_dir().join(format!("atlas-rotation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let expected = LocalPreferences {
            theme: LocalTheme::Dark,
            language: LocalLanguage::English,
            reduced_motion: true,
        };
        let mut local = LocalStore::open(&root.join("encrypted-source.sqlite")).unwrap();
        local.put_preferences(None, &expected).unwrap();
        let plaintext = local.export_display_preferences_snapshot().unwrap();
        drop(local);

        let key_store = MemoryStore::default();
        let old_key = load_or_create_snapshot_key_from(&key_store, "rotation-slot").unwrap();
        let original = seal_preferences_snapshot(&old_key, &plaintext).unwrap();

        let mut tampered = original.as_bytes().to_vec();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(
            open_preferences_snapshot(&old_key, &tampered),
            Err(SnapshotEnvelopeError::Authentication)
        );
        let wrong_key = load_or_create_snapshot_key_from(&key_store, "other-slot").unwrap();
        assert_eq!(
            open_preferences_snapshot(&wrong_key, original.as_bytes()),
            Err(SnapshotEnvelopeError::Authentication)
        );
        assert!(matches!(
            rotate_snapshot_key_from(&key_store, "missing-slot"),
            Err(VaultError::Invalid)
        ));

        let new_key = rotate_snapshot_key_from(&key_store, "rotation-slot").unwrap();
        let rotated =
            reencrypt_preferences_snapshot(&old_key, &new_key, original.as_bytes()).unwrap();
        assert_ne!(rotated.as_bytes(), original.as_bytes());
        assert_eq!(
            open_preferences_snapshot(&old_key, rotated.as_bytes()),
            Err(SnapshotEnvelopeError::Authentication)
        );
        assert_eq!(
            open_preferences_snapshot(&new_key, original.as_bytes()),
            Err(SnapshotEnvelopeError::Authentication)
        );
        let restored_bytes = open_preferences_snapshot(&new_key, rotated.as_bytes()).unwrap();
        let restored = LocalStore::import_display_preferences_snapshot(&restored_bytes).unwrap();
        assert_eq!(restored.get_preferences().unwrap().unwrap().1, expected);
        assert!(restored.check_integrity().is_ok());
        let reloaded = load_or_create_snapshot_key_from(&key_store, "rotation-slot").unwrap();
        assert_eq!(
            open_preferences_snapshot(&reloaded, rotated.as_bytes()).unwrap(),
            plaintext
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
