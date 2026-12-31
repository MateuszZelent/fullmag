//! Durable per-user `My Models` analytical model catalog (`analytical-model-library.sqlite3`),
//! following ADR 0083 & ADR 0096 (`base_revision` optimistic concurrency, independent of live session).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

const APPLICATION_ID: i64 = 0x464d_414d; // "FMAM"
const SCHEMA_V1_SQL: &str = "
    CREATE TABLE catalog_state (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        revision INTEGER NOT NULL CHECK(revision>0)
    );
    INSERT INTO catalog_state VALUES(1,1);
    CREATE TABLE analytical_model_entries (
        id TEXT PRIMARY KEY,
        revision INTEGER NOT NULL CHECK(revision>0),
        document TEXT NOT NULL
    );
    PRAGMA user_version=1;
";

#[derive(Debug)]
pub enum AnalyticalModelLibraryError {
    Invalid(String),
    NotFound(String),
    Conflict(String),
    Storage(anyhow::Error),
}

impl fmt::Display for AnalyticalModelLibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) | Self::NotFound(m) | Self::Conflict(m) => f.write_str(m),
            Self::Storage(e) => write!(f, "analytical model library storage: {e}"),
        }
    }
}

impl std::error::Error for AnalyticalModelLibraryError {}

impl From<rusqlite::Error> for AnalyticalModelLibraryError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Storage(value.into())
    }
}

impl From<serde_json::Error> for AnalyticalModelLibraryError {
    fn from(value: serde_json::Error) -> Self {
        Self::Storage(value.into())
    }
}

type Result<T> = std::result::Result<T, AnalyticalModelLibraryError>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UserAnalyticalModelEntry {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub model_id: String,
    pub model_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_version: Option<String>,
    pub formulation_id: String,
    #[serde(default)]
    pub enabled_effects: Vec<String>,
    #[serde(default)]
    pub parameters_si: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UserAnalyticalModelWriteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub model_id: String,
    pub model_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract_version: Option<String>,
    pub formulation_id: String,
    #[serde(default)]
    pub enabled_effects: Vec<String>,
    #[serde(default)]
    pub parameters_si: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UserAnalyticalModelMutationResource {
    pub catalog_revision: u64,
    #[serde(flatten)]
    pub entry: UserAnalyticalModelEntry,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct UserAnalyticalModelListResource {
    pub revision: u64,
    pub entries: Vec<UserAnalyticalModelEntry>,
}

pub fn default_analytical_model_library_path() -> crate::Result<PathBuf> {
    crate::default_database_path()
        .map(|path| path.with_file_name("analytical-model-library.sqlite3"))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn validate_write_request(id: &str, request: &UserAnalyticalModelWriteRequest) -> Result<()> {
    if !id.starts_with("user:") || id.len() <= "user:".len() || id.len() > 160 {
        return Err(AnalyticalModelLibraryError::Invalid(
            "custom analytical model id must start with 'user:' and be non-empty".into(),
        ));
    }
    if id.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AnalyticalModelLibraryError::Invalid(
            "custom analytical model id must not contain whitespace or control characters".into(),
        ));
    }
    if request.name.trim().is_empty() || request.name.len() > 200 {
        return Err(AnalyticalModelLibraryError::Invalid(
            "analytical model name must be 1..=200 characters".into(),
        ));
    }
    if request.model_id.trim().is_empty() || request.formulation_id.trim().is_empty() {
        return Err(AnalyticalModelLibraryError::Invalid(
            "model_id and formulation_id are required".into(),
        ));
    }
    if request.parameters_si.values().any(|v| !v.is_finite()) {
        return Err(AnalyticalModelLibraryError::Invalid(
            "parameters_si must contain only finite numbers".into(),
        ));
    }
    Ok(())
}

fn advance_revision(transaction: &rusqlite::Transaction<'_>) -> Result<u64> {
    let current: u64 = transaction.query_row(
        "SELECT revision FROM catalog_state WHERE singleton=1",
        [],
        |row| row.get(0),
    )?;
    let next = current
        .checked_add(1)
        .ok_or_else(|| AnalyticalModelLibraryError::Conflict("catalog revision exhausted".into()))?;
    transaction.execute(
        "UPDATE catalog_state SET revision=?1 WHERE singleton=1",
        params![next],
    )?;
    Ok(next)
}

pub struct AnalyticalModelLibraryStore {
    connection: Connection,
}

impl AnalyticalModelLibraryStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)
                .map_err(|e| AnalyticalModelLibraryError::Storage(e.into()))?;
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let app_id: i64 =
            transaction.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        match (app_id, version) {
            (0, 0) => {
                let tables: i64 = transaction.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                    [],
                    |row| row.get(0),
                )?;
                if tables != 0 {
                    return Err(AnalyticalModelLibraryError::Storage(anyhow::anyhow!(
                        "unsupported analytical model database identity"
                    )));
                }
                transaction.execute_batch(SCHEMA_V1_SQL)?;
                transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
            }
            (APPLICATION_ID, 1) => {}
            _ => {
                return Err(AnalyticalModelLibraryError::Storage(anyhow::anyhow!(
                    "unsupported analytical model database version or identity"
                )));
            }
        }
        transaction.commit()?;
        Ok(Self { connection })
    }

    pub fn list(&self) -> Result<UserAnalyticalModelListResource> {
        let transaction = self.connection.unchecked_transaction()?;
        let revision: u64 = transaction.query_row(
            "SELECT revision FROM catalog_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        let mut entries = Vec::new();
        {
            let mut stmt = transaction.prepare(
                "SELECT id, revision, document FROM analytical_model_entries ORDER BY id",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let entry_rev: u64 = row.get(1)?;
                let doc: String = row.get(2)?;
                let mut parsed: UserAnalyticalModelEntry = serde_json::from_str(&doc)?;
                parsed.id = id;
                parsed.revision = entry_rev;
                entries.push(parsed);
            }
        }
        transaction.commit()?;
        Ok(UserAnalyticalModelListResource { revision, entries })
    }

    pub fn create_with_revision(
        &mut self,
        request: UserAnalyticalModelWriteRequest,
    ) -> Result<UserAnalyticalModelMutationResource> {
        let id = request
            .id
            .clone()
            .unwrap_or_else(|| format!("user:{}", uuid::Uuid::new_v4()));
        validate_write_request(&id, &request)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if transaction
            .query_row(
                "SELECT 1 FROM analytical_model_entries WHERE id=?1",
                [&id],
                |_| Ok(()),
            )
            .optional()?
            .is_some()
        {
            return Err(AnalyticalModelLibraryError::Conflict(format!(
                "analytical model entry already exists: {id}"
            )));
        }
        let catalog_revision = advance_revision(&transaction)?;
        let entry = UserAnalyticalModelEntry {
            id: id.clone(),
            revision: catalog_revision,
            name: request.name.trim().to_string(),
            model_id: request.model_id.trim().to_string(),
            model_version: request.model_version.trim().to_string(),
            contract_version: request
                .contract_version
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            formulation_id: request.formulation_id.trim().to_string(),
            enabled_effects: request.enabled_effects,
            parameters_si: request.parameters_si,
            notes: request.notes,
            tags: request.tags,
            updated_at_ms: now_ms(),
        };
        transaction.execute(
            "INSERT INTO analytical_model_entries(id, revision, document) VALUES(?1, ?2, ?3)",
            params![entry.id, entry.revision, serde_json::to_string(&entry)?],
        )?;
        transaction.commit()?;
        Ok(UserAnalyticalModelMutationResource {
            catalog_revision,
            entry,
        })
    }

    pub fn update_with_revision(
        &mut self,
        id: &str,
        request: UserAnalyticalModelWriteRequest,
        expected_revision: u64,
    ) -> Result<UserAnalyticalModelMutationResource> {
        validate_write_request(id, &request)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_rev: u64 = transaction
            .query_row(
                "SELECT revision FROM analytical_model_entries WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                AnalyticalModelLibraryError::NotFound(format!(
                    "analytical model entry not found: {id}"
                ))
            })?;
        if existing_rev != expected_revision {
            return Err(AnalyticalModelLibraryError::Conflict(
                "analytical model revision conflict; reload before saving".into(),
            ));
        }
        let next_rev = existing_rev
            .checked_add(1)
            .ok_or_else(|| AnalyticalModelLibraryError::Conflict("revision exhausted".into()))?;
        let entry = UserAnalyticalModelEntry {
            id: id.to_string(),
            revision: next_rev,
            name: request.name.trim().to_string(),
            model_id: request.model_id.trim().to_string(),
            model_version: request.model_version.trim().to_string(),
            contract_version: request
                .contract_version
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty()),
            formulation_id: request.formulation_id.trim().to_string(),
            enabled_effects: request.enabled_effects,
            parameters_si: request.parameters_si,
            notes: request.notes,
            tags: request.tags,
            updated_at_ms: now_ms(),
        };
        transaction.execute(
            "UPDATE analytical_model_entries SET revision=?1, document=?2 WHERE id=?3",
            params![entry.revision, serde_json::to_string(&entry)?, id],
        )?;
        let catalog_revision = advance_revision(&transaction)?;
        transaction.commit()?;
        Ok(UserAnalyticalModelMutationResource {
            catalog_revision,
            entry,
        })
    }

    pub fn delete(&mut self, id: &str, expected_revision: u64) -> Result<u64> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_rev: u64 = transaction
            .query_row(
                "SELECT revision FROM analytical_model_entries WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| {
                AnalyticalModelLibraryError::NotFound(format!(
                    "analytical model entry not found: {id}"
                ))
            })?;
        if existing_rev != expected_revision {
            return Err(AnalyticalModelLibraryError::Conflict(
                "analytical model revision conflict; reload before deleting".into(),
            ));
        }
        transaction.execute("DELETE FROM analytical_model_entries WHERE id=?1", [id])?;
        let catalog_revision = advance_revision(&transaction)?;
        transaction.commit()?;
        Ok(catalog_revision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crud_and_optimistic_concurrency_work_on_sqlite_store() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("analytical-model-library.sqlite3");
        let mut store = AnalyticalModelLibraryStore::open(&db).unwrap();

        let empty = store.list().unwrap();
        assert_eq!(empty.revision, 1);
        assert!(empty.entries.is_empty());

        let mut params = BTreeMap::new();
        params.insert("Ms".into(), 140.0e3);
        let created = store
            .create_with_revision(UserAnalyticalModelWriteRequest {
                id: Some("user:yig-kittel".into()),
                name: "YIG 100nm Kittel".into(),
                model_id: "fmr.kittel".into(),
                model_version: "2.0.0".into(),
                contract_version: Some("fullmag.analytical_model_contract.v2".into()),
                formulation_id: "uniform_saturated".into(),
                enabled_effects: vec!["demagnetization_shape".into()],
                parameters_si: params.clone(),
                notes: Some("YIG reference".into()),
                tags: vec!["YIG".into(), "FMR".into()],
            })
            .unwrap();
        assert_eq!(created.entry.id, "user:yig-kittel");
        assert_eq!(created.catalog_revision, 2);

        // Stale update must fail with Conflict
        let stale = store.update_with_revision(
            "user:yig-kittel",
            UserAnalyticalModelWriteRequest {
                id: None,
                name: "Updated".into(),
                model_id: "fmr.kittel".into(),
                model_version: "2.0.0".into(),
                contract_version: Some("fullmag.analytical_model_contract.v2".into()),
                formulation_id: "uniform_saturated".into(),
                enabled_effects: vec!["demagnetization_shape".into()],
                parameters_si: params.clone(),
                notes: None,
                tags: vec![],
            },
            created.entry.revision + 99,
        );
        assert!(matches!(stale, Err(AnalyticalModelLibraryError::Conflict(_))));

        let updated = store
            .update_with_revision(
                "user:yig-kittel",
                UserAnalyticalModelWriteRequest {
                    id: None,
                    name: "YIG 100nm Kittel v2".into(),
                    model_id: "fmr.kittel".into(),
                    model_version: "2.0.0".into(),
                    contract_version: Some("fullmag.analytical_model_contract.v2".into()),
                    formulation_id: "uniform_saturated".into(),
                    enabled_effects: vec!["demagnetization_shape".into()],
                    parameters_si: params,
                    notes: None,
                    tags: vec!["YIG".into()],
                },
                created.entry.revision,
            )
            .unwrap();
        assert_eq!(updated.entry.name, "YIG 100nm Kittel v2");

        let rev_after_del = store
            .delete("user:yig-kittel", updated.entry.revision)
            .unwrap();
        assert!(rev_after_del > updated.catalog_revision);
        assert!(store.list().unwrap().entries.is_empty());
    }
}
