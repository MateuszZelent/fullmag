//! Durable per-user material catalog. Scene assets are independent copies.
pub use fullmag_authoring::{
    validate_material_properties_for_class, validate_material_source, MaterialAnisotropyReference,
    MaterialClass, MaterialElasticSymmetry, MaterialMagnetoelasticKind, MaterialMechanicalDamping,
};
use fullmag_authoring::{
    validate_material_source_project, SceneMaterialReference, SceneMaterialSource,
    SceneMaterialSourceKind, SceneMaterialSourceProperties, PUBLISHED_MATERIAL_ID_PREFIX,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};
use utoipa::ToSchema;

mod versions;

pub use versions::{
    read_published_material_versions, MaterialVersionMutationResource,
    MaterialVersionPublishRequest, MaterialVersionUpdateRequest, PublishedMaterialVersion,
    MAX_PUBLISHED_MATERIAL_CATALOG_BYTES,
};

#[derive(Debug)]
pub enum MaterialLibraryError {
    Invalid(String),
    NotFound(String),
    Conflict(String),
    Storage(anyhow::Error),
}
impl fmt::Display for MaterialLibraryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::NotFound(message) | Self::Conflict(message) => {
                f.write_str(message)
            }
            Self::Storage(error) => write!(f, "material library storage: {error}"),
        }
    }
}
impl std::error::Error for MaterialLibraryError {}
impl From<rusqlite::Error> for MaterialLibraryError {
    fn from(value: rusqlite::Error) -> Self {
        Self::Storage(value.into())
    }
}
impl From<serde_json::Error> for MaterialLibraryError {
    fn from(value: serde_json::Error) -> Self {
        Self::Storage(value.into())
    }
}
type Result<T> = std::result::Result<T, MaterialLibraryError>;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct MaterialPropertiesResource {
    #[serde(default, rename = "Ms")]
    pub ms: Option<f64>,
    #[serde(default, rename = "Aex")]
    pub aex: Option<f64>,
    #[serde(
        default,
        rename = "A_perp",
        alias = "exchange_stiffness_perp",
        alias = "aex_perp",
        skip_serializing_if = "Option::is_none"
    )]
    pub a_perp: Option<f64>,
    #[serde(
        default,
        rename = "Tc",
        alias = "curie_temperature",
        alias = "tc",
        skip_serializing_if = "Option::is_none"
    )]
    pub tc: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alpha: Option<f64>,
    #[serde(default, rename = "Dind")]
    pub dind: Option<f64>,
    #[serde(default, rename = "Dbulk")]
    pub dbulk: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density_kg_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elastic_symmetry: Option<MaterialElasticSymmetry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub youngs_modulus_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poissons_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c11_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c12_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c44_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c13_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c33_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c14_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c22_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c23_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c55_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub c66_pa: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voigt_21_pa: Option<[f64; 21]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crystal_rotation_so3: Option<[[f64; 3]; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping_eta_m_per_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanical_damping: Option<MaterialMechanicalDamping>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magnetoelastic_kind: Option<MaterialMagnetoelasticKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b1_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b2_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b3_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b4_j_m3: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_100: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lambda_111: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anisotropy_reference: Option<MaterialAnisotropyReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_lattice_rotation: Option<bool>,
}

impl From<&MaterialPropertiesResource> for SceneMaterialSourceProperties {
    fn from(properties: &MaterialPropertiesResource) -> Self {
        Self {
            ms: properties.ms,
            aex: properties.aex,
            a_perp: properties.a_perp,
            tc: properties.tc,
            alpha: properties.alpha,
            dind: properties.dind,
            dbulk: properties.dbulk,
            density_kg_m3: properties.density_kg_m3,
            elastic_symmetry: properties.elastic_symmetry,
            youngs_modulus_pa: properties.youngs_modulus_pa,
            poissons_ratio: properties.poissons_ratio,
            c11_pa: properties.c11_pa,
            c12_pa: properties.c12_pa,
            c44_pa: properties.c44_pa,
            c13_pa: properties.c13_pa,
            c33_pa: properties.c33_pa,
            c14_pa: properties.c14_pa,
            c22_pa: properties.c22_pa,
            c23_pa: properties.c23_pa,
            c55_pa: properties.c55_pa,
            c66_pa: properties.c66_pa,
            voigt_21_pa: properties.voigt_21_pa,
            crystal_rotation_so3: properties.crystal_rotation_so3,
            mechanical_damping_eta_m_per_s: properties.mechanical_damping_eta_m_per_s,
            mechanical_damping: properties.mechanical_damping.clone(),
            magnetoelastic_kind: properties.magnetoelastic_kind,
            b1_j_m3: properties.b1_j_m3,
            b2_j_m3: properties.b2_j_m3,
            b3_j_m3: properties.b3_j_m3,
            b4_j_m3: properties.b4_j_m3,
            lambda_s: properties.lambda_s,
            lambda_100: properties.lambda_100,
            lambda_111: properties.lambda_111,
            anisotropy_reference: properties.anisotropy_reference,
            include_lattice_rotation: properties.include_lattice_rotation,
        }
    }
}

impl From<&SceneMaterialSourceProperties> for MaterialPropertiesResource {
    fn from(properties: &SceneMaterialSourceProperties) -> Self {
        Self {
            ms: properties.ms,
            aex: properties.aex,
            a_perp: properties.a_perp,
            tc: properties.tc,
            alpha: properties.alpha,
            dind: properties.dind,
            dbulk: properties.dbulk,
            density_kg_m3: properties.density_kg_m3,
            elastic_symmetry: properties.elastic_symmetry,
            youngs_modulus_pa: properties.youngs_modulus_pa,
            poissons_ratio: properties.poissons_ratio,
            c11_pa: properties.c11_pa,
            c12_pa: properties.c12_pa,
            c44_pa: properties.c44_pa,
            c13_pa: properties.c13_pa,
            c33_pa: properties.c33_pa,
            c14_pa: properties.c14_pa,
            c22_pa: properties.c22_pa,
            c23_pa: properties.c23_pa,
            c55_pa: properties.c55_pa,
            c66_pa: properties.c66_pa,
            voigt_21_pa: properties.voigt_21_pa,
            crystal_rotation_so3: properties.crystal_rotation_so3,
            mechanical_damping_eta_m_per_s: properties.mechanical_damping_eta_m_per_s,
            mechanical_damping: properties.mechanical_damping.clone(),
            magnetoelastic_kind: properties.magnetoelastic_kind,
            b1_j_m3: properties.b1_j_m3,
            b2_j_m3: properties.b2_j_m3,
            b3_j_m3: properties.b3_j_m3,
            b4_j_m3: properties.b4_j_m3,
            lambda_s: properties.lambda_s,
            lambda_100: properties.lambda_100,
            lambda_111: properties.lambda_111,
            anisotropy_reference: properties.anisotropy_reference,
            include_lattice_rotation: properties.include_lattice_rotation,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialReferenceResource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub citation: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(try_from = "MaterialLibraryWriteRequestWire")]
pub struct MaterialLibraryWriteRequest {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub material_class: MaterialClass,
    pub properties: MaterialPropertiesResource,
    #[serde(default)]
    pub references: Vec<MaterialReferenceResource>,
    #[serde(default)]
    pub source: Option<SceneMaterialSource>,
    /// Name of the project from which the draft was copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project: Option<String>,
}

#[derive(Deserialize)]
struct MaterialLibraryWriteRequestWire {
    #[serde(default)]
    id: Option<String>,
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    material_class: MaterialClass,
    properties: MaterialPropertiesResource,
    #[serde(default)]
    references: Vec<MaterialReferenceResource>,
    #[serde(default)]
    source: Option<SceneMaterialSource>,
    #[serde(default)]
    source_project: Option<String>,
}

impl TryFrom<MaterialLibraryWriteRequestWire> for MaterialLibraryWriteRequest {
    type Error = String;

    fn try_from(wire: MaterialLibraryWriteRequestWire) -> std::result::Result<Self, Self::Error> {
        if wire.material_class != MaterialClass::ElasticSolid && wire.properties.alpha.is_none() {
            return Err("missing field `alpha` for ferromagnet or magnetoelastic material".into());
        }
        Ok(Self {
            id: wire.id,
            name: wire.name,
            summary: wire.summary,
            material_class: wire.material_class,
            properties: wire.properties,
            references: wire.references,
            source: wire.source,
            source_project: wire.source_project,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialLibraryEntryResource {
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub summary: Option<String>,
    pub kind: SceneMaterialSourceKind,
    #[serde(default)]
    pub material_class: MaterialClass,
    pub properties: MaterialPropertiesResource,
    pub references: Vec<MaterialReferenceResource>,
    pub source: Option<SceneMaterialSource>,
    /// Name of the project from which the draft was copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_project: Option<String>,
}
impl MaterialLibraryEntryResource {
    pub fn source_snapshot(&self) -> SceneMaterialSource {
        SceneMaterialSource {
            catalog_id: self.id.clone(),
            catalog_revision: self.revision,
            name: self.name.clone(),
            kind: self.kind.clone(),
            material_class: self.material_class,
            properties: SceneMaterialSourceProperties::from(&self.properties),
            version: None,
            references: self
                .references
                .iter()
                .map(|reference| SceneMaterialReference {
                    label: reference.label.clone(),
                    url: reference.url.clone(),
                    citation: reference.citation.clone(),
                })
                .collect(),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialLibraryResource {
    pub revision: u64,
    pub entries: Vec<MaterialLibraryEntryResource>,
    pub versions: Vec<PublishedMaterialVersion>,
}

/// The entry clock protects edits; the catalog clock invalidates shared readers.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MaterialLibraryMutationResource {
    pub catalog_revision: u64,
    #[serde(flatten)]
    pub material: MaterialLibraryEntryResource,
}

pub struct MaterialLibraryStore {
    connection: Connection,
}
const APPLICATION_ID: i64 = 0x464d4d4c;
const SCHEMA_V1_SQL: &str = "
    CREATE TABLE catalog_state (singleton INTEGER PRIMARY KEY CHECK(singleton=1), revision INTEGER NOT NULL CHECK(revision>0));
    INSERT INTO catalog_state VALUES(1,1);
    CREATE TABLE material_entries (id TEXT PRIMARY KEY, revision INTEGER NOT NULL CHECK(revision>0), document TEXT NOT NULL);
    PRAGMA user_version=1;
";
const SCHEMA_V2_SQL: &str = "
    CREATE TABLE published_material_versions (
        family TEXT NOT NULL,
        version TEXT NOT NULL,
        revision INTEGER NOT NULL CHECK(revision>0),
        document TEXT NOT NULL,
        PRIMARY KEY (family,version)
    );
    PRAGMA user_version=2;
";

pub fn default_material_library_path() -> crate::Result<PathBuf> {
    crate::default_database_path().map(|path| path.with_file_name("material-library.sqlite3"))
}

fn database_identity(connection: &Connection) -> Result<(i64, i64)> {
    let application_id = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    let version = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok((application_id, version))
}

fn unsupported_database() -> MaterialLibraryError {
    MaterialLibraryError::Storage(anyhow::anyhow!(
        "unsupported material database version or identity; original file preserved"
    ))
}

impl MaterialLibraryStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| MaterialLibraryError::Storage(error.into()))?;
        }
        let mut connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(5))?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        match database_identity(&transaction)? {
            (0, 0) => {
                let tables: i64 = transaction.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
                    [],
                    |row| row.get(0),
                )?;
                if tables != 0 {
                    return Err(unsupported_database());
                }
                transaction.execute_batch(SCHEMA_V1_SQL)?;
                transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
                transaction.execute_batch(SCHEMA_V2_SQL)?;
            }
            (APPLICATION_ID, 1) => transaction.execute_batch(SCHEMA_V2_SQL)?,
            (APPLICATION_ID, 2) => (),
            _ => return Err(unsupported_database()),
        }
        transaction.commit()?;
        Ok(Self { connection })
    }

    pub fn list(&self) -> Result<MaterialLibraryResource> {
        let transaction = self.connection.unchecked_transaction()?;
        let revision: u64 = transaction.query_row(
            "SELECT revision FROM catalog_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        let mut entries = builtin_entries();
        {
            let mut statement = transaction
                .prepare("SELECT id,revision,document FROM material_entries ORDER BY id")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let id: String = row.get(0)?;
                let revision = row.get(1)?;
                let document: String = row.get(2)?;
                entries.push(decode_entry(&id, revision, &document)?);
            }
        }
        let versions = versions::read_versions(&transaction, usize::MAX)?;
        transaction.commit()?;
        Ok(MaterialLibraryResource {
            revision,
            entries,
            versions,
        })
    }

    pub fn create(
        &mut self,
        request: MaterialLibraryWriteRequest,
    ) -> Result<MaterialLibraryEntryResource> {
        self.create_with_revision(request)
            .map(|result| result.material)
    }

    pub fn create_with_revision(
        &mut self,
        request: MaterialLibraryWriteRequest,
    ) -> Result<MaterialLibraryMutationResource> {
        let id = request
            .id
            .clone()
            .unwrap_or_else(|| format!("custom:{}", uuid::Uuid::new_v4()));
        if id.starts_with(PUBLISHED_MATERIAL_ID_PREFIX) {
            return Err(MaterialLibraryError::Invalid(
                "custom:published: is reserved for published material versions".into(),
            ));
        }
        let mut entry = entry_from_request(&id, 1, request)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if transaction
            .query_row("SELECT 1 FROM material_entries WHERE id=?1", [&id], |_| {
                Ok(())
            })
            .optional()?
            .is_some()
        {
            return Err(MaterialLibraryError::Conflict(format!(
                "material id conflict: {id}"
            )));
        }
        // A reused custom ID must never accept an old lifetime's edit token.
        // The catalog clock is greater than every entry clock at creation.
        let catalog_revision = advance_revision(&transaction)?;
        entry.revision = catalog_revision;
        transaction.execute(
            "INSERT INTO material_entries(id,revision,document) VALUES(?1,?2,?3)",
            params![entry.id, entry.revision, serde_json::to_string(&entry)?],
        )?;
        transaction.commit()?;
        Ok(MaterialLibraryMutationResource {
            catalog_revision,
            material: entry,
        })
    }

    pub fn update(
        &mut self,
        id: &str,
        request: MaterialLibraryWriteRequest,
        expected_revision: u64,
    ) -> Result<MaterialLibraryEntryResource> {
        self.update_with_revision(id, request, expected_revision)
            .map(|result| result.material)
    }

    pub fn update_with_revision(
        &mut self,
        id: &str,
        mut request: MaterialLibraryWriteRequest,
        expected_revision: u64,
    ) -> Result<MaterialLibraryMutationResource> {
        require_custom_id(id)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (revision, document): (u64, String) = transaction
            .query_row(
                "SELECT revision,document FROM material_entries WHERE id=?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or_else(|| MaterialLibraryError::NotFound(format!("material not found: {id}")))?;
        if revision != expected_revision {
            return Err(MaterialLibraryError::Conflict(
                "material revision conflict; reload before saving".into(),
            ));
        }
        let stored = decode_entry(id, revision, &document)?;
        if request.source.is_some() && request.source != stored.source {
            return Err(MaterialLibraryError::Invalid(
                "material source cannot change; create a new variant instead".into(),
            ));
        }
        if request.source_project.is_some() && request.source_project != stored.source_project {
            return Err(MaterialLibraryError::Invalid(
                "material source project cannot change; create a new variant instead".into(),
            ));
        }
        request.source = stored.source;
        request.source_project = stored.source_project;
        let revision = revision
            .checked_add(1)
            .ok_or_else(|| MaterialLibraryError::Conflict("material revision exhausted".into()))?;
        let entry = entry_from_request(id, revision, request)?;
        transaction.execute(
            "UPDATE material_entries SET revision=?1,document=?2 WHERE id=?3",
            params![revision, serde_json::to_string(&entry)?, id],
        )?;
        let catalog_revision = advance_revision(&transaction)?;
        transaction.commit()?;
        Ok(MaterialLibraryMutationResource {
            catalog_revision,
            material: entry,
        })
    }

    pub fn delete(&mut self, id: &str, expected_revision: u64) -> Result<u64> {
        require_custom_id(id)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let revision = transaction
            .query_row(
                "SELECT revision FROM material_entries WHERE id=?1",
                [id],
                |row| row.get::<_, u64>(0),
            )
            .optional()?
            .ok_or_else(|| MaterialLibraryError::NotFound(format!("material not found: {id}")))?;
        if revision != expected_revision {
            return Err(MaterialLibraryError::Conflict(
                "material revision conflict; reload before deleting".into(),
            ));
        }
        transaction.execute("DELETE FROM material_entries WHERE id=?1", [id])?;
        let revision = advance_revision(&transaction)?;
        transaction.commit()?;
        Ok(revision)
    }
}
fn advance_revision(transaction: &rusqlite::Transaction<'_>) -> Result<u64> {
    transaction.execute(
        "UPDATE catalog_state SET revision=revision+1 WHERE singleton=1",
        [],
    )?;
    Ok(transaction.query_row(
        "SELECT revision FROM catalog_state WHERE singleton=1",
        [],
        |row| row.get(0),
    )?)
}
fn require_custom_id(id: &str) -> Result<()> {
    if id.starts_with("builtin:") {
        return Err(MaterialLibraryError::Conflict(
            "built-in materials are read-only; create a variant".into(),
        ));
    }
    if !id.starts_with("custom:")
        || id.len() <= 7
        || id.len() > 160
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b":_-".contains(&byte))
    {
        return Err(MaterialLibraryError::Invalid("custom material id must use custom: followed by letters, digits, hyphens or underscores".into()));
    }
    Ok(())
}
fn entry_from_request(
    id: &str,
    revision: u64,
    request: MaterialLibraryWriteRequest,
) -> Result<MaterialLibraryEntryResource> {
    require_custom_id(id)?;
    if request.id.as_deref().is_some_and(|value| value != id) {
        return Err(MaterialLibraryError::Invalid(
            "material id cannot change".into(),
        ));
    }
    let entry = MaterialLibraryEntryResource {
        id: id.to_owned(),
        revision,
        name: request.name.trim().to_owned(),
        summary: request
            .summary
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty()),
        kind: if request.source.is_some() {
            SceneMaterialSourceKind::Modified
        } else {
            SceneMaterialSourceKind::Custom
        },
        material_class: request.material_class,
        properties: request.properties,
        references: request.references,
        source: request.source,
        source_project: request.source_project,
    };
    validate_entry(&entry)?;
    Ok(entry)
}
fn decode_entry(id: &str, revision: u64, document: &str) -> Result<MaterialLibraryEntryResource> {
    let entry: MaterialLibraryEntryResource = serde_json::from_str(document)?;
    if entry.id != id || entry.revision != revision {
        return Err(MaterialLibraryError::Storage(anyhow::anyhow!(
            "stored material {id} has inconsistent identity or revision"
        )));
    }
    validate_entry(&entry).map_err(|error| {
        MaterialLibraryError::Storage(anyhow::anyhow!("invalid stored material {id}: {error}"))
    })?;
    Ok(entry)
}

fn validate_entry(entry: &MaterialLibraryEntryResource) -> Result<()> {
    if entry.name.is_empty() || entry.name.chars().count() > 240 {
        return Err(MaterialLibraryError::Invalid(
            "material name must contain 1 to 240 characters".into(),
        ));
    }
    if entry.summary.as_ref().is_some_and(|text| text.len() > 8192) {
        return Err(MaterialLibraryError::Invalid(
            "material summary is too long".into(),
        ));
    }
    validate_properties_for_class(entry.material_class, &entry.properties, false)?;
    validate_references(&entry.references)?;
    if let Some(source) = &entry.source {
        validate_material_source(source).map_err(MaterialLibraryError::Invalid)?;
    }
    if let Some(project) = &entry.source_project {
        validate_material_source_project(project).map_err(MaterialLibraryError::Invalid)?;
    }
    Ok(())
}

pub fn validate_properties_for_class(
    material_class: MaterialClass,
    properties: &MaterialPropertiesResource,
    require_publish_complete: bool,
) -> Result<()> {
    let source_properties = SceneMaterialSourceProperties::from(properties);
    validate_material_properties_for_class(
        material_class,
        &source_properties,
        require_publish_complete,
    )
    .map_err(MaterialLibraryError::Invalid)
}

pub fn validate_properties(properties: &MaterialPropertiesResource) -> Result<()> {
    validate_properties_for_class(MaterialClass::Ferromagnet, properties, false)
}
fn validate_references(references: &[MaterialReferenceResource]) -> Result<()> {
    let values = references
        .iter()
        .map(|reference| SceneMaterialReference {
            label: reference.label.clone(),
            url: reference.url.clone(),
            citation: reference.citation.clone(),
        })
        .collect::<Vec<_>>();
    fullmag_authoring::validate_material_references(&values).map_err(MaterialLibraryError::Invalid)
}
fn doi_ref(label: &str, doi: &str) -> MaterialReferenceResource {
    MaterialReferenceResource {
        label: Some(label.into()),
        url: Some(format!("https://doi.org/{doi}")),
        citation: None,
    }
}

fn builtin_entries() -> Vec<MaterialLibraryEntryResource> {
    const SEED_SUMMARY: &str =
        "Seed parameters; verify suitability for your sample and conditions. References do not certify every parameter.";
    vec![
        MaterialLibraryEntryResource {
            id: "builtin:permalloy".into(),
            revision: 1,
            name: "Permalloy Ni80Fe20".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::Magnetoelastic,
            properties: MaterialPropertiesResource {
                ms: Some(800_000.0),
                aex: Some(1.3e-11),
                alpha: Some(0.01),
                density_kg_m3: Some(8700.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Isotropic),
                youngs_modulus_pa: Some(200.0e9),
                poissons_ratio: Some(0.30),
                magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Isotropic),
                lambda_s: Some(1.0e-6),
                anisotropy_reference: Some(MaterialAnisotropyReference::StressFree),
                include_lattice_rotation: Some(true),
                ..Default::default()
            },
            references: vec![
                doi_ref("Magnetic reference", "10.1063/1.3072096"),
                doi_ref(
                    "Elastic & magnetoelastic reference (Klokholm & Aboaf, J. Appl. Phys. 52, 2474, 1981)",
                    "10.1063/1.328971",
                ),
            ],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:cofeb".into(),
            revision: 1,
            name: "CoFeB".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::Magnetoelastic,
            properties: MaterialPropertiesResource {
                ms: Some(1_000_000.0),
                aex: Some(1.5e-11),
                alpha: Some(0.008),
                density_kg_m3: Some(7700.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Isotropic),
                youngs_modulus_pa: Some(160.0e9),
                poissons_ratio: Some(0.30),
                magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Isotropic),
                lambda_s: Some(30.0e-6),
                anisotropy_reference: Some(MaterialAnisotropyReference::StressFree),
                include_lattice_rotation: Some(true),
                ..Default::default()
            },
            references: vec![
                doi_ref("Magnetic reference", "10.1063/1.2711781"),
                doi_ref(
                    "Elastic & magnetoelastic reference (Gueye et al., Appl. Phys. Lett. 105, 062409, 2014)",
                    "10.1063/1.4893157",
                ),
            ],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:yig".into(),
            revision: 1,
            name: "YIG".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::Magnetoelastic,
            properties: MaterialPropertiesResource {
                ms: Some(140_000.0),
                aex: Some(3.7e-12),
                alpha: Some(1e-4),
                density_kg_m3: Some(5170.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(269.0e9),
                c12_pa: Some(107.7e9),
                c44_pa: Some(76.4e9),
                magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Cubic),
                b1_j_m3: Some(0.348e6),
                b2_j_m3: Some(0.696e6),
                anisotropy_reference: Some(MaterialAnisotropyReference::StressFree),
                include_lattice_rotation: Some(true),
                ..Default::default()
            },
            references: vec![
                doi_ref("Magnetic reference", "10.1109/TMAG.1988.194098"),
                doi_ref(
                    "Elastic & magnetoelastic reference (Clark & Strakna, J. Appl. Phys. 32, 1172, 1961)",
                    "10.1063/1.1736184",
                ),
            ],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:nickel".into(),
            revision: 1,
            name: "Ni".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::Magnetoelastic,
            properties: MaterialPropertiesResource {
                ms: Some(485_000.0),
                aex: Some(8e-12),
                alpha: Some(0.03),
                density_kg_m3: Some(8908.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(254.0e9),
                c12_pa: Some(155.0e9),
                c44_pa: Some(122.0e9),
                magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Cubic),
                b1_j_m3: Some(6.831e6),
                b2_j_m3: Some(8.784e6),
                anisotropy_reference: Some(MaterialAnisotropyReference::StressFree),
                include_lattice_rotation: Some(true),
                ..Default::default()
            },
            references: vec![
                doi_ref("Magnetic reference", "10.1103/RevModPhys.17.15"),
                doi_ref(
                    "Elastic constants (Alers, Neighbours & Sato, J. Phys. Chem. Solids 13, 40, 1960)",
                    "10.1016/0022-3697(60)90125-6",
                ),
                doi_ref(
                    "Magnetoelastic coupling (Lee, Rep. Prog. Phys. 18, 184, 1955)",
                    "10.1088/0034-4885/18/1/305",
                ),
            ],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:iron".into(),
            revision: 1,
            name: "Fe".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::Magnetoelastic,
            properties: MaterialPropertiesResource {
                ms: Some(1_700_000.0),
                aex: Some(2.1e-11),
                alpha: Some(0.002),
                density_kg_m3: Some(7874.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(231.4e9),
                c12_pa: Some(134.7e9),
                c44_pa: Some(116.4e9),
                magnetoelastic_kind: Some(MaterialMagnetoelasticKind::Cubic),
                b1_j_m3: Some(-3.43e6),
                b2_j_m3: Some(7.83e6),
                anisotropy_reference: Some(MaterialAnisotropyReference::StressFree),
                include_lattice_rotation: Some(true),
                ..Default::default()
            },
            references: vec![
                doi_ref("Magnetic reference", "10.1063/1.1724669"),
                doi_ref(
                    "Elastic constants (Rayne & Chandrasekhar, Phys. Rev. 122, 1714, 1961)",
                    "10.1103/PhysRev.122.1714",
                ),
                doi_ref(
                    "Magnetoelastic coupling (Sander, Rep. Prog. Phys. 62, 809, 1999)",
                    "10.1088/0034-4885/62/5/204",
                ),
            ],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:ggg".into(),
            revision: 1,
            name: "GGG (Gd3Ga5O12)".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::ElasticSolid,
            properties: MaterialPropertiesResource {
                density_kg_m3: Some(7080.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(285.7e9),
                c12_pa: Some(114.9e9),
                c44_pa: Some(90.2e9),
                ..Default::default()
            },
            references: vec![doi_ref(
                "Elastic constants (Graham & Chang, J. Appl. Phys. 41, 2247, 1970)",
                "10.1063/1.1659195",
            )],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:sio2".into(),
            revision: 1,
            name: "Fused Silica (SiO2)".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::ElasticSolid,
            properties: MaterialPropertiesResource {
                density_kg_m3: Some(2200.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Isotropic),
                youngs_modulus_pa: Some(73.0e9),
                poissons_ratio: Some(0.17),
                ..Default::default()
            },
            references: vec![doi_ref(
                "Elastic constants (Royer & Dieulesaint, Elastic Waves in Solids I, Springer, 2000)",
                "10.1007/978-3-662-06938-7",
            )],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:silicon".into(),
            revision: 1,
            name: "Silicon (Si)".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::ElasticSolid,
            properties: MaterialPropertiesResource {
                density_kg_m3: Some(2329.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Cubic),
                c11_pa: Some(165.7e9),
                c12_pa: Some(63.9e9),
                c44_pa: Some(79.6e9),
                ..Default::default()
            },
            references: vec![doi_ref(
                "Elastic constants (Hopcroft, Nix & Kenny, J. Microelectromech. Syst. 19, 229, 2010)",
                "10.1109/JMEMS.2009.2039697",
            )],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:aluminum".into(),
            revision: 1,
            name: "Aluminum (Al)".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::ElasticSolid,
            properties: MaterialPropertiesResource {
                density_kg_m3: Some(2700.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Isotropic),
                youngs_modulus_pa: Some(70.0e9),
                poissons_ratio: Some(0.35),
                ..Default::default()
            },
            references: vec![doi_ref(
                "Elastic constants (Ledbetter & Naimon, J. Phys. Chem. Ref. Data 3, 897, 1974)",
                "10.1063/1.3253150",
            )],
            source: None,
            source_project: None,
        },
        MaterialLibraryEntryResource {
            id: "builtin:yz_linbo3".into(),
            revision: 1,
            name: "Lithium Niobate (YZ-LiNbO3)".into(),
            summary: Some(SEED_SUMMARY.into()),
            kind: SceneMaterialSourceKind::Builtin,
            material_class: MaterialClass::ElasticSolid,
            properties: MaterialPropertiesResource {
                density_kg_m3: Some(4647.0),
                elastic_symmetry: Some(MaterialElasticSymmetry::Trigonal3m),
                c11_pa: Some(203.0e9),
                c12_pa: Some(53.0e9),
                c13_pa: Some(75.0e9),
                c14_pa: Some(9.0e9),
                c33_pa: Some(245.0e9),
                c44_pa: Some(60.0e9),
                ..Default::default()
            },
            references: vec![doi_ref(
                "Elastic constants (Warner, Onoe & Coquin, J. Acoust. Soc. Am. 42, 1223, 1967)",
                "10.1121/1.1910709",
            )],
            source: None,
            source_project: None,
        },
    ]
}

fn builtin_entry(family: &str) -> Option<MaterialLibraryEntryResource> {
    let id = format!("builtin:{family}");
    builtin_entries().into_iter().find(|entry| entry.id == id)
}

#[cfg(test)]
#[path = "material_catalog_tests.rs"]
mod tests;
