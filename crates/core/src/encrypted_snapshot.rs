//! Authenticated-envelope groundwork for the strictly allowlisted
//! display-preferences snapshot only.
//!
//! This is not an encrypted `LocalStore`, a full backup format, or an OS-vault
//! integration. `LocalStore::export_display_preferences_snapshot` still
//! produces unencrypted bytes; `UnsupportedEncryptedStore` remains fail-closed.
//! Callers in tests may supply a `SnapshotKey` directly. Production key
//! creation, wrapping in the OS credential vault, rotation and recovery are
//! deliberately not implemented here.

use std::fs::File;
use std::io;

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use zeroize::{Zeroize, Zeroizing};

const MAGIC: [u8; 8] = *b"ATLSNP01";
const FORMAT_VERSION: u8 = 1;
const ALGORITHM_XCHACHA20_POLY1305: u8 = 1;
const CONTENT_DISPLAY_PREFERENCES: u8 = 1;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const HEADER_LEN: usize = MAGIC.len() + 1 + 1 + 1 + NONCE_LEN;

/// Mirror of `local_store`'s display-preferences snapshot limit. The envelope
/// rejects larger plaintexts before allocating ciphertext.
pub const MAX_PREFERENCES_PLAINTEXT_BYTES: usize = 1024 * 1024;

/// An in-memory key for the snapshot envelope. It intentionally has no
/// `Serialize`, `Clone` or field accessors and is zeroized on drop.
pub struct SnapshotKey([u8; 32]);

impl SnapshotKey {
    /// Construct a key from raw bytes. Tests and a future OS-vault adapter are
    /// the only intended callers; this does not store or derive the key.
    #[must_use]
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }
}

impl Drop for SnapshotKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl std::fmt::Debug for SnapshotKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SnapshotKey(..)")
    }
}

/// Errors intentionally contain no key, plaintext, nonce or path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SnapshotEnvelopeError {
    /// The envelope is truncated, has the wrong magic/algorithm/kind, or is
    /// otherwise structurally invalid.
    #[error("snapshot envelope is malformed")]
    Malformed,
    /// The envelope version is newer or otherwise unsupported.
    #[error("snapshot envelope version is not supported")]
    UnsupportedVersion,
    /// The plaintext or ciphertext exceeds the bounded payload limit.
    #[error("snapshot envelope is too large")]
    TooLarge,
    /// The authentication tag did not verify for this key and header.
    #[error("snapshot authentication failed")]
    Authentication,
    /// Encryption could not be completed.
    #[error("snapshot encryption failed")]
    Encryption,
    /// OS randomness was unavailable for a fresh nonce.
    #[error("snapshot randomness is unavailable")]
    Randomness,
}

/// A versioned XChaCha20-Poly1305 envelope. The header is authenticated as
/// associated data, so changing version, algorithm, kind or nonce breaks
/// decryption. A fresh 24-byte nonce is generated for every sealed snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedPreferencesSnapshot(Vec<u8>);

impl SealedPreferencesSnapshot {
    /// Encoded envelope bytes for a future protected file writer.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

impl From<SealedPreferencesSnapshot> for Vec<u8> {
    fn from(snapshot: SealedPreferencesSnapshot) -> Self {
        snapshot.0
    }
}

/// Seal the bytes produced by `LocalStore::export_display_preferences_snapshot`.
/// The caller must still provide a protected destination and key management.
///
/// # Errors
/// The plaintext is over the limit, encryption fails, or randomness is absent.
pub fn seal_preferences_snapshot(
    key: &SnapshotKey,
    plaintext: &[u8],
) -> Result<SealedPreferencesSnapshot, SnapshotEnvelopeError> {
    if plaintext.len() > MAX_PREFERENCES_PLAINTEXT_BYTES {
        return Err(SnapshotEnvelopeError::TooLarge);
    }
    let mut nonce = [0_u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| SnapshotEnvelopeError::Randomness)?;
    let mut header = [0_u8; HEADER_LEN];
    header[..MAGIC.len()].copy_from_slice(&MAGIC);
    header[MAGIC.len()] = FORMAT_VERSION;
    header[MAGIC.len() + 1] = ALGORITHM_XCHACHA20_POLY1305;
    header[MAGIC.len() + 2] = CONTENT_DISPLAY_PREFERENCES;
    header[MAGIC.len() + 3..].copy_from_slice(&nonce);

    let cipher = XChaCha20Poly1305::new(Key::from_slice(&key.0));
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: &header,
            },
        )
        .map_err(|_| SnapshotEnvelopeError::Encryption)?;
    let mut envelope = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    envelope.extend_from_slice(&header);
    envelope.extend_from_slice(&ciphertext);
    Ok(SealedPreferencesSnapshot(envelope))
}

/// Authenticate and decrypt a display-preferences snapshot envelope. The
/// caller still needs to feed the plaintext to the strict snapshot importer.
///
/// # Errors
/// The envelope is malformed, from an unsupported version, too large, or does
/// not authenticate for this key.
pub fn open_preferences_snapshot(
    key: &SnapshotKey,
    envelope: &[u8],
) -> Result<Vec<u8>, SnapshotEnvelopeError> {
    let maximum = HEADER_LEN
        .saturating_add(MAX_PREFERENCES_PLAINTEXT_BYTES)
        .saturating_add(TAG_LEN);
    if envelope.len() > maximum {
        return Err(SnapshotEnvelopeError::TooLarge);
    }
    if envelope.len() < HEADER_LEN + TAG_LEN {
        return Err(SnapshotEnvelopeError::Malformed);
    }
    if envelope[..MAGIC.len()] != MAGIC {
        return Err(SnapshotEnvelopeError::Malformed);
    }
    if envelope[MAGIC.len()] != FORMAT_VERSION {
        return Err(SnapshotEnvelopeError::UnsupportedVersion);
    }
    if envelope[MAGIC.len() + 1] != ALGORITHM_XCHACHA20_POLY1305
        || envelope[MAGIC.len() + 2] != CONTENT_DISPLAY_PREFERENCES
    {
        return Err(SnapshotEnvelopeError::Malformed);
    }
    let header = &envelope[..HEADER_LEN];
    let nonce = &header[MAGIC.len() + 3..HEADER_LEN];
    let ciphertext = &envelope[HEADER_LEN..];
    if ciphertext.len().saturating_sub(TAG_LEN) > MAX_PREFERENCES_PLAINTEXT_BYTES {
        return Err(SnapshotEnvelopeError::TooLarge);
    }
    let cipher = XChaCha20Poly1305::new(Key::from_slice(&key.0));
    cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: ciphertext,
                aad: header,
            },
        )
        .map_err(|_| SnapshotEnvelopeError::Authentication)
}

/// Re-encrypt a validated display-preferences envelope under a new key.
/// The decrypted intermediate is zeroized. The caller is responsible for
/// persisting the rotated envelope before removing or overwriting the old key.
///
/// # Errors
/// The old envelope does not authenticate with `old_key`, or sealing with
/// `new_key` fails.
pub fn reencrypt_preferences_snapshot(
    old_key: &SnapshotKey,
    new_key: &SnapshotKey,
    envelope: &[u8],
) -> Result<SealedPreferencesSnapshot, SnapshotEnvelopeError> {
    let plaintext = Zeroizing::new(open_preferences_snapshot(old_key, envelope)?);
    seal_preferences_snapshot(new_key, plaintext.as_slice())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
const SNAPSHOT_FILE_NAME: &str = "atlas-preferences.atlasenc";

/// Exclusively create the fixed-name snapshot file beside an already-open
/// owner-only directory, write only a sealed envelope, then verify its mode.
///
/// Linux and macOS require a caller-owned 0700 directory handle and create a
/// 0600 file with `openat(O_EXCL|O_NOFOLLOW)`; macOS also rejects extended ACLs.
/// Windows returns `Unsupported` until an explicit DACL implementation exists.
/// This is isolated groundwork, not wired to the application or a backup
/// lifecycle. It does not create directories, write SQLite sidecars or make
/// plaintext local storage safe.
///
/// # Errors
/// The directory is not private, the target exists or is a link, or an I/O or
/// unsupported-platform error occurs. A partial ciphertext file is removed on
/// a reported write failure.
pub fn write_new_preferences_snapshot_file(
    directory: &File,
    snapshot: &SealedPreferencesSnapshot,
) -> io::Result<()> {
    write_impl(directory, snapshot.as_bytes())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn write_impl(directory: &File, sealed: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    crate::private_sqlite_file::verify_private_directory(directory)?;
    let fd = rustix::fs::openat(
        directory,
        SNAPSHOT_FILE_NAME,
        rustix::fs::OFlags::WRONLY
            | rustix::fs::OFlags::CREATE
            | rustix::fs::OFlags::EXCL
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from_raw_mode(0o600),
    )?;
    let mut file = File::from(fd);
    #[cfg(target_os = "macos")]
    let acl_error = crate::private_sqlite_file::reject_extended_acl(&file).err();
    #[cfg(target_os = "macos")]
    if let Some(error) = acl_error {
        let _ = rustix::fs::unlinkat(directory, SNAPSHOT_FILE_NAME, rustix::fs::AtFlags::empty());
        return Err(error);
    }
    let result = (|| -> io::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(sealed)?;
        file.sync_all()?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.uid() != rustix::process::geteuid().as_raw()
            || meta.mode() & 0o7777 != 0o600
            || meta.nlink() != 1
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private snapshot verification failed",
            ));
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = rustix::fs::unlinkat(directory, SNAPSHOT_FILE_NAME, rustix::fs::AtFlags::empty());
    }
    result
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn write_impl(_directory: &File, _sealed: &[u8]) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "private snapshot file creation is not implemented on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random_key() -> SnapshotKey {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).expect("OS randomness for test key");
        SnapshotKey::from_bytes(bytes)
    }

    fn sealed() -> SealedPreferencesSnapshot {
        seal_preferences_snapshot(&random_key(), b"sealed fixture").unwrap()
    }

    #[test]
    fn sealed_snapshot_round_trips_and_uses_a_fresh_nonce() {
        let plaintext = b"strictly allowlisted preferences snapshot fixture";
        let key = random_key();
        let sealed = seal_preferences_snapshot(&key, plaintext).unwrap();
        assert_eq!(
            open_preferences_snapshot(&key, sealed.as_bytes()).unwrap(),
            plaintext
        );
        let second = seal_preferences_snapshot(&key, plaintext).unwrap();
        assert_ne!(sealed, second);
        assert_ne!(&sealed.as_bytes()[..MAGIC.len()], &plaintext[..MAGIC.len()]);
    }

    #[test]
    fn tampered_header_ciphertext_and_wrong_key_are_rejected() {
        let key = random_key();
        let sealed = seal_preferences_snapshot(&key, b"fixture").unwrap();
        let mut wrong_bytes = key.0;
        wrong_bytes[0] ^= 1;
        assert_eq!(
            open_preferences_snapshot(&SnapshotKey::from_bytes(wrong_bytes), sealed.as_bytes()),
            Err(SnapshotEnvelopeError::Authentication)
        );
        for index in [MAGIC.len(), MAGIC.len() + 1, MAGIC.len() + 2] {
            let mut tampered = sealed.as_bytes().to_vec();
            tampered[index] ^= 1;
            assert!(open_preferences_snapshot(&key, &tampered).is_err());
        }
        let mut tampered = sealed.as_bytes().to_vec();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(
            open_preferences_snapshot(&key, &tampered),
            Err(SnapshotEnvelopeError::Authentication)
        );
        let mut tampered = sealed.as_bytes().to_vec();
        tampered[MAGIC.len() + 3] ^= 1;
        assert_eq!(
            open_preferences_snapshot(&key, &tampered),
            Err(SnapshotEnvelopeError::Authentication)
        );
    }

    #[test]
    fn malformed_future_and_oversized_envelopes_fail_closed() {
        let key = random_key();
        assert_eq!(
            open_preferences_snapshot(&key, b"short"),
            Err(SnapshotEnvelopeError::Malformed)
        );
        let sealed = seal_preferences_snapshot(&key, b"fixture").unwrap();
        let mut future = sealed.as_bytes().to_vec();
        future[MAGIC.len()] = FORMAT_VERSION.saturating_add(1);
        assert_eq!(
            open_preferences_snapshot(&key, &future),
            Err(SnapshotEnvelopeError::UnsupportedVersion)
        );
        let mut bad_magic = sealed.as_bytes().to_vec();
        bad_magic[0] ^= 1;
        assert_eq!(
            open_preferences_snapshot(&key, &bad_magic),
            Err(SnapshotEnvelopeError::Malformed)
        );
        assert_eq!(
            seal_preferences_snapshot(&key, &vec![0; MAX_PREFERENCES_PLAINTEXT_BYTES + 1]),
            Err(SnapshotEnvelopeError::TooLarge)
        );
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    mod private_file_tests {
        use super::*;
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        fn test_directory() -> (std::path::PathBuf, File) {
            let root = std::env::temp_dir()
                .join(format!("atlas-sealed-snapshot-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&root).unwrap();
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
            let directory = File::open(&root).unwrap();
            (root, directory)
        }

        #[test]
        fn writes_sealed_bytes_once_with_owner_only_permissions() {
            let (root, directory) = test_directory();
            let snapshot = sealed();
            write_new_preferences_snapshot_file(&directory, &snapshot).unwrap();
            let path = root.join(SNAPSHOT_FILE_NAME);
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(meta.mode() & 0o7777, 0o600);
            assert_eq!(meta.nlink(), 1);
            assert_eq!(std::fs::read(&path).unwrap(), snapshot.as_bytes());
            assert_eq!(
                write_new_preferences_snapshot_file(&directory, &snapshot)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
            assert_eq!(std::fs::read(&path).unwrap(), snapshot.as_bytes());
            drop(directory);
            std::fs::remove_dir_all(root).unwrap();
        }

        #[test]
        fn rejects_insecure_directory_and_existing_link_without_touching_target() {
            let (root, directory) = test_directory();
            let target = root.join("target");
            std::fs::write(&target, b"untouched").unwrap();
            symlink(&target, root.join(SNAPSHOT_FILE_NAME)).unwrap();
            assert!(write_new_preferences_snapshot_file(&directory, &sealed()).is_err());
            assert_eq!(std::fs::read(&target).unwrap(), b"untouched");
            std::fs::remove_file(root.join(SNAPSHOT_FILE_NAME)).unwrap();
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(
                write_new_preferences_snapshot_file(&directory, &sealed())
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::PermissionDenied
            );
            assert!(!root.join(SNAPSHOT_FILE_NAME).exists());
            drop(directory);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn private_snapshot_file_writer_fails_closed_on_unsupported_platforms() {
        let file = File::open(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(
            write_new_preferences_snapshot_file(&file, &sealed())
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
}
