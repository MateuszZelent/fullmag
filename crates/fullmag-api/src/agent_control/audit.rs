//! Bounded secret-free in-memory audit ring for MCP observer operations (P03).
//!
//! Stores up to `MAX_AUDIT_ENTRIES` (1000) records with anonymized grant/scope
//! digests only. Raw tokens, arguments, response payloads, and free-form names
//! never enter this ring.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use sha2::{Digest, Sha256};

pub const MAX_AUDIT_ENTRIES: usize = 1000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct AuditRecord {
    pub timestamp_unix_ms: u64,
    pub request_id: String,
    pub grant_id_hash: Option<String>,
    pub action: String,
    pub policy_revision: u64,
    pub outcome: String,
    pub scope_hash: Option<String>,
    pub duration_ms: u64,
    pub response_bytes: u64,
}

#[derive(Debug, Default)]
pub(crate) struct AuditRing {
    entries: Mutex<VecDeque<AuditRecord>>,
}

impl AuditRing {
    pub(crate) fn new() -> Self {
        Self {
            entries: Mutex::new(VecDeque::with_capacity(MAX_AUDIT_ENTRIES)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &self,
        request_id: &str,
        grant_id: Option<&str>,
        action: &str,
        policy_revision: u64,
        outcome: &str,
        scope_material: Option<&str>,
        duration_ms: u64,
        response_bytes: u64,
    ) {
        let timestamp_unix_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);

        let record = AuditRecord {
            timestamp_unix_ms,
            request_id: sanitize_bounded_token(request_id, 128),
            grant_id_hash: grant_id.map(anonymize_digest_prefix),
            action: sanitize_bounded_token(action, 64),
            policy_revision,
            outcome: sanitize_bounded_token(outcome, 64),
            scope_hash: scope_material.map(anonymize_digest_prefix),
            duration_ms,
            response_bytes,
        };

        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.len() >= MAX_AUDIT_ENTRIES {
            guard.pop_front();
        }
        guard.push_back(record);
    }

    #[allow(dead_code)]
    pub(crate) fn snapshot(&self) -> Vec<AuditRecord> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .cloned()
            .collect()
    }
}

fn anonymize_digest_prefix(value: &str) -> String {
    let digest = Sha256::digest(value.as_bytes());
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn sanitize_bounded_token(raw: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_len));
    for ch in raw.chars() {
        if out.len() + ch.len_utf8() > max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':') {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}
