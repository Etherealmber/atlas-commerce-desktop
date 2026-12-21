//! Isolated primitives for securely creating empty SQLite-related files.
//!
//! This module is not used by `LocalStore`, SQLite, backup or application
//! startup. It does not secure files subsequently created by SQLite itself.
//! The database remains unencrypted and unsuitable for credentials.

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

#[cfg(target_os = "linux")]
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
/// Linux checks that the opened directory is owned by the effective user and
/// has mode 0700, then uses `openat` with `O_EXCL` and `O_NOFOLLOW`, without a
/// process-wide umask change. The caller must maintain exclusive control of the
/// directory and its handle. This does not validate how the handle was opened,
/// protect against the same user or privileged processes, secure SQLite-created
/// sidecars, enforce encryption, or make the local store production-ready.
/// Unsupported platforms fail closed until their ACL behavior is implemented.
pub fn create_empty_private_file(directory: &File, kind: SqliteFile) -> io::Result<File> {
    create_impl(directory, kind)
}

#[cfg(target_os = "linux")]
fn create_impl(directory: &File, kind: SqliteFile) -> io::Result<File> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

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

#[cfg(not(target_os = "linux"))]
fn create_impl(_directory: &File, _kind: SqliteFile) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "private SQLite file creation is not implemented on this platform",
    ))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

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

#[cfg(all(test, not(target_os = "linux")))]
mod tests {
    use super::*;

    #[test]
    fn unsupported_platforms_fail_closed() {
        let directory = File::open(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(
            create_empty_private_file(&directory, SqliteFile::Database)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Unsupported
        );
    }
}
