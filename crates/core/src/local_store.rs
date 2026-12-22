//! Transactional local records and an immutable mutation journal.
//!
//! This is a storage primitive, not a sync implementation. In particular it
//! never contacts a server or assumes that a server accepts idempotency keys.
//! The SQLite file is **not encrypted**: callers must not store credentials in
//! it, and must provide OS-level protection for business data. Session secrets
//! remain in the system vault.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;

const SCHEMA_VERSION: i64 = 1;
const MAX_DOCUMENT_BYTES: usize = 1024 * 1024;
const MAX_PREFERENCES_SNAPSHOT_BYTES: usize = 1024 * 1024;
const PREFERENCES_SNAPSHOT_TABLE: &str = "CREATE TABLE display_preferences (
                singleton INTEGER PRIMARY KEY CHECK(singleton = 1),
                theme TEXT NOT NULL CHECK(theme IN ('system', 'light', 'dark')),
                language TEXT NOT NULL CHECK(language IN ('fr', 'en')),
                reduced_motion INTEGER NOT NULL CHECK(reduced_motion IN (0, 1))
            )";

/// Errors deliberately distinguish local edit conflicts from storage errors.
#[derive(Debug, Error)]
pub enum StoreError {
    /// The file uses a schema newer than this binary understands.
    #[error("Unsupported local database version: {0}")]
    NewerSchema(i64),
    /// The supplied key or JSON document is invalid or too large.
    #[error("Invalid local record")]
    InvalidRecord,
    /// The caller edited an obsolete revision, or a record already exists.
    #[error("Local record revision conflict")]
    Conflict,
    /// SQLite reported a structural or constraint integrity failure.
    #[error("Local database integrity check failed")]
    Integrity,
    /// The bounded in-memory snapshot could not complete immediately.
    #[error("Local snapshot could not complete")]
    SnapshotIncomplete,
    /// SQLite could not complete the operation.
    #[error("Local database error")]
    Database(#[from] rusqlite::Error),
}

/// A minimal, validated product draft for future local CRUD integration.
/// Prices use integer minor currency units, never floating-point arithmetic.
/// This type does not yet define inventory, tax, sync or server mapping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalProduct {
    pub name: String,
    pub price_minor: i64,
    pub currency: String,
}

impl LocalProduct {
    /// Validate the local draft before storing it.
    pub fn validate(&self) -> Result<(), StoreError> {
        if self.name.trim().is_empty()
            || self.name.len() > 256
            || self.name.chars().any(char::is_control)
            || self.price_minor < 0
            || self.currency.len() != 3
            || !self.currency.bytes().all(|byte| byte.is_ascii_uppercase())
        {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

/// A minimal client draft for future local CRUD integration.
/// It has no credentials, contact details, server mapping or sync semantics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalClient {
    pub name: String,
}

impl LocalClient {
    /// Validate the local draft before storage.
    pub fn validate(&self) -> Result<(), StoreError> {
        if self.name.trim().is_empty()
            || self.name.len() > 256
            || self.name.chars().any(char::is_control)
        {
            return Err(StoreError::InvalidRecord);
        }
        Ok(())
    }
}

/// Theme choices supported by the experimental local preferences draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalTheme {
    System,
    Light,
    Dark,
}

/// Languages supported by the experimental local preferences draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LocalLanguage {
    #[serde(rename = "fr")]
    French,
    #[serde(rename = "en")]
    English,
}

/// Non-secret display preferences, not connected to live application settings.
/// This draft does not define roles, permissions, account state or sync policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalPreferences {
    pub theme: LocalTheme,
    pub language: LocalLanguage,
    pub reduced_motion: bool,
}

/// A locally stored record. A tombstone has no document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalRecord {
    pub kind: String,
    pub id: String,
    pub revision: i64,
    pub document: Option<String>,
}

/// A durable journal entry. Its key is generated once, at commit time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalEntry {
    pub sequence: i64,
    pub idempotency_key: String,
    pub kind: String,
    pub record_id: String,
    pub revision: i64,
    pub document: Option<String>,
}

/// Owns one SQLite connection. Open and operate off the UI thread.
pub struct LocalStore {
    connection: Connection,
}

impl LocalStore {
    /// Open the explicitly chosen file and migrate it before returning.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        Self::initialize(Connection::open(path)?)
    }

    fn initialize(mut connection: Connection) -> Result<Self, StoreError> {
        connection.busy_timeout(Duration::from_secs(5))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let tx = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > SCHEMA_VERSION {
            return Err(StoreError::NewerSchema(version));
        }
        if version == 0 {
            tx.execute_batch(
                "CREATE TABLE local_records (
                    kind TEXT NOT NULL, record_id TEXT NOT NULL,
                    revision INTEGER NOT NULL CHECK(revision > 0), document TEXT,
                    PRIMARY KEY (kind, record_id)
                );
                CREATE TABLE mutation_journal (
                    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
                    idempotency_key TEXT NOT NULL UNIQUE,
                    kind TEXT NOT NULL, record_id TEXT NOT NULL,
                    revision INTEGER NOT NULL, document TEXT,
                    UNIQUE(kind, record_id, revision)
                );
                CREATE TRIGGER journal_no_update BEFORE UPDATE ON mutation_journal
                    BEGIN SELECT RAISE(ABORT, 'journal is append-only'); END;
                CREATE TRIGGER journal_no_delete BEFORE DELETE ON mutation_journal
                    BEGIN SELECT RAISE(ABORT, 'journal is append-only'); END;
                PRAGMA user_version = 1;",
            )?;
        }
        tx.commit()?;
        Ok(Self { connection })
    }

    /// Ask SQLite to check structural and constraint integrity.
    ///
    /// This is not authentication, schema validation, credential exclusion,
    /// or proof that an untrusted database is safe to restore. It does not
    /// implement backup or establish that file permissions are secure.
    pub fn check_integrity(&self) -> Result<(), StoreError> {
        let result: String = self
            .connection
            .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        if result == "ok" {
            Ok(())
        } else {
            Err(StoreError::Integrity)
        }
    }

    /// Read a record, including tombstones, without performing network access.
    pub fn get(&self, kind: &str, id: &str) -> Result<Option<LocalRecord>, StoreError> {
        validate_key(kind, id)?;
        self.connection
            .query_row(
                "SELECT revision, document FROM local_records WHERE kind = ?1 AND record_id = ?2",
                params![kind, id],
                |row| {
                    Ok(LocalRecord {
                        kind: kind.into(),
                        id: id.into(),
                        revision: row.get(0)?,
                        document: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Atomically commit a record and its journal entry. `expected_revision`
    /// is `None` for creation and `Some` for updates or deletion. A `None`
    /// document writes a tombstone, preserving deletion across restarts.
    ///
    /// An advisory denylist rejects obvious credential-shaped object keys and
    /// record kinds. It cannot detect secrets in arbitrary values, names,
    /// encodings, unknown field names, historical rows or the existing journal.
    /// Never use this plaintext store for credentials, even when accepted.
    pub fn put(
        &mut self,
        kind: &str,
        id: &str,
        expected_revision: Option<i64>,
        document: Option<&str>,
    ) -> Result<LocalRecord, StoreError> {
        validate_key(kind, id)?;
        if let Some(value) = document {
            if value.len() > MAX_DOCUMENT_BYTES || credential_shaped_key(kind) {
                return Err(StoreError::InvalidRecord);
            }
            let parsed = serde_json::from_str::<serde_json::Value>(value)
                .map_err(|_| StoreError::InvalidRecord)?;
            if contains_credential_key(&parsed) {
                return Err(StoreError::InvalidRecord);
            }
        } else if expected_revision.is_none() {
            return Err(StoreError::InvalidRecord);
        }
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: Option<i64> = tx
            .query_row(
                "SELECT revision FROM local_records WHERE kind = ?1 AND record_id = ?2",
                params![kind, id],
                |row| row.get(0),
            )
            .optional()?;
        if current != expected_revision {
            return Err(StoreError::Conflict);
        }
        let revision = current
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(StoreError::Conflict)?;
        tx.execute(
            "INSERT INTO local_records(kind, record_id, revision, document) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(kind, record_id) DO UPDATE SET revision = excluded.revision, document = excluded.document",
            params![kind, id, revision, document],
        )?;
        tx.execute(
            "INSERT INTO mutation_journal(idempotency_key, kind, record_id, revision, document) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![uuid::Uuid::new_v4().to_string(), kind, id, revision, document],
        )?;
        tx.commit()?;
        Ok(LocalRecord {
            kind: kind.into(),
            id: id.into(),
            revision,
            document: document.map(str::to_owned),
        })
    }

    /// Read and validate a product draft, returning its current revision.
    /// Missing records and tombstones both return `None`.
    pub fn get_product(&self, id: &str) -> Result<Option<(i64, LocalProduct)>, StoreError> {
        let Some(record) = self.get("product", id)? else {
            return Ok(None);
        };
        let Some(document) = record.document else {
            return Ok(None);
        };
        let product: LocalProduct =
            serde_json::from_str(&document).map_err(|_| StoreError::InvalidRecord)?;
        product.validate()?;
        Ok(Some((record.revision, product)))
    }

    /// Delete an existing product with optimistic concurrency control.
    /// The tombstone and its journal entry are committed together.
    pub fn delete_product(
        &mut self,
        id: &str,
        expected_revision: i64,
    ) -> Result<LocalRecord, StoreError> {
        self.put("product", id, Some(expected_revision), None)
    }

    /// Validate and atomically save a local product draft and journal entry.
    /// This does not perform a remote mutation or establish a sync contract.
    pub fn put_product(
        &mut self,
        id: &str,
        expected_revision: Option<i64>,
        product: &LocalProduct,
    ) -> Result<LocalRecord, StoreError> {
        product.validate()?;
        let document = serde_json::to_string(product).map_err(|_| StoreError::InvalidRecord)?;
        self.put("product", id, expected_revision, Some(&document))
    }

    /// Read a validated client draft and its revision, or `None` for a tombstone.
    pub fn get_client(&self, id: &str) -> Result<Option<(i64, LocalClient)>, StoreError> {
        let Some(record) = self.get("client", id)? else {
            return Ok(None);
        };
        let Some(document) = record.document else {
            return Ok(None);
        };
        let client: LocalClient =
            serde_json::from_str(&document).map_err(|_| StoreError::InvalidRecord)?;
        client.validate()?;
        Ok(Some((record.revision, client)))
    }

    /// Save a client draft and append its journal entry atomically.
    pub fn put_client(
        &mut self,
        id: &str,
        expected_revision: Option<i64>,
        client: &LocalClient,
    ) -> Result<LocalRecord, StoreError> {
        client.validate()?;
        let document = serde_json::to_string(client).map_err(|_| StoreError::InvalidRecord)?;
        self.put("client", id, expected_revision, Some(&document))
    }

    /// Tombstone a client using optimistic concurrency control.
    pub fn delete_client(
        &mut self,
        id: &str,
        expected_revision: i64,
    ) -> Result<LocalRecord, StoreError> {
        self.put("client", id, Some(expected_revision), None)
    }

    /// Read the isolated display-preferences draft, or `None` if absent/deleted.
    pub fn get_preferences(&self) -> Result<Option<(i64, LocalPreferences)>, StoreError> {
        let Some(record) = self.get("preferences", "display")? else {
            return Ok(None);
        };
        let Some(document) = record.document else {
            return Ok(None);
        };
        let preferences = serde_json::from_str::<LocalPreferences>(&document)
            .map_err(|_| StoreError::InvalidRecord)?;
        Ok(Some((record.revision, preferences)))
    }

    /// Atomically save a strictly typed display-preferences draft and journal entry.
    pub fn put_preferences(
        &mut self,
        expected_revision: Option<i64>,
        preferences: &LocalPreferences,
    ) -> Result<LocalRecord, StoreError> {
        let document = serde_json::to_string(preferences).map_err(|_| StoreError::InvalidRecord)?;
        self.put("preferences", "display", expected_revision, Some(&document))
    }

    /// Tombstone the display-preferences draft with revision checking.
    pub fn delete_preferences(
        &mut self,
        expected_revision: i64,
    ) -> Result<LocalRecord, StoreError> {
        self.put("preferences", "display", Some(expected_revision), None)
    }

    /// Produce an in-memory SQLite snapshot containing only display preferences.
    ///
    /// This is not a full backup or an app restore format. Product and client
    /// records, generic JSON, tombstones, the journal, vault entries, credentials,
    /// and account data are excluded by reconstructing the snapshot from a
    /// strict enum-and-boolean allowlist, not by copying the source database.
    /// The resulting bytes are not encrypted and must not be written to disk
    /// until a secure destination and backup policy are implemented.
    pub fn export_display_preferences_snapshot(&self) -> Result<Vec<u8>, StoreError> {
        // Hold a read transaction across integrity checking and extraction so
        // both observe the same committed source state.
        let tx = self.connection.unchecked_transaction()?;
        self.check_integrity()?;
        let preferences = self.get_preferences()?.map(|(_, value)| value);
        tx.commit()?;

        // A fresh in-memory schema guarantees no source pages or journal bytes
        // survive in the exported file, including old or deleted records.
        let source = Connection::open_in_memory()?;
        source.execute_batch(&format!(
            "PRAGMA temp_store = MEMORY; {PREFERENCES_SNAPSHOT_TABLE}; PRAGMA user_version = 1;"
        ))?;
        if let Some(preferences) = preferences {
            let theme = match preferences.theme {
                LocalTheme::System => "system",
                LocalTheme::Light => "light",
                LocalTheme::Dark => "dark",
            };
            let language = match preferences.language {
                LocalLanguage::French => "fr",
                LocalLanguage::English => "en",
            };
            source.execute(
                "INSERT INTO display_preferences VALUES (1, ?1, ?2, ?3)",
                params![theme, language, preferences.reduced_motion],
            )?;
        }
        let mut destination = Connection::open_in_memory()?;
        {
            let backup = rusqlite::backup::Backup::new(&source, &mut destination)?;
            if !matches!(backup.step(-1)?, rusqlite::backup::StepResult::Done) {
                return Err(StoreError::SnapshotIncomplete);
            }
        }
        let result: String =
            destination.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        if result != "ok" {
            return Err(StoreError::Integrity);
        }
        Ok(destination.serialize(rusqlite::MAIN_DB)?.to_vec())
    }

    /// Import a display-preferences snapshot into a new, isolated in-memory store.
    ///
    /// Only the exact v1 schema and a single strictly typed row are accepted.
    /// No input pages or other records are copied. This does not authenticate
    /// the input, restore a full database, or connect it to the application.
    pub fn import_display_preferences_snapshot(bytes: &[u8]) -> Result<Self, StoreError> {
        if bytes.is_empty() || bytes.len() > MAX_PREFERENCES_SNAPSHOT_BYTES {
            return Err(StoreError::InvalidRecord);
        }
        let mut input = Connection::open_in_memory()?;
        input.pragma_update(None, "trusted_schema", false)?;
        input.deserialize_read_exact(rusqlite::MAIN_DB, bytes, bytes.len(), true)?;
        let integrity: String =
            input.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
        if integrity != "ok" {
            return Err(StoreError::Integrity);
        }
        let version: i64 = input.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != 1 {
            return Err(StoreError::InvalidRecord);
        }
        let mut schema = input.prepare("SELECT type, name, tbl_name, sql FROM sqlite_schema")?;
        let mut objects = schema.query([])?;
        let Some(object) = objects.next()? else {
            return Err(StoreError::InvalidRecord);
        };
        let kind: String = object.get(0)?;
        let name: String = object.get(1)?;
        let table: String = object.get(2)?;
        let sql: Option<String> = object.get(3)?;
        if kind != "table"
            || name != "display_preferences"
            || table != name
            || sql.as_deref() != Some(PREFERENCES_SNAPSHOT_TABLE)
            || objects.next()?.is_some()
        {
            return Err(StoreError::InvalidRecord);
        }
        drop(objects);
        drop(schema);
        let mut statement = input.prepare(
            "SELECT singleton, theme, language, reduced_motion FROM display_preferences",
        )?;
        let mut rows = statement.query([])?;
        let preferences = if let Some(row) = rows.next()? {
            let singleton: i64 = row.get(0)?;
            let theme: String = row.get(1)?;
            let language: String = row.get(2)?;
            let reduced_motion: i64 = row.get(3)?;
            let theme = match theme.as_str() {
                "system" => LocalTheme::System,
                "light" => LocalTheme::Light,
                "dark" => LocalTheme::Dark,
                _ => return Err(StoreError::InvalidRecord),
            };
            let language = match language.as_str() {
                "fr" => LocalLanguage::French,
                "en" => LocalLanguage::English,
                _ => return Err(StoreError::InvalidRecord),
            };
            if singleton != 1 || !(0..=1).contains(&reduced_motion) || rows.next()?.is_some() {
                return Err(StoreError::InvalidRecord);
            }
            Some(LocalPreferences {
                theme,
                language,
                reduced_motion: reduced_motion == 1,
            })
        } else {
            None
        };
        let mut restored = Self::initialize(Connection::open_in_memory()?)?;
        if let Some(preferences) = preferences {
            restored.put_preferences(None, &preferences)?;
        }
        restored.check_integrity()?;
        Ok(restored)
    }

    /// Read a bounded page of journal entries in commit order.
    pub fn journal_after(
        &self,
        sequence: i64,
        limit: u32,
    ) -> Result<Vec<JournalEntry>, StoreError> {
        if sequence < 0 || !(1..=500).contains(&limit) {
            return Err(StoreError::InvalidRecord);
        }
        let mut statement = self.connection.prepare(
            "SELECT sequence, idempotency_key, kind, record_id, revision, document
             FROM mutation_journal WHERE sequence > ?1 ORDER BY sequence LIMIT ?2",
        )?;
        let rows = statement.query_map(params![sequence, limit], |row| {
            Ok(JournalEntry {
                sequence: row.get(0)?,
                idempotency_key: row.get(1)?,
                kind: row.get(2)?,
                record_id: row.get(3)?,
                revision: row.get(4)?,
                document: row.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }
}

// These exact normalized names are an accidental-misuse guard, not a secret
// classifier: do not infer that other names or arbitrary text are safe.
fn credential_shaped_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "password"
            | "passwords"
            | "passwordhash"
            | "passwd"
            | "passphrase"
            | "token"
            | "tokens"
            | "accesstoken"
            | "refreshtoken"
            | "idtoken"
            | "sessiontoken"
            | "authtoken"
            | "bearertoken"
            | "authorization"
            | "apikey"
            | "apikeys"
            | "secret"
            | "secrets"
            | "clientsecret"
            | "sessionsecret"
            | "privatekey"
            | "credential"
            | "credentials"
    )
}

fn contains_credential_key(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(fields) => fields
            .iter()
            .any(|(key, value)| credential_shaped_key(key) || contains_credential_key(value)),
        serde_json::Value::Array(values) => values.iter().any(contains_credential_key),
        _ => false,
    }
}

fn validate_key(kind: &str, id: &str) -> Result<(), StoreError> {
    if kind.is_empty()
        || kind.len() > 64
        || id.is_empty()
        || id.len() > 128
        || kind.chars().any(char::is_control)
        || id.chars().any(char::is_control)
    {
        return Err(StoreError::InvalidRecord);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generic_writes_reject_credential_fields_without_mutating_records_or_journal() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let initial = store
            .put("product", "p1", None, Some(r#"{"name":"Example"}"#))
            .unwrap();
        for document in [
            r#"{"password":"fixture"}"#,
            r#"{"nested":[{"Access-Token":"fixture"}]}"#,
            r#"{"nested":{"API_key":"fixture"}}"#,
            r#"{"Client Secret":null}"#,
            r#"{"sessionSecret":"fixture"}"#,
            r#"[{"authorization":"fixture"}]"#,
            r#"{"private_key":"fixture"}"#,
            r#"{"password_hash":"fixture"}"#,
            r#"{"credentials":{}}"#,
        ] {
            assert!(matches!(
                store.put("product", "p1", Some(1), Some(document)),
                Err(StoreError::InvalidRecord)
            ));
        }
        assert!(matches!(
            store.put("access_token", "p2", None, Some("{}")),
            Err(StoreError::InvalidRecord)
        ));
        assert_eq!(store.get("product", "p1").unwrap().unwrap(), initial);
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
        assert!(store.get("access_token", "p2").unwrap().is_none());
        // Ordinary business fields and values remain accepted. This is not
        // evidence that free text or unknown field names are credential-free.
        store
            .put(
                "product",
                "p1",
                Some(1),
                Some(r#"{"name":"Token display","key_count":3,"session_length":2}"#),
            )
            .unwrap();
        store.put("product", "p1", Some(2), None).unwrap();
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 3);
    }

    #[test]
    fn credential_guard_checks_nested_arrays_case_and_escaped_object_keys() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        for document in [
            r#"{"outer":[[{}, {"inner":{"PaSsWoRd":"fixture"}}]]}"#,
            r#"[{"safe":[{"ACCESS_token":"fixture"}]}]"#,
            r#"{"x":{"aPi-KeY":"fixture"}}"#,
            r#"{"x":[{"SESSION SECRET":"fixture"}]}"#,
            r#"{"x":{"\u0070assword":"fixture"}}"#,
        ] {
            let error = store
                .put("product", "p1", None, Some(document))
                .unwrap_err();
            assert!(matches!(error, StoreError::InvalidRecord));
            assert_eq!(error.to_string(), "Invalid local record");
        }
        for kind in ["PASSWORD", "Access-Token", "Session_Secret"] {
            assert!(matches!(
                store.put(kind, "p1", None, Some("{}")),
                Err(StoreError::InvalidRecord)
            ));
        }
        assert!(store.get("product", "p1").unwrap().is_none());
        assert!(store.journal_after(0, 10).unwrap().is_empty());
    }

    #[test]
    fn credential_guard_does_not_inspect_free_text_or_encoded_values() {
        // Synthetic, non-secret fixtures demonstrate a known limitation, not
        // permission to place credentials in the plaintext database.
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let document = r#"{"note":"password=synthetic-fixture","encoded":"cGFzc3dvcmQ6Zml4dHVyZQ==","cGFzc3dvcmQ=":"fixture"}"#;
        let record = store.put("product", "p1", None, Some(document)).unwrap();
        assert_eq!(record.document.as_deref(), Some(document));
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn credential_guard_does_not_prevent_deleting_legacy_records() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        store.connection.execute("INSERT INTO local_records(kind,record_id,revision,document) VALUES ('token','old',1,'{}')", []).unwrap();
        let tombstone = store.put("token", "old", Some(1), None).unwrap();
        assert_eq!(tombstone.document, None);
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn edits_are_atomic_conflict_checked_and_append_only() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let first = store
            .put("product", "p1", None, Some(r#"{"name":"Example"}"#))
            .unwrap();
        assert_eq!(first.revision, 1);
        assert!(matches!(
            store.put("product", "p1", None, Some("{}")),
            Err(StoreError::Conflict)
        ));
        assert!(matches!(
            store.put("product", "p1", Some(1), Some("bad json")),
            Err(StoreError::InvalidRecord)
        ));
        let second = store.put("product", "p1", Some(1), Some("{}")).unwrap();
        assert_eq!(second.revision, 2);
        store.put("product", "p1", Some(2), None).unwrap();
        assert_eq!(store.get("product", "p1").unwrap().unwrap().document, None);
        let entries = store.journal_after(0, 10).unwrap();
        assert_eq!(entries.len(), 3);
        assert_ne!(entries[0].idempotency_key, entries[1].idempotency_key);
        assert_eq!(
            store.journal_after(entries[0].sequence, 1).unwrap(),
            entries[1..2]
        );
        assert!(
            store
                .connection
                .execute("DELETE FROM mutation_journal", [])
                .is_err()
        );
        assert!(
            store
                .connection
                .execute("UPDATE mutation_journal SET document = NULL", [])
                .is_err()
        );
    }

    #[test]
    fn journal_failure_rolls_back_record_change() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        store.put("product", "p1", None, Some("{}")).unwrap();
        store.connection.execute_batch("CREATE TRIGGER reject_append BEFORE INSERT ON mutation_journal BEGIN SELECT RAISE(ABORT, 'test'); END;").unwrap();
        assert!(matches!(
            store.put("product", "p1", Some(1), Some("[]")),
            Err(StoreError::Database(_))
        ));
        let record = store.get("product", "p1").unwrap().unwrap();
        assert_eq!(record.revision, 1);
        assert_eq!(record.document.as_deref(), Some("{}"));
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn product_drafts_validate_minor_units_and_exclude_unknown_fields() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let mut product = LocalProduct {
            name: "Example".into(),
            price_minor: 1200,
            currency: "MAD".into(),
        };
        assert_eq!(store.put_product("p1", None, &product).unwrap().revision, 1);
        product.price_minor = -1;
        assert!(matches!(
            store.put_product("p1", Some(1), &product),
            Err(StoreError::InvalidRecord)
        ));
        product.price_minor = 100;
        product.currency = "mad".into();
        assert!(matches!(
            store.put_product("p1", Some(1), &product),
            Err(StoreError::InvalidRecord)
        ));
        assert!(
            serde_json::from_str::<LocalProduct>(
                r#"{"name":"X","price_minor":1,"currency":"MAD","unexpected":"value"}"#
            )
            .is_err()
        );
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
    }

    #[test]
    fn typed_product_crud_survives_restart_and_detects_conflicts() {
        let path =
            std::env::temp_dir().join(format!("atlas-product-{}.sqlite", uuid::Uuid::new_v4()));
        let mut product = LocalProduct {
            name: "Example".into(),
            price_minor: 1200,
            currency: "MAD".into(),
        };
        {
            let mut store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_product("p1").unwrap(), None);
            store.put_product("p1", None, &product).unwrap();
            product.price_minor = 1250;
            store.put_product("p1", Some(1), &product).unwrap();
            assert!(matches!(
                store.delete_product("p1", 1),
                Err(StoreError::Conflict)
            ));
        }
        {
            let mut store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_product("p1").unwrap(), Some((2, product)));
            store.delete_product("p1", 2).unwrap();
            assert_eq!(store.get_product("p1").unwrap(), None);
            assert_eq!(store.get("product", "p1").unwrap().unwrap().revision, 3);
            assert_eq!(store.journal_after(0, 10).unwrap().len(), 3);
        }
        {
            let store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_product("p1").unwrap(), None);
            assert_eq!(
                store.journal_after(0, 10).unwrap().last().unwrap().document,
                None
            );
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn typed_client_crud_survives_restart_and_rejects_stale_updates() {
        let path =
            std::env::temp_dir().join(format!("atlas-client-{}.sqlite", uuid::Uuid::new_v4()));
        let mut client = LocalClient {
            name: "Example".into(),
        };
        {
            let mut store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_client("c1").unwrap(), None);
            assert_eq!(store.put_client("c1", None, &client).unwrap().revision, 1);
            client.name = "Example updated".into();
            assert_eq!(
                store.put_client("c1", Some(1), &client).unwrap().revision,
                2
            );
            assert!(matches!(
                store.delete_client("c1", 1),
                Err(StoreError::Conflict)
            ));
            assert!(matches!(
                store.put_client("c1", None, &client),
                Err(StoreError::Conflict)
            ));
        }
        {
            let mut store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_client("c1").unwrap(), Some((2, client)));
            store.delete_client("c1", 2).unwrap();
            assert_eq!(store.get_client("c1").unwrap(), None);
            assert_eq!(store.get("client", "c1").unwrap().unwrap().revision, 3);
        }
        {
            let store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_client("c1").unwrap(), None);
            let entries = store.journal_after(0, 10).unwrap();
            assert_eq!(entries.len(), 3);
            assert_eq!(entries.last().unwrap().document, None);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn client_validation_rejects_invalid_names_and_unknown_fields_without_writing() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        for name in [
            "".to_owned(),
            "  ".to_owned(),
            "line\nbreak".to_owned(),
            "x".repeat(257),
        ] {
            assert!(matches!(
                store.put_client("c1", None, &LocalClient { name }),
                Err(StoreError::InvalidRecord)
            ));
        }
        assert!(
            serde_json::from_str::<LocalClient>(r#"{"name":"Example","unexpected":"value"}"#)
                .is_err()
        );
        assert!(store.get_client("c1").unwrap().is_none());
        assert!(store.journal_after(0, 10).unwrap().is_empty());
        store
            .put(
                "client",
                "c1",
                None,
                Some(r#"{"name":"Example","unexpected":"value"}"#),
            )
            .unwrap();
        assert!(matches!(
            store.get_client("c1"),
            Err(StoreError::InvalidRecord)
        ));
    }

    #[test]
    fn preferences_crud_is_revision_checked_and_survives_restart() {
        let path =
            std::env::temp_dir().join(format!("atlas-prefs-{}.sqlite", uuid::Uuid::new_v4()));
        let mut preferences = LocalPreferences {
            theme: LocalTheme::Dark,
            language: LocalLanguage::French,
            reduced_motion: false,
        };
        {
            let mut first = LocalStore::open(&path).unwrap();
            let mut second = LocalStore::open(&path).unwrap();
            assert_eq!(first.get_preferences().unwrap(), None);
            assert_eq!(
                first.put_preferences(None, &preferences).unwrap().revision,
                1
            );
            preferences.reduced_motion = true;
            assert_eq!(
                second
                    .put_preferences(Some(1), &preferences)
                    .unwrap()
                    .revision,
                2
            );
            assert!(matches!(
                first.put_preferences(Some(1), &preferences),
                Err(StoreError::Conflict)
            ));
            assert!(matches!(
                first.delete_preferences(1),
                Err(StoreError::Conflict)
            ));
        }
        {
            let mut store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_preferences().unwrap(), Some((2, preferences)));
            assert_eq!(store.delete_preferences(2).unwrap().revision, 3);
            assert_eq!(store.get_preferences().unwrap(), None);
        }
        {
            let store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get_preferences().unwrap(), None);
            let journal = store.journal_after(0, 10).unwrap();
            assert_eq!(journal.len(), 3);
            assert_eq!(journal.last().unwrap().document, None);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn preferences_reject_unknown_fields_and_invalid_values() {
        for json in [
            r#"{"theme":"unknown","language":"fr","reduced_motion":false}"#,
            r#"{"theme":"dark","language":"other","reduced_motion":false}"#,
            r#"{"theme":"dark","language":"fr","reduced_motion":false,"unexpected":"value"}"#,
            r#"{"theme":"dark","language":"fr"}"#,
        ] {
            assert!(serde_json::from_str::<LocalPreferences>(json).is_err());
        }
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        store
            .put(
                "preferences",
                "display",
                None,
                Some(r#"{"theme":"wrong","language":"fr","reduced_motion":false}"#),
            )
            .unwrap();
        assert!(matches!(
            store.get_preferences(),
            Err(StoreError::InvalidRecord)
        ));
        assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
    }

    fn open_preferences_snapshot(bytes: &[u8]) -> Connection {
        let mut restored = Connection::open_in_memory().unwrap();
        restored
            .deserialize_read_exact(rusqlite::MAIN_DB, bytes, bytes.len(), true)
            .unwrap();
        let integrity: String = restored
            .query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))
            .unwrap();
        assert_eq!(integrity, "ok");
        restored
    }

    #[test]
    fn empty_preferences_snapshot_restores_without_creating_demo_data() {
        let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let bytes = store.export_display_preferences_snapshot().unwrap();
        let restored = open_preferences_snapshot(&bytes);
        let count: i64 = restored
            .query_row("SELECT count(*) FROM display_preferences", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        let tables: Vec<String> = restored
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(tables, vec!["display_preferences"]);
    }

    #[test]
    fn populated_snapshot_contains_only_allowlisted_preferences() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        store
            .put(
                "unknown",
                "sensitive-record",
                None,
                Some(r#"{"unknown":"private-fixture-marker-3927"}"#),
            )
            .unwrap();
        store
            .put(
                "client",
                "c1",
                None,
                Some(r#"{"name":"excluded-person-fixture-2719"}"#),
            )
            .unwrap();
        store
            .put(
                "unknown",
                "deleted-record",
                None,
                Some(r#"{"note":"deleted-fixture-marker-9241"}"#),
            )
            .unwrap();
        store
            .put("unknown", "deleted-record", Some(1), None)
            .unwrap();
        let preferences = LocalPreferences {
            theme: LocalTheme::Dark,
            language: LocalLanguage::English,
            reduced_motion: true,
        };
        store.put_preferences(None, &preferences).unwrap();
        let snapshot = store.export_display_preferences_snapshot().unwrap();
        for excluded in [
            "private-fixture-marker-3927",
            "deleted-fixture-marker-9241",
            "excluded-person-fixture-2719",
            "mutation_journal",
            "sensitive-record",
        ] {
            assert!(
                !snapshot
                    .windows(excluded.len())
                    .any(|window| window == excluded.as_bytes())
            );
        }
        let restored = open_preferences_snapshot(&snapshot);
        let row: (String, String, bool) = restored
            .query_row(
                "SELECT theme, language, reduced_motion FROM display_preferences",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("dark".into(), "en".into(), true));
        assert!(restored.prepare("SELECT * FROM local_records").is_err());
        store.delete_preferences(1).unwrap();
        let after_delete = store.export_display_preferences_snapshot().unwrap();
        let empty = open_preferences_snapshot(&after_delete);
        let count: i64 = empty
            .query_row("SELECT count(*) FROM display_preferences", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
        let original: i64 = restored
            .query_row("SELECT count(*) FROM display_preferences", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(original, 1);
    }

    #[test]
    fn preferences_import_round_trips_into_clean_in_memory_store() {
        let mut original = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let empty = original.export_display_preferences_snapshot().unwrap();
        let restored = LocalStore::import_display_preferences_snapshot(&empty).unwrap();
        assert!(restored.get_preferences().unwrap().is_none());
        assert!(restored.journal_after(0, 10).unwrap().is_empty());
        original
            .put(
                "client",
                "private",
                None,
                Some(r#"{"name":"not exported"}"#),
            )
            .unwrap();
        let expected = LocalPreferences {
            theme: LocalTheme::Light,
            language: LocalLanguage::French,
            reduced_motion: false,
        };
        original.put_preferences(None, &expected).unwrap();
        let snapshot = original.export_display_preferences_snapshot().unwrap();
        let restored = LocalStore::import_display_preferences_snapshot(&snapshot).unwrap();
        assert_eq!(restored.get_preferences().unwrap().unwrap().1, expected);
        assert!(restored.get("client", "private").unwrap().is_none());
        assert_eq!(restored.journal_after(0, 10).unwrap().len(), 1);
        restored.check_integrity().unwrap();
    }

    #[test]
    fn sealed_preferences_snapshot_round_trips_through_the_strict_importer() {
        use crate::encrypted_snapshot::{
            SnapshotKey, open_preferences_snapshot, seal_preferences_snapshot,
        };

        let mut original = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let expected = LocalPreferences {
            theme: LocalTheme::Dark,
            language: LocalLanguage::English,
            reduced_motion: true,
        };
        original.put_preferences(None, &expected).unwrap();
        let plaintext = original.export_display_preferences_snapshot().unwrap();
        let mut key_bytes = [0_u8; 32];
        getrandom::fill(&mut key_bytes).unwrap();
        let key = SnapshotKey::from_bytes(key_bytes);
        let sealed = seal_preferences_snapshot(&key, &plaintext).unwrap();
        assert!(!sealed.as_bytes().starts_with(b"SQLite format 3"));
        let opened = open_preferences_snapshot(&key, sealed.as_bytes()).unwrap();
        let restored = LocalStore::import_display_preferences_snapshot(&opened).unwrap();
        assert_eq!(restored.get_preferences().unwrap().unwrap().1, expected);
        assert!(restored.check_integrity().is_ok());
        let mut tampered = sealed.as_bytes().to_vec();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(open_preferences_snapshot(&key, &tampered).is_err());
    }

    fn modified_snapshot(sql: &str) -> Vec<u8> {
        let original = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let bytes = original.export_display_preferences_snapshot().unwrap();
        let mut connection = Connection::open_in_memory().unwrap();
        connection
            .deserialize_read_exact(rusqlite::MAIN_DB, bytes.as_slice(), bytes.len(), false)
            .unwrap();
        connection.execute_batch(sql).unwrap();
        connection.serialize(rusqlite::MAIN_DB).unwrap().to_vec()
    }

    #[test]
    fn preferences_import_rejects_unexpected_schema_version_content_and_corruption() {
        for sql in [
            "PRAGMA user_version = 2;",
            "CREATE TABLE extra (secret TEXT);",
            "CREATE VIEW extra AS SELECT * FROM display_preferences;",
            "ALTER TABLE display_preferences ADD COLUMN extra TEXT;",
            "DROP TABLE display_preferences; CREATE TABLE display_preferences(singleton INTEGER, theme TEXT, language TEXT, reduced_motion INTEGER);",
            "PRAGMA ignore_check_constraints=ON; INSERT INTO display_preferences VALUES (2, 'dark', 'en', 0);",
            "PRAGMA ignore_check_constraints=ON; INSERT INTO display_preferences VALUES (1, 'dark', 'en', 2);",
        ] {
            assert!(
                LocalStore::import_display_preferences_snapshot(&modified_snapshot(sql)).is_err(),
                "accepted {sql}"
            );
        }
        assert!(LocalStore::import_display_preferences_snapshot(b"not sqlite").is_err());
        assert!(
            LocalStore::import_display_preferences_snapshot(&vec![
                0;
                MAX_PREFERENCES_SNAPSHOT_BYTES
                    + 1
            ])
            .is_err()
        );
    }

    #[test]
    fn snapshot_fails_closed_inside_existing_transaction() {
        let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let transaction = store.connection.unchecked_transaction().unwrap();
        assert!(matches!(
            store.export_display_preferences_snapshot(),
            Err(StoreError::Database(_))
        ));
        transaction.rollback().unwrap();
        assert!(store.export_display_preferences_snapshot().is_ok());
    }

    #[test]
    fn snapshot_refuses_invalid_preferences_and_corrupt_source() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        store
            .put(
                "preferences",
                "display",
                None,
                Some(
                    r#"{"theme":"dark","language":"en","reduced_motion":false,"extra":"fixture"}"#,
                ),
            )
            .unwrap();
        assert!(matches!(
            store.export_display_preferences_snapshot(),
            Err(StoreError::InvalidRecord)
        ));
        store
            .connection
            .pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        store
            .connection
            .execute("UPDATE local_records SET revision = -1", [])
            .unwrap();
        store
            .connection
            .pragma_update(None, "ignore_check_constraints", false)
            .unwrap();
        assert!(matches!(
            store.export_display_preferences_snapshot(),
            Err(StoreError::Integrity)
        ));
    }

    #[test]
    fn integrity_check_detects_constraint_corruption() {
        let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        assert!(store.check_integrity().is_ok());
        store.put("product", "p1", None, Some("{}")).unwrap();
        store
            .connection
            .pragma_update(None, "ignore_check_constraints", true)
            .unwrap();
        store.connection.execute("UPDATE local_records SET revision = -1 WHERE kind = 'product' AND record_id = 'p1'", []).unwrap();
        store
            .connection
            .pragma_update(None, "ignore_check_constraints", false)
            .unwrap();
        assert!(matches!(
            store.check_integrity(),
            Err(StoreError::Integrity)
        ));
    }

    #[test]
    fn fresh_store_contains_no_demo_records() {
        let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
        let records: i64 = store
            .connection
            .query_row("SELECT COUNT(*) FROM local_records", [], |row| row.get(0))
            .unwrap();
        assert_eq!(records, 0);
        assert!(store.journal_after(0, 10).unwrap().is_empty());
    }

    #[test]
    fn independent_connections_detect_stale_edits() {
        let path =
            std::env::temp_dir().join(format!("atlas-local-{}.sqlite", uuid::Uuid::new_v4()));
        {
            let mut first = LocalStore::open(&path).unwrap();
            let mut second = LocalStore::open(&path).unwrap();
            first.put("product", "p1", None, Some("{}")).unwrap();
            second.put("product", "p1", Some(1), Some("[]")).unwrap();
            assert!(matches!(
                first.put("product", "p1", Some(1), Some("{}")),
                Err(StoreError::Conflict)
            ));
            assert_eq!(first.get("product", "p1").unwrap().unwrap().revision, 2);
            assert_eq!(first.journal_after(0, 10).unwrap().len(), 2);
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn refuses_newer_schemas() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert!(matches!(
            LocalStore::initialize(db),
            Err(StoreError::NewerSchema(_))
        ));
    }

    #[test]
    fn record_and_journal_survive_reopening() {
        let path =
            std::env::temp_dir().join(format!("atlas-local-{}.sqlite", uuid::Uuid::new_v4()));
        {
            let mut store = LocalStore::open(&path).unwrap();
            store
                .put("client", "c1", None, Some(r#"{"name":"Example"}"#))
                .unwrap();
        }
        {
            let store = LocalStore::open(&path).unwrap();
            assert_eq!(store.get("client", "c1").unwrap().unwrap().revision, 1);
            assert_eq!(store.journal_after(0, 10).unwrap().len(), 1);
        }
        std::fs::remove_file(path).unwrap();
    }
}
