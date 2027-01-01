//! Transport-neutral identity, authorization scope, revision pinning, and
//! canonical wire-boundary numeric types for `agent_control`.
//!
//! This module deliberately has zero HTTP, Axum, Tower, or MCP SDK dependencies.

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;
use std::fmt::{self, Display};

/// Fixed audience string for the local `observer.v1` profile.
pub const OBSERVER_AUDIENCE: &str = "fullmag-mcp-observer";

/// Maximum UTF-8 byte length for any domain identifier on the MCP boundary.
pub const MAX_DOMAIN_ID_BYTES: usize = 256;

/// Maximum ASCII character length for opaque pagination cursor handles.
pub const MAX_CURSOR_HANDLE_CHARS: usize = 128;

/// Validation error for bounded identity and numeric primitives.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IdentityError {
    Empty(&'static str),
    TooLong {
        field: &'static str,
        max_bytes: usize,
        actual_bytes: usize,
    },
    InvalidChars(&'static str),
    InvalidDecimalU64(String),
    NonFiniteFloat,
    InvalidSha256(String),
}

impl Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty(field) => write!(f, "{field} must not be empty"),
            Self::TooLong {
                field,
                max_bytes,
                actual_bytes,
            } => write!(
                f,
                "{field} exceeds maximum length ({actual_bytes} > {max_bytes} bytes)"
            ),
            Self::InvalidChars(field) => write!(f, "{field} contains invalid characters"),
            Self::InvalidDecimalU64(raw) => write!(f, "invalid canonical decimal u64: {raw:?}"),
            Self::NonFiniteFloat => write!(f, "float value must be finite (no NaN or Infinity)"),
            Self::InvalidSha256(raw) => write!(f, "invalid 64-hex sha256 digest: {raw:?}"),
        }
    }
}

impl std::error::Error for IdentityError {}

/// Validate a bounded non-empty domain identifier (<= 256 UTF-8 bytes, no ASCII control chars).
pub fn validate_domain_id(value: &str, field: &'static str) -> Result<(), IdentityError> {
    if value.is_empty() {
        return Err(IdentityError::Empty(field));
    }
    if value.len() > MAX_DOMAIN_ID_BYTES {
        return Err(IdentityError::TooLong {
            field,
            max_bytes: MAX_DOMAIN_ID_BYTES,
            actual_bytes: value.len(),
        });
    }
    if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(IdentityError::InvalidChars(field));
    }
    Ok(())
}

/// Validate an opaque cursor handle (1..=128 URL-safe printable ASCII chars).
pub fn validate_cursor_handle(value: &str) -> Result<(), IdentityError> {
    if value.is_empty() {
        return Err(IdentityError::Empty("cursor"));
    }
    if value.len() > MAX_CURSOR_HANDLE_CHARS {
        return Err(IdentityError::TooLong {
            field: "cursor",
            max_bytes: MAX_CURSOR_HANDLE_CHARS,
            actual_bytes: value.len(),
        });
    }
    if !value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(IdentityError::InvalidChars("cursor"));
    }
    Ok(())
}

/// Validate a lowercase 64-character hex SHA-256 string.
pub fn validate_sha256_hex(value: &str) -> Result<(), IdentityError> {
    if value.len() != 64 || !value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(IdentityError::InvalidSha256(value.to_owned()));
    }
    Ok(())
}

/// Unsigned 64-bit integer encoded on the MCP boundary as a canonical base-10 string
/// (`"0"` or `[1-9][0-9]*` in `0..=18446744073709551615`), preventing precision loss
/// above JavaScript's `Number.MAX_SAFE_INTEGER` (`2^53 - 1`).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DecimalU64(u64);

impl DecimalU64 {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(u64::MAX);

    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn value(self) -> u64 {
        self.0
    }

    /// Parse a strict canonical decimal u64 string: no sign, no whitespace,
    /// no leading zeros except `"0"` itself, and within `0..=u64::MAX`.
    pub fn parse_canonical(raw: &str) -> Result<Self, IdentityError> {
        if raw.is_empty() {
            return Err(IdentityError::InvalidDecimalU64(raw.to_owned()));
        }
        if raw == "0" {
            return Ok(Self(0));
        }
        let bytes = raw.as_bytes();
        if bytes[0] == b'0' || !bytes.iter().all(u8::is_ascii_digit) {
            return Err(IdentityError::InvalidDecimalU64(raw.to_owned()));
        }
        raw.parse::<u64>()
            .map(Self)
            .map_err(|_| IdentityError::InvalidDecimalU64(raw.to_owned()))
    }
}

impl From<u64> for DecimalU64 {
    fn from(value: u64) -> Self {
        Self(value)
    }
}

impl From<DecimalU64> for u64 {
    fn from(value: DecimalU64) -> Self {
        value.0
    }
}

impl Display for DecimalU64 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Serialize for DecimalU64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0.to_string())
    }
}

impl<'de> Deserialize<'de> for DecimalU64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct DecimalU64Visitor;
        impl<'de> de::Visitor<'de> for DecimalU64Visitor {
            type Value = DecimalU64;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a canonical base-10 string representing a u64")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                DecimalU64::parse_canonical(value).map_err(E::custom)
            }
        }
        deserializer.deserialize_str(DecimalU64Visitor)
    }
}

/// Finite IEEE-754 `f64` wrapper that rejects `NaN` and `±Infinity` on both
/// construction and deserialization, and normalizes `-0.0` to `0.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FiniteF64(f64);

impl FiniteF64 {
    pub fn new(value: f64) -> Result<Self, IdentityError> {
        if !value.is_finite() {
            return Err(IdentityError::NonFiniteFloat);
        }
        // Normalize negative zero to canonical +0.0 for deterministic JSON output.
        let normalized = if value == 0.0 { 0.0 } else { value };
        Ok(Self(normalized))
    }

    pub const fn value(self) -> f64 {
        self.0
    }
}

impl TryFrom<f64> for FiniteF64 {
    type Error = IdentityError;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl Serialize for FiniteF64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if !self.0.is_finite() {
            return Err(serde::ser::Error::custom(
                "non-finite float cannot be serialized on MCP wire",
            ));
        }
        serializer.serialize_f64(self.0)
    }
}

impl<'de> Deserialize<'de> for FiniteF64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = f64::deserialize(deserializer)?;
        FiniteF64::new(value).map_err(de::Error::custom)
    }
}

/// Validated principal identifier (opaque, <= 256 UTF-8 bytes).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct PrincipalId(String);

impl PrincipalId {
    pub fn parse(value: impl Into<String>) -> Result<Self, IdentityError> {
        let value = value.into();
        validate_domain_id(&value, "principal_id")?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for PrincipalId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(de::Error::custom)
    }
}

/// Validated grant identifier (opaque, <= 256 UTF-8 bytes).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct GrantId(String);

impl GrantId {
    pub fn parse(value: impl Into<String>) -> Result<Self, IdentityError> {
        let value = value.into();
        validate_domain_id(&value, "grant_id")?;
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for GrantId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(de::Error::custom)
    }
}

/// Verified caller identity bound to an authorized grant.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Principal {
    pub principal_id: PrincipalId,
    pub audience: String,
}

impl Principal {
    pub fn new(
        principal_id: PrincipalId,
        audience: impl Into<String>,
    ) -> Result<Self, IdentityError> {
        let audience = audience.into();
        validate_domain_id(&audience, "audience")?;
        Ok(Self {
            principal_id,
            audience,
        })
    }
}

/// Closed set of permissions for the `observer.v1` profile in canonical catalog order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub enum ObserverPermission {
    #[serde(rename = "session.read")]
    SessionRead,
    #[serde(rename = "model.summary")]
    ModelSummary,
    #[serde(rename = "script.metadata")]
    ScriptMetadata,
    #[serde(rename = "execution.read")]
    ExecutionRead,
    #[serde(rename = "solver.read")]
    SolverRead,
    #[serde(rename = "performance.read")]
    PerformanceRead,
    #[serde(rename = "diagnostics.summary")]
    DiagnosticsSummary,
    #[serde(rename = "results.summary")]
    ResultsSummary,
}

impl ObserverPermission {
    /// All eight `observer.v1` permissions in canonical catalog order.
    pub const ALL: [Self; 8] = [
        Self::SessionRead,
        Self::ModelSummary,
        Self::ScriptMetadata,
        Self::ExecutionRead,
        Self::SolverRead,
        Self::PerformanceRead,
        Self::DiagnosticsSummary,
        Self::ResultsSummary,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SessionRead => "session.read",
            Self::ModelSummary => "model.summary",
            Self::ScriptMetadata => "script.metadata",
            Self::ExecutionRead => "execution.read",
            Self::SolverRead => "solver.read",
            Self::PerformanceRead => "performance.read",
            Self::DiagnosticsSummary => "diagnostics.summary",
            Self::ResultsSummary => "results.summary",
        }
    }
}

/// Active MCP profile attached to a grant (extensible for P10 `archive.v1`, etc.).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum GrantProfile {
    #[serde(rename = "observer.v1")]
    ObserverV1,
}

impl GrantProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ObserverV1 => "observer.v1",
        }
    }
}

/// Immutable pin binding a grant to one API instance, one live session, and both
/// its scientific epoch and request-scope epoch. Epochs remain opaque strings.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionPin {
    pub api_instance_id: String,
    pub session_id: String,
    pub session_epoch: String,
    pub request_scope_epoch: String,
}

impl SessionPin {
    pub fn validate(&self) -> Result<(), IdentityError> {
        validate_domain_id(&self.api_instance_id, "api_instance_id")?;
        validate_domain_id(&self.session_id, "session_id")?;
        validate_domain_id(&self.session_epoch, "session_epoch")?;
        validate_domain_id(&self.request_scope_epoch, "request_scope_epoch")?;
        Ok(())
    }
}

/// Secret-free projection of a verified grant used for catalog filtering,
/// cursor binding, and policy checks.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantView {
    pub grant_id: GrantId,
    pub principal: Principal,
    pub profile: GrantProfile,
    pub policy_revision: DecimalU64,
    pub permissions: BTreeSet<ObserverPermission>,
    pub session_pin: SessionPin,
}

impl GrantView {
    pub fn has_permission(&self, perm: ObserverPermission) -> bool {
        self.permissions.contains(&perm)
    }

    pub fn validate(&self) -> Result<(), IdentityError> {
        validate_domain_id(&self.principal.audience, "audience")?;
        self.session_pin.validate()?;
        Ok(())
    }
}

/// Canonical 9-key reference returned by `fm_get_session` and echoed as `expected`
/// by all remaining `observer.v1` tools. Absent optional links serialize as `null`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveRef {
    pub api_instance_id: String,
    pub session_id: String,
    pub session_epoch: String,
    pub request_scope_epoch: String,
    pub scene_revision: Option<DecimalU64>,
    pub script_revision: Option<DecimalU64>,
    pub run_id: Option<String>,
    pub attempt_id: Option<String>,
    pub ownership_epoch: Option<DecimalU64>,
}

impl LiveRef {
    pub fn validate(&self) -> Result<(), IdentityError> {
        validate_domain_id(&self.api_instance_id, "ref.api_instance_id")?;
        validate_domain_id(&self.session_id, "ref.session_id")?;
        validate_domain_id(&self.session_epoch, "ref.session_epoch")?;
        validate_domain_id(&self.request_scope_epoch, "ref.request_scope_epoch")?;
        if let Some(ref run_id) = self.run_id {
            validate_domain_id(run_id, "ref.run_id")?;
        }
        if let Some(ref attempt_id) = self.attempt_id {
            validate_domain_id(attempt_id, "ref.attempt_id")?;
        }
        Ok(())
    }

    /// Check whether this reference matches the immutable grant `SessionPin`.
    pub fn matches_session_pin(&self, pin: &SessionPin) -> bool {
        self.api_instance_id == pin.api_instance_id
            && self.session_id == pin.session_id
            && self.session_epoch == pin.session_epoch
            && self.request_scope_epoch == pin.request_scope_epoch
    }
}

/// Dependency revisions checked on post-await revalidation (`BoundRead::revalidate`)
/// so unrelated telemetry ticks never invalidate scene/model reads while relevant
/// revision/run/attempt changes fail closed.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RevisionSet {
    pub expected_scene_revision: Option<Option<DecimalU64>>,
    pub expected_script_revision: Option<Option<DecimalU64>>,
    pub expected_run_id: Option<Option<String>>,
    pub expected_attempt_id: Option<Option<String>>,
    pub expected_ownership_epoch: Option<Option<DecimalU64>>,
    pub expected_stage_id: Option<String>,
    pub expected_generation_id: Option<String>,
}

impl RevisionSet {
    pub fn for_session_only() -> Self {
        Self::default()
    }

    pub fn for_scene(scene_revision: Option<DecimalU64>) -> Self {
        Self {
            expected_scene_revision: Some(scene_revision),
            ..Self::default()
        }
    }

    pub fn for_script(
        scene_revision: Option<DecimalU64>,
        script_revision: Option<DecimalU64>,
    ) -> Self {
        Self {
            expected_scene_revision: Some(scene_revision),
            expected_script_revision: Some(script_revision),
            ..Self::default()
        }
    }

    pub fn for_run_attempt(
        run_id: Option<String>,
        attempt_id: Option<String>,
        ownership_epoch: Option<DecimalU64>,
    ) -> Self {
        Self {
            expected_run_id: Some(run_id),
            expected_attempt_id: Some(attempt_id),
            expected_ownership_epoch: Some(ownership_epoch),
            ..Self::default()
        }
    }
}

/// Verified caller and grant context injected into `Observer::read`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadContext {
    pub request_id: String,
    pub principal: Principal,
    pub grant_id: GrantId,
    pub profile: GrantProfile,
    pub policy_revision: DecimalU64,
    pub permissions: BTreeSet<ObserverPermission>,
    pub session_pin: SessionPin,
}

impl ReadContext {
    pub fn grant_view(&self) -> GrantView {
        GrantView {
            grant_id: self.grant_id.clone(),
            principal: self.principal.clone(),
            profile: self.profile,
            policy_revision: self.policy_revision,
            permissions: self.permissions.clone(),
            session_pin: self.session_pin.clone(),
        }
    }

    pub fn has_permission(&self, perm: ObserverPermission) -> bool {
        self.permissions.contains(&perm)
    }

    pub fn validate(&self) -> Result<(), IdentityError> {
        validate_domain_id(&self.request_id, "request_id")?;
        validate_domain_id(&self.principal.audience, "audience")?;
        self.session_pin.validate()?;
        Ok(())
    }
}
