//! Process-local scoped observer grant store, constant-time token verification,
//! and volatile-zeroized secret wrappers (P03).

use std::collections::{BTreeSet, VecDeque};
use std::fmt;
use std::sync::atomic::{compiler_fence, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::header::AUTHORIZATION;
use axum::http::HeaderMap;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use fullmag_application::agent_control::{
    DecimalU64, GrantId, GrantProfile, ObserverPermission, Principal, PrincipalId, ReadContext,
    SessionPin, OBSERVER_AUDIENCE,
};
use ring::constant_time::verify_slices_are_equal;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::router_v2::middleware::session_scope;

pub const BEARER_TOKEN_PREFIX: &str = "fmmcp_obs1_";
pub const GATEWAY_ATTESTATION_HEADER: &str = "x-fullmag-dev-gateway-attestation";
pub const INSTANCE_PIN_HEADER: &str = "x-fullmag-api-instance";

pub const DEFAULT_GRANT_TTL_SECONDS: u64 = 900;
pub const MIN_GRANT_TTL_SECONDS: u64 = 30;
pub const MAX_GRANT_TTL_SECONDS: u64 = 3600;
pub const DEFAULT_POLICY_REVISION: u64 = 1;
pub const MAX_ACTIVE_GRANTS: usize = 64;
pub const RATE_LIMIT_CALLS_PER_MINUTE: usize = 60;
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub const PREVIEW_TTL: Duration = Duration::from_secs(60);
pub const MAX_PENDING_PREVIEWS: usize = 32;

/// Redacted secret bytes wrapper that overwrites memory on drop and never
/// discloses plaintext via `Debug`, `Display`, or `Serialize`.
pub(crate) struct Secret {
    bytes: Vec<u8>,
}

impl Secret {
    pub(crate) fn new(raw: impl Into<Vec<u8>>) -> Self {
        Self { bytes: raw.into() }
    }

    pub(crate) fn expose_bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub(crate) fn expose_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.bytes).ok()
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.bytes);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([REDACTED])")
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

pub(crate) fn zeroize_bytes(bytes: &mut [u8]) {
    for slot in bytes.iter_mut() {
        // SAFETY: `slot` is a valid, aligned mutable reference to a `u8` inside `bytes`.
        unsafe { std::ptr::write_volatile(slot, 0) };
    }
    compiler_fence(Ordering::SeqCst);
}

/// Redacted UTF-8 string buffer that volatile-zeroizes its backing storage on drop.
#[derive(Deserialize)]
#[serde(transparent)]
pub(crate) struct ZeroizingString(String);

impl ZeroizingString {
    pub(crate) fn new(value: String) -> Self {
        Self(value)
    }

    pub(crate) fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

impl Drop for ZeroizingString {
    fn drop(&mut self) {
        // SAFETY: we immediately drop `self.0` right after zeroing all bytes;
        // zero bytes are valid UTF-8 and never observed as a string afterwards.
        let bytes = unsafe { self.0.as_bytes_mut() };
        zeroize_bytes(bytes);
    }
}

impl fmt::Debug for ZeroizingString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ZeroizingString([REDACTED])")
    }
}

impl fmt::Display for ZeroizingString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

fn sha256_digest(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(&Sha256::digest(bytes));
    out
}

fn wall_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuthError {
    Disabled,
    InvalidCredential,
    Expired,
    Revoked,
    WrongAudience,
    WrongInstance,
    DuplicateHeader,
    InvalidScope,
    InvalidRequest(String),
    CapacityExceeded,
    RngUnavailable,
    GrantNotFound,
    RateLimited { retry_after_secs: u64 },
}

#[derive(Clone, Debug)]
pub(crate) struct ApprovedBinding {
    pub principal_id: PrincipalId,
    pub audience: String,
    pub session_pin: SessionPin,
    pub permissions: BTreeSet<ObserverPermission>,
    pub ttl: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct GrantMetadata {
    pub grant_id: GrantId,
    pub principal_id: PrincipalId,
    pub audience: String,
    pub profile: GrantProfile,
    pub policy_revision: DecimalU64,
    pub api_instance_id: String,
    pub session_id: String,
    pub session_epoch: String,
    pub request_scope_epoch: String,
    pub permissions: Vec<ObserverPermission>,
    pub issued_at_unix_ms: DecimalU64,
    pub expires_at_unix_ms: DecimalU64,
    pub revoked: bool,
}

#[derive(Debug)]
pub(crate) struct IssuedGrant {
    pub metadata: GrantMetadata,
    pub bearer_token: Secret,
}

#[derive(Clone, Debug)]
pub(crate) struct StoredPreview {
    pub preview_id: String,
    pub context_id: u64,
    pub session_pin: SessionPin,
    pub principal_id: PrincipalId,
    pub ttl_seconds: u64,
    pub permissions: Vec<ObserverPermission>,
    pub expires_at: Instant,
}

struct StoredGrant {
    token_sha256: [u8; 32],
    metadata: GrantMetadata,
    permission_set: BTreeSet<ObserverPermission>,
    expires_at: Instant,
    recent_calls: VecDeque<Instant>,
}

type RevocationCallback = Arc<dyn Fn(&GrantId) + Send + Sync>;

struct GrantStoreInner {
    grants: Vec<StoredGrant>,
    previews: Vec<StoredPreview>,
    revocation_callbacks: Vec<RevocationCallback>,
    #[cfg(test)]
    fail_rng_for_test: bool,
}

pub(crate) struct GrantStore {
    enabled: bool,
    api_instance_id: String,
    gateway_token_sha256: [u8; 32],
    rng: SystemRandom,
    inner: Mutex<GrantStoreInner>,
}

impl fmt::Debug for GrantStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .inner
            .lock()
            .map(|g| g.grants.len())
            .unwrap_or(0);
        f.debug_struct("GrantStore")
            .field("enabled", &self.enabled)
            .field("api_instance_id", &self.api_instance_id)
            .field("gateway_token_sha256", &"[REDACTED_SHA256]")
            .field("grant_count", &count)
            .finish()
    }
}

impl GrantStore {
    #[allow(dead_code)]
    pub(crate) fn new_disabled() -> Self {
        Self {
            enabled: false,
            api_instance_id: String::new(),
            gateway_token_sha256: [0u8; 32],
            rng: SystemRandom::new(),
            inner: Mutex::new(GrantStoreInner {
                grants: Vec::new(),
                previews: Vec::new(),
                revocation_callbacks: Vec::new(),
                #[cfg(test)]
                fail_rng_for_test: false,
            }),
        }
    }

    pub(crate) fn new_observer(
        api_instance_id: impl Into<String>,
        gateway_token_sha256: [u8; 32],
    ) -> Self {
        Self {
            enabled: true,
            api_instance_id: api_instance_id.into(),
            gateway_token_sha256,
            rng: SystemRandom::new(),
            inner: Mutex::new(GrantStoreInner {
                grants: Vec::new(),
                previews: Vec::new(),
                revocation_callbacks: Vec::new(),
                #[cfg(test)]
                fail_rng_for_test: false,
            }),
        }
    }

    pub(crate) fn api_instance_id(&self) -> &str {
        &self.api_instance_id
    }

    #[allow(dead_code)]
    pub(crate) fn register_revocation_callback(&self, callback: RevocationCallback) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.revocation_callbacks.push(callback);
    }

    #[cfg(test)]
    pub(crate) fn set_fail_rng_for_test(&self, fail: bool) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.fail_rng_for_test = fail;
    }

    pub(crate) fn issue(&self, approved: ApprovedBinding) -> Result<IssuedGrant, AuthError> {
        self.issue_at(approved, Instant::now(), wall_unix_ms())
    }

    pub(crate) fn issue_at(
        &self,
        approved: ApprovedBinding,
        now: Instant,
        now_unix_ms: u64,
    ) -> Result<IssuedGrant, AuthError> {
        if !self.enabled {
            return Err(AuthError::Disabled);
        }
        if approved.audience != OBSERVER_AUDIENCE {
            return Err(AuthError::WrongAudience);
        }
        if approved.session_pin.api_instance_id != self.api_instance_id {
            return Err(AuthError::WrongInstance);
        }
        approved
            .session_pin
            .validate()
            .map_err(|e| AuthError::InvalidRequest(e.to_string()))?;

        let ttl_secs = approved.ttl.as_secs();
        if approved.ttl.subsec_nanos() != 0
            || !(MIN_GRANT_TTL_SECONDS..=MAX_GRANT_TTL_SECONDS).contains(&ttl_secs)
        {
            return Err(AuthError::InvalidRequest(format!(
                "ttl_seconds must be between {MIN_GRANT_TTL_SECONDS} and {MAX_GRANT_TTL_SECONDS}"
            )));
        }
        if !approved
            .permissions
            .contains(&ObserverPermission::SessionRead)
        {
            return Err(AuthError::InvalidRequest(
                "observer.v1 grant must include session.read permission".to_string(),
            ));
        }

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        #[cfg(test)]
        if guard.fail_rng_for_test {
            return Err(AuthError::RngUnavailable);
        }

        // Prune expired/revoked grants if approaching capacity.
        let active_count = guard
            .grants
            .iter()
            .filter(|g| !g.metadata.revoked && now < g.expires_at)
            .count();
        if active_count >= MAX_ACTIVE_GRANTS {
            return Err(AuthError::CapacityExceeded);
        }
        if guard.grants.len() >= MAX_ACTIVE_GRANTS * 2 {
            guard
                .grants
                .retain(|g| !g.metadata.revoked && now < g.expires_at);
        }

        let mut entropy = [0u8; 32];
        if self.rng.fill(&mut entropy).is_err() {
            zeroize_bytes(&mut entropy);
            return Err(AuthError::RngUnavailable);
        }
        let mut raw_token = String::with_capacity(BEARER_TOKEN_PREFIX.len() + 44);
        raw_token.push_str(BEARER_TOKEN_PREFIX);
        URL_SAFE_NO_PAD.encode_string(entropy, &mut raw_token);
        zeroize_bytes(&mut entropy);

        let token_sha256 = sha256_digest(raw_token.as_bytes());
        let bearer_token = Secret::new(raw_token.into_bytes());

        let grant_id = GrantId::parse(uuid::Uuid::new_v4().to_string())
            .map_err(|e| AuthError::InvalidRequest(e.to_string()))?;

        // Emit permissions in canonical catalog order.
        let ordered_permissions: Vec<ObserverPermission> = ObserverPermission::ALL
            .into_iter()
            .filter(|perm| approved.permissions.contains(perm))
            .collect();

        let expires_at_unix_ms = now_unix_ms.saturating_add(ttl_secs.saturating_mul(1000));
        let metadata = GrantMetadata {
            grant_id,
            principal_id: approved.principal_id,
            audience: approved.audience,
            profile: GrantProfile::ObserverV1,
            policy_revision: DecimalU64::new(DEFAULT_POLICY_REVISION),
            api_instance_id: approved.session_pin.api_instance_id,
            session_id: approved.session_pin.session_id,
            session_epoch: approved.session_pin.session_epoch,
            request_scope_epoch: approved.session_pin.request_scope_epoch,
            permissions: ordered_permissions,
            issued_at_unix_ms: DecimalU64::new(now_unix_ms),
            expires_at_unix_ms: DecimalU64::new(expires_at_unix_ms),
            revoked: false,
        };

        guard.grants.push(StoredGrant {
            token_sha256,
            metadata: metadata.clone(),
            permission_set: approved.permissions,
            expires_at: now + approved.ttl,
            recent_calls: VecDeque::with_capacity(RATE_LIMIT_CALLS_PER_MINUTE),
        });

        Ok(IssuedGrant {
            metadata,
            bearer_token,
        })
    }

    pub(crate) fn authorize(
        &self,
        credential: &Secret,
        request_id: String,
        now: Instant,
    ) -> Result<ReadContext, AuthError> {
        if !self.enabled {
            return Err(AuthError::Disabled);
        }
        let raw = credential.expose_bytes();
        if raw.is_empty() || raw.len() > 256 {
            return Err(AuthError::InvalidCredential);
        }
        let candidate_digest = sha256_digest(raw);

        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        // Scan every stored grant in constant time to avoid index-position timing leaks.
        let mut matched_idx: Option<usize> = None;
        for (idx, stored) in guard.grants.iter().enumerate() {
            if verify_slices_are_equal(&stored.token_sha256, &candidate_digest).is_ok() {
                matched_idx = Some(idx);
            }
        }
        let Some(idx) = matched_idx else {
            return Err(AuthError::InvalidCredential);
        };
        let stored = &mut guard.grants[idx];

        if stored.metadata.revoked {
            return Err(AuthError::Revoked);
        }
        if now >= stored.expires_at {
            return Err(AuthError::Expired);
        }
        if stored.metadata.audience != OBSERVER_AUDIENCE {
            return Err(AuthError::WrongAudience);
        }
        if stored.metadata.api_instance_id != self.api_instance_id {
            return Err(AuthError::WrongInstance);
        }

        // Enforce 60 calls/minute sliding-window rate limit per grant.
        while let Some(&front) = stored.recent_calls.front() {
            if now.saturating_duration_since(front) >= RATE_LIMIT_WINDOW {
                stored.recent_calls.pop_front();
            } else {
                break;
            }
        }
        if stored.recent_calls.len() >= RATE_LIMIT_CALLS_PER_MINUTE {
            let oldest = stored.recent_calls.front().copied().unwrap_or(now);
            let elapsed = now.saturating_duration_since(oldest);
            let remaining = RATE_LIMIT_WINDOW.saturating_sub(elapsed);
            // Round Retry-After UP (ceil) to full seconds (S03).
            let retry_after_secs = remaining
                .as_secs()
                .saturating_add(u64::from(remaining.subsec_nanos() > 0))
                .max(1);
            return Err(AuthError::RateLimited { retry_after_secs });
        }
        stored.recent_calls.push_back(now);

        let principal = Principal::new(
            stored.metadata.principal_id.clone(),
            stored.metadata.audience.clone(),
        )
        .map_err(|_| AuthError::InvalidCredential)?;

        let ctx = ReadContext {
            request_id,
            principal,
            grant_id: stored.metadata.grant_id.clone(),
            profile: stored.metadata.profile,
            policy_revision: stored.metadata.policy_revision,
            permissions: stored.permission_set.clone(),
            session_pin: SessionPin {
                api_instance_id: stored.metadata.api_instance_id.clone(),
                session_id: stored.metadata.session_id.clone(),
                session_epoch: stored.metadata.session_epoch.clone(),
                request_scope_epoch: stored.metadata.request_scope_epoch.clone(),
            },
        };
        ctx.validate()
            .map_err(|e| AuthError::InvalidRequest(e.to_string()))?;
        Ok(ctx)
    }

    pub(crate) fn authorize_headers(
        &self,
        headers: &HeaderMap,
        request_id: String,
        now: Instant,
    ) -> Result<ReadContext, AuthError> {
        if !self.enabled {
            return Err(AuthError::Disabled);
        }

        // Exactly one Authorization header required; duplicates fail closed.
        let mut auth_iter = headers.get_all(AUTHORIZATION).iter();
        let Some(auth_val) = auth_iter.next() else {
            return Err(AuthError::InvalidCredential);
        };
        if auth_iter.next().is_some() {
            return Err(AuthError::DuplicateHeader);
        }
        let auth_str = auth_val.to_str().map_err(|_| AuthError::InvalidCredential)?;
        let token = auth_str
            .strip_prefix("Bearer ")
            .or_else(|| auth_str.strip_prefix("bearer "))
            .ok_or(AuthError::InvalidCredential)?;
        if token.is_empty()
            || token.bytes().any(|b| b <= 0x20 || b == 0x7f)
            || !token.starts_with(BEARER_TOKEN_PREFIX)
        {
            return Err(AuthError::InvalidCredential);
        }

        // Check optional x-fullmag-api-instance header (must be unique and match if supplied).
        let mut inst_iter = headers.get_all(INSTANCE_PIN_HEADER).iter();
        let supplied_instance = match inst_iter.next() {
            None => None,
            Some(val) => {
                if inst_iter.next().is_some() {
                    return Err(AuthError::DuplicateHeader);
                }
                Some(val.to_str().map_err(|_| AuthError::WrongInstance)?)
            }
        };

        // Check optional x-fullmag-session-scope header (must be unique and canonical if supplied).
        let mut scope_iter = headers.get_all(session_scope::HEADER_NAME).iter();
        let supplied_scope = match scope_iter.next() {
            None => None,
            Some(val) => {
                if scope_iter.next().is_some() {
                    return Err(AuthError::DuplicateHeader);
                }
                let raw = val.to_str().map_err(|_| AuthError::InvalidScope)?;
                let parsed = session_scope::parse_expected_session_scope(raw)
                    .map_err(|_| AuthError::InvalidScope)?;
                Some(parsed)
            }
        };

        let secret = Secret::new(token.as_bytes().to_vec());
        let ctx = self.authorize(&secret, request_id, now)?;

        if let Some(inst) = supplied_instance {
            if inst != ctx.session_pin.api_instance_id {
                return Err(AuthError::WrongInstance);
            }
        }
        if let Some(scope) = supplied_scope {
            if scope.session_id != ctx.session_pin.session_id
                || scope.session_epoch != ctx.session_pin.session_epoch
                || scope.request_scope_epoch != ctx.session_pin.request_scope_epoch
            {
                return Err(AuthError::InvalidScope);
            }
        }
        Ok(ctx)
    }

    pub(crate) fn check_active(&self, grant_id: &GrantId, now: Instant) -> Result<(), AuthError> {
        if !self.enabled {
            return Err(AuthError::Disabled);
        }
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(stored) = guard
            .grants
            .iter()
            .find(|g| g.metadata.grant_id == *grant_id)
        else {
            return Err(AuthError::InvalidCredential);
        };
        if stored.metadata.revoked {
            return Err(AuthError::Revoked);
        }
        if now >= stored.expires_at {
            return Err(AuthError::Expired);
        }
        Ok(())
    }

    /// Revoke a grant immediately. Returns `Ok(true)` if newly revoked,
    /// `Ok(false)` if already revoked, or `Err(AuthError::GrantNotFound)`.
    pub(crate) fn revoke(&self, id: &GrantId) -> Result<bool, AuthError> {
        if !self.enabled {
            return Err(AuthError::Disabled);
        }
        let callbacks = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(stored) = guard.grants.iter_mut().find(|g| g.metadata.grant_id == *id) else {
                return Err(AuthError::GrantNotFound);
            };
            if stored.metadata.revoked {
                return Ok(false);
            }
            stored.metadata.revoked = true;
            guard.revocation_callbacks.clone()
        };
        for cb in callbacks {
            cb(id);
        }
        Ok(true)
    }

    pub(crate) fn revoke_all(&self) -> Vec<GrantId> {
        if !self.enabled {
            return Vec::new();
        }
        let (revoked_ids, callbacks) = {
            let mut guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut revoked = Vec::new();
            for stored in &mut guard.grants {
                if !stored.metadata.revoked {
                    stored.metadata.revoked = true;
                    revoked.push(stored.metadata.grant_id.clone());
                }
            }
            (revoked, guard.revocation_callbacks.clone())
        };
        for id in &revoked_ids {
            for cb in &callbacks {
                cb(id);
            }
        }
        revoked_ids
    }

    pub(crate) fn list(&self, now: Instant) -> Vec<GrantMetadata> {
        if !self.enabled {
            return Vec::new();
        }
        let guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .grants
            .iter()
            .filter(|g| !g.metadata.revoked && now < g.expires_at)
            .map(|g| g.metadata.clone())
            .collect()
    }

    pub(crate) fn verify_gateway_attestation(&self, headers: &HeaderMap) -> bool {
        if !self.enabled {
            return false;
        }
        let mut values = headers.get_all(GATEWAY_ATTESTATION_HEADER).iter();
        let Some(first) = values.next() else {
            return false;
        };
        if values.next().is_some() {
            return false;
        }
        let Ok(raw) = first.to_str() else {
            return false;
        };
        if raw.is_empty() || raw.len() > 256 {
            return false;
        }
        let candidate = sha256_digest(raw.as_bytes());
        verify_slices_are_equal(&candidate, &self.gateway_token_sha256).is_ok()
    }

    #[cfg(test)]
    pub(crate) fn expire_grant_for_test(&self, grant_id: &GrantId) {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(stored) = guard
            .grants
            .iter_mut()
            .find(|g| g.metadata.grant_id == *grant_id)
        {
            stored.expires_at = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
        }
    }

    pub(crate) fn store_preview(
        &self,
        context_id: u64,
        session_pin: SessionPin,
        principal_id: PrincipalId,
        ttl_seconds: u64,
        permissions: Vec<ObserverPermission>,
        now: Instant,
    ) -> Result<String, AuthError> {
        if !self.enabled {
            return Err(AuthError::Disabled);
        }
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.previews.retain(|p| now < p.expires_at);
        while guard.previews.len() >= MAX_PENDING_PREVIEWS {
            guard.previews.remove(0);
        }
        let mut entropy = [0u8; 16];
        if self.rng.fill(&mut entropy).is_err() {
            zeroize_bytes(&mut entropy);
            return Err(AuthError::RngUnavailable);
        }
        let preview_id = URL_SAFE_NO_PAD.encode(entropy);
        zeroize_bytes(&mut entropy);
        guard.previews.push(StoredPreview {
            preview_id: preview_id.clone(),
            context_id,
            session_pin,
            principal_id,
            ttl_seconds,
            permissions,
            expires_at: now + PREVIEW_TTL,
        });
        Ok(preview_id)
    }

    pub(crate) fn consume_preview(
        &self,
        preview_id: &str,
        now: Instant,
    ) -> Option<StoredPreview> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.previews.retain(|p| now < p.expires_at);
        let pos = guard
            .previews
            .iter()
            .position(|p| p.preview_id == preview_id)?;
        Some(guard.previews.remove(pos))
    }
}
