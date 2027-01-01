//! Wire encoding errors and closed domain error envelopes (`isError = true`).

use crate::limits::OBSERVER_SCHEMA_VERSION;
use fullmag_application::agent_control::{validate_domain_id, ReadError};
use serde::{Deserialize, Serialize};
use std::fmt::{self, Display};

/// Failure during wire serialization, schema/invariant verification, or byte-budgeting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WireError {
    InvalidRequestId(String),
    InvalidDomainIdentifier(String),
    InvalidObservationState(String),
    NonFiniteFloat,
    ResultTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    SerializationFailed(String),
}

impl Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequestId(msg) => write!(f, "invalid request id: {msg}"),
            Self::InvalidDomainIdentifier(msg) => write!(f, "invalid domain identifier: {msg}"),
            Self::InvalidObservationState(msg) => write!(f, "invalid observation invariant: {msg}"),
            Self::NonFiniteFloat => write!(f, "non-finite float rejected on MCP wire"),
            Self::ResultTooLarge {
                actual_bytes,
                max_bytes,
            } => write!(
                f,
                "wire response ({actual_bytes} bytes) exceeds budget ({max_bytes} bytes)"
            ),
            Self::SerializationFailed(msg) => write!(f, "serialization failed: {msg}"),
        }
    }
}

impl std::error::Error for WireError {}

/// Closed error payload inside `{schema, request_id, error}` (`additionalProperties: false`).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DomainErrorBody {
    pub code: String,
    pub retryable: bool,
    pub next_action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic_id: Option<String>,
}

/// Top-level structured error envelope returned with `isError = true`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireErrorEnvelope {
    pub schema: String,
    pub request_id: String,
    pub error: DomainErrorBody,
}

/// Build a closed, schema-compliant domain error envelope with zero foreign context.
pub fn domain_error_envelope(
    request_id: &str,
    error: &ReadError,
) -> Result<WireErrorEnvelope, WireError> {
    validate_domain_id(request_id, "request_id")
        .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;

    let (retry_after_ms, diagnostic_id) = match error {
        ReadError::ObservationBusy { retry_after_ms }
        | ReadError::AdmissionClosed { retry_after_ms } => (*retry_after_ms, None),
        ReadError::IntegrityMismatch { diagnostic_id } => {
            validate_domain_id(diagnostic_id, "diagnostic_id")
                .map_err(|e| WireError::InvalidDomainIdentifier(e.to_string()))?;
            (None, Some(diagnostic_id.clone()))
        }
        _ => (None, None),
    };

    Ok(WireErrorEnvelope {
        schema: OBSERVER_SCHEMA_VERSION.to_owned(),
        request_id: request_id.to_owned(),
        error: DomainErrorBody {
            code: error.code().to_owned(),
            retryable: error.retryable(),
            next_action: error.next_action().to_owned(),
            retry_after_ms,
            diagnostic_id,
        },
    })
}
