//! Fail-closed interface for a future encrypted local store.
//!
//! No cipher, vault access, filesystem access or credential storage is
//! implemented here. The existing plaintext `local_store` remains separate.

use std::path::Path;

/// An opaque future OS-vault key handle. It exposes no key bytes.
/// Actual vault integration and handle semantics have not been designed.
pub trait VaultKeyHandle {}

/// Source of a vault-backed key handle; implementations must never persist
/// key material in the database or expose it to the frontend.
pub trait VaultKeyProvider {
    /// Obtain a handle to a key in the OS vault.
    fn open_key(&self) -> Result<Box<dyn VaultKeyHandle>, EncryptedStoreError>;
}

/// Errors intentionally contain no paths, key material or backend details.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EncryptedStoreError {
    /// No encrypted storage implementation is available.
    #[error("encrypted storage is not implemented")]
    Unsupported,
}

/// Interface for opening encrypted business storage, not a credential vault.
/// The concrete session type deliberately has no operations yet.
pub trait EncryptedStoreBackend {
    /// Session type returned after a successful authenticated open.
    type Session;

    /// Open without ever falling back to an unencrypted store.
    fn open(
        &self,
        path: &Path,
        vault: &dyn VaultKeyProvider,
    ) -> Result<Self::Session, EncryptedStoreError>;
}

/// A backend which always fails before opening a file or requesting a key.
pub struct UnsupportedEncryptedStore;

impl EncryptedStoreBackend for UnsupportedEncryptedStore {
    type Session = std::convert::Infallible;

    fn open(
        &self,
        _path: &Path,
        _vault: &dyn VaultKeyProvider,
    ) -> Result<Self::Session, EncryptedStoreError> {
        Err(EncryptedStoreError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct Probe(Cell<bool>);
    impl VaultKeyProvider for Probe {
        fn open_key(&self) -> Result<Box<dyn VaultKeyHandle>, EncryptedStoreError> {
            self.0.set(true);
            Err(EncryptedStoreError::Unsupported)
        }
    }

    #[test]
    fn unsupported_backend_never_opens_files_or_requests_a_key() {
        let dir =
            std::env::temp_dir().join(format!("atlas-encrypted-boundary-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("store.sqlite");
        let vault = Probe(Cell::new(false));
        assert_eq!(
            UnsupportedEncryptedStore.open(&path, &vault),
            Err(EncryptedStoreError::Unsupported)
        );
        assert!(!path.exists());
        std::fs::write(&path, b"existing fixture").unwrap();
        assert_eq!(
            UnsupportedEncryptedStore.open(&path, &vault),
            Err(EncryptedStoreError::Unsupported)
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"existing fixture");
        assert!(!vault.0.get());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
