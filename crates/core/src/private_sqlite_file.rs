//! Isolated primitives for securely creating empty SQLite-related files.
//!
//! This module is not used by `LocalStore`, SQLite, backup or application
//! startup. It does not secure files subsequently created by SQLite itself.
//! The database remains unencrypted and unsuitable for credentials.
//!
//! Windows remains a deliberate typed `io::ErrorKind::Unsupported` fail-closed
//! path. Owner-only protection there requires Win32 not exposed by std:
//! `CreateFileW` with reparse-point flags, `GetTokenInformation(TokenUser)` for
//! the current SID, an explicit DACL built with `SetEntriesInAclW` (current
//! user only, protected from inheritance) and `SetSecurityInfo` with
//! `PROTECTED_DACL_SECURITY_INFORMATION`. The crate has no reviewed Windows
//! ACL helper and the Windows CI runner cannot validate privilege/ACL edge
//! cases here yet, so it never falls back to a default ACL or `chmod`-style
//! approximation.

use std::fs::File;
use std::io;

/// Fixed names under an already-open private directory. Sidecars must not be
/// precreated for a live SQLite database; SQLite manages their lifecycle.
#[derive(Debug, Clone, Copy)]
pub enum SqliteFile {
    Database,
    RollbackJournal,
    Wal,
    SharedMemory,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl SqliteFile {
    fn name(self) -> &'static str {
        match self {
            Self::Database => "atlas.sqlite",
            Self::RollbackJournal => "atlas.sqlite-journal",
            Self::Wal => "atlas.sqlite-wal",
            Self::SharedMemory => "atlas.sqlite-shm",
        }
    }
}

/// Exclusively create an empty owner-only file relative to a trusted directory
/// handle. Existing files and symlinks are rejected, never opened or modified.
///
/// Linux and macOS check that the opened directory is owned by the effective user and
/// has mode 0700, then uses `openat` with `O_EXCL` and `O_NOFOLLOW`, without a
/// process-wide umask change. On macOS, extended ACLs on the directory and
/// created file are rejected. The caller must maintain exclusive control of the
/// directory and its handle. This does not validate how the handle was opened,
/// protect against the same user or privileged processes, secure SQLite-created
/// sidecars, enforce encryption, or make the local store production-ready.
/// Unsupported platforms fail closed until their ACL behavior is implemented.
pub fn create_empty_private_file(directory: &File, kind: SqliteFile) -> io::Result<File> {
    create_impl(directory, kind)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn create_impl(directory: &File, kind: SqliteFile) -> io::Result<File> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    verify_private_directory(directory)?;
    let fd = rustix::fs::openat(
        directory,
        kind.name(),
        rustix::fs::OFlags::RDWR
            | rustix::fs::OFlags::CREATE
            | rustix::fs::OFlags::EXCL
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::from_raw_mode(0o600),
    )?;
    let file = File::from(fd);
    #[cfg(target_os = "macos")]
    reject_extended_acl(&file)?;
    // An unusually restrictive umask may have removed owner bits. Changing
    // permissions via the file descriptor never follows a path or symlink.
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file verification failed",
        ));
    }
    Ok(file)
}

/// Verify that an already-opened directory handle is owner-only on Unix.
/// This does not prove how the path was opened or protect against races or
/// same-user processes; callers must own the directory exclusively.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn verify_private_directory(directory: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let meta = directory.metadata()?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o700
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private directory required",
        ));
    }
    #[cfg(target_os = "macos")]
    reject_extended_acl(directory)?;
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn reject_extended_acl(file: &File) -> io::Result<()> {
    use std::ffi::{c_int, c_void};
    use std::os::fd::AsRawFd;

    // Darwin's sys/acl.h defines ACL_TYPE_EXTENDED as 0x100. Access is by
    // descriptor, so a path replacement cannot redirect the ACL check.
    unsafe extern "C" {
        fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> c_int;
    }
    // SAFETY: the File owns a live descriptor; 0x100 is ACL_TYPE_EXTENDED.
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) };
    if acl.is_null() {
        let error = io::Error::last_os_error();
        // Darwin returns ENOENT for an existing object without an ACL. All
        // other errors, including unsupported ACL retrieval, fail closed.
        return if error.raw_os_error() == Some(rustix::io::Errno::NOENT.raw_os_error()) {
            Ok(())
        } else {
            Err(error)
        };
    }
    // SAFETY: a non-null ACL from acl_get_fd_np is released exactly once.
    unsafe { acl_free(acl) };
    // Reject even an empty explicit ACL: don't guess its future semantics.
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "extended ACL not permitted",
    ))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn create_impl(_directory: &File, _kind: SqliteFile) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "private SQLite file creation is not implemented on this platform",
    ))
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_extended_acls_on_directory_and_file() {
        let root = std::env::temp_dir().join(format!("atlas-acl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let directory = File::open(&root).unwrap();
        let uid = rustix::process::geteuid().as_raw().to_string();
        let entry =
            exacl::AclEntry::allow_user(&uid, exacl::Perm::READ, Some(exacl::Flag::FILE_INHERIT));
        exacl::setfacl(&[&root], &[entry], None).unwrap();
        assert_eq!(
            create_empty_private_file(&directory, SqliteFile::Database)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(!root.join("atlas.sqlite").exists());
        assert!(
            std::process::Command::new("chmod")
                .arg("-N")
                .arg(&root)
                .status()
                .unwrap()
                .success()
        );
        let file = create_empty_private_file(&directory, SqliteFile::Database).unwrap();
        let entry = exacl::AclEntry::allow_user(&uid, exacl::Perm::READ, None);
        exacl::setfacl(&[root.join("atlas.sqlite")], &[entry], None).unwrap();
        assert_eq!(
            reject_extended_acl(&file).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        drop(file);
        drop(directory);
        std::fs::remove_dir_all(root).unwrap();
    }

    // Test-only harness: the test exclusively owns its random temporary
    // directory. Path checks followed by SQLite's path-based open are NOT
    // race-safe and must never be used as an application startup boundary.
    fn initialize_test_store(root: &std::path::Path) -> io::Result<()> {
        let directory = File::open(root)?;
        for kind in [
            SqliteFile::RollbackJournal,
            SqliteFile::Wal,
            SqliteFile::SharedMemory,
        ] {
            match std::fs::symlink_metadata(root.join(kind.name())) {
                Ok(_) => {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "sidecar exists",
                    ));
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let database = create_empty_private_file(&directory, SqliteFile::Database)?;
        drop(database);
        let store = crate::local_store::LocalStore::open(&root.join(SqliteFile::Database.name()))
            .map_err(io::Error::other)?;
        store.check_integrity().map_err(io::Error::other)?;
        Ok(())
    }

    fn test_root() -> std::path::PathBuf {
        let root =
            std::env::temp_dir().join(format!("atlas-sqlite-harness-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        root
    }

    fn assert_test_file_private(path: &std::path::Path) {
        let file = File::open(path).unwrap();
        let meta = file.metadata().unwrap();
        assert!(meta.is_file());
        assert_eq!(meta.uid(), rustix::process::geteuid().as_raw());
        assert_eq!(meta.mode() & 0o7777, 0o600);
        assert_eq!(meta.nlink(), 1);
        #[cfg(target_os = "macos")]
        reject_extended_acl(&file).unwrap();
    }

    #[test]
    fn controlled_sqlite_harness_observes_wal_shm_and_rollback_journal() {
        for wal in [false, true] {
            let root = test_root();
            initialize_test_store(&root).unwrap();
            let database = root.join(SqliteFile::Database.name());
            assert_test_file_private(&database);
            let connection = rusqlite::Connection::open_with_flags(
                &database,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
            )
            .unwrap();
            if wal {
                let mode: String = connection
                    .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
                    .unwrap();
                assert_eq!(mode, "wal");
            }
            connection.execute_batch("BEGIN IMMEDIATE; INSERT INTO local_records(kind,record_id,revision,document) VALUES('test','fixture',1,'{}');").unwrap();
            if wal {
                assert_test_file_private(&root.join(SqliteFile::Wal.name()));
                assert_test_file_private(&root.join(SqliteFile::SharedMemory.name()));
            } else {
                assert_test_file_private(&root.join(SqliteFile::RollbackJournal.name()));
            }
            connection.execute_batch("ROLLBACK").unwrap();
            let count: i64 = connection
                .query_row("SELECT count(*) FROM local_records", [], |row| row.get(0))
                .unwrap();
            assert_eq!(count, 0);
            drop(connection);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn controlled_sqlite_harness_rejects_existing_names_before_opening() {
        for kind in [
            SqliteFile::Database,
            SqliteFile::RollbackJournal,
            SqliteFile::Wal,
            SqliteFile::SharedMemory,
        ] {
            for link in [false, true] {
                let root = test_root();
                let target = root.join("target");
                std::fs::write(&target, b"unchanged").unwrap();
                let path = root.join(kind.name());
                if link {
                    symlink(&target, &path).unwrap();
                } else {
                    std::fs::write(&path, b"existing").unwrap();
                }
                assert!(initialize_test_store(&root).is_err());
                assert_eq!(std::fs::read(&target).unwrap(), b"unchanged");
                if !matches!(kind, SqliteFile::Database) {
                    assert!(!root.join(SqliteFile::Database.name()).exists());
                }
                std::fs::remove_dir_all(root).unwrap();
            }
        }
    }

    #[test]
    fn each_fixed_name_rejects_existing_links_without_touching_target() {
        use std::io::Read;

        let root = std::env::temp_dir().join(format!("atlas-link-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let target = root.join("unrelated-target");
        std::fs::write(&target, b"untouched fixture").unwrap();
        let directory = File::open(&root).unwrap();
        for kind in [
            SqliteFile::Database,
            SqliteFile::RollbackJournal,
            SqliteFile::Wal,
            SqliteFile::SharedMemory,
        ] {
            let path = root.join(kind.name());
            symlink(&target, &path).unwrap();
            assert!(create_empty_private_file(&directory, kind).is_err());
            assert!(
                std::fs::symlink_metadata(&path)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            std::fs::remove_file(&path).unwrap();
            std::fs::hard_link(&target, &path).unwrap();
            assert!(create_empty_private_file(&directory, kind).is_err());
            assert_eq!(std::fs::metadata(&target).unwrap().nlink(), 2);
            std::fs::remove_file(&path).unwrap();
            let mut bytes = Vec::new();
            File::open(&target)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            assert_eq!(bytes, b"untouched fixture");
        }
        drop(directory);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_fixed_files_private_and_refuses_existing_or_unsafe_paths() {
        let root = std::env::temp_dir().join(format!("atlas-private-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let directory = File::open(&root).unwrap();
        for kind in [
            SqliteFile::Database,
            SqliteFile::RollbackJournal,
            SqliteFile::Wal,
            SqliteFile::SharedMemory,
        ] {
            let file = create_empty_private_file(&directory, kind).unwrap();
            let metadata = file.metadata().unwrap();
            assert_eq!(metadata.mode() & 0o7777, 0o600);
            assert_eq!(metadata.nlink(), 1);
            assert_eq!(metadata.len(), 0);
            assert_eq!(
                create_empty_private_file(&directory, kind)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::AlreadyExists
            );
        }
        std::fs::remove_file(root.join("atlas.sqlite-wal")).unwrap();
        symlink(root.join("atlas.sqlite"), root.join("atlas.sqlite-wal")).unwrap();
        assert!(create_empty_private_file(&directory, SqliteFile::Wal).is_err());
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(
            create_empty_private_file(&directory, SqliteFile::Wal)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        drop(directory);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(all(test, not(any(target_os = "linux", target_os = "macos"))))]
mod tests {
    use super::*;

    #[test]
    fn unsupported_platforms_fail_closed() {
        let directory = File::open(std::env::current_exe().unwrap()).unwrap();
        for kind in [
            SqliteFile::Database,
            SqliteFile::RollbackJournal,
            SqliteFile::Wal,
            SqliteFile::SharedMemory,
        ] {
            assert_eq!(
                create_empty_private_file(&directory, kind)
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::Unsupported
            );
        }
    }
}
