//! Grant/version-bound opaque cursor store and exact `rmcp 3.17.1`
//! byte-budgeted `tools/list` pagination (S01, S02, B05).

use crate::catalog::{catalog_for, descriptor_to_rmcp_tool};
use crate::limits::{
    CURSOR_TTL_SECS, MAX_CURSORS_PER_GRANT, MAX_CURSOR_HANDLE_CHARS, OBSERVER_SCHEMA_VERSION,
};
use crate::transport::{ToolDescriptor, ToolServiceError};
use fullmag_application::agent_control::{GrantId, GrantView, ObserverPermission};
use rmcp::model::{CacheScope, ListToolsResult, Tool};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Fixed-length placeholder matching `format!("cur-{}", uuid::Uuid::new_v4().simple())`
/// (exactly 36 ASCII bytes) used for exact `nextCursor` wire-byte accounting.
const PLACEHOLDER_CURSOR_HANDLE: &str = "cur-00000000000000000000000000000000";

#[derive(Clone, Debug, Eq, PartialEq)]
struct CursorBinding {
    grant_id: String,
    policy_revision: u64,
    profile: &'static str,
    catalog_version: &'static str,
    permissions: BTreeSet<ObserverPermission>,
}

impl CursorBinding {
    fn from_grant(grant: &GrantView) -> Self {
        Self {
            grant_id: grant.grant_id.as_str().to_owned(),
            policy_revision: grant.policy_revision.value(),
            profile: grant.profile.as_str(),
            catalog_version: OBSERVER_SCHEMA_VERSION,
            permissions: grant.permissions.clone(),
        }
    }
}

struct CursorEntry {
    binding: CursorBinding,
    offset: usize,
    expires_at: Instant,
}

#[derive(Default)]
struct CursorStoreState {
    entries: HashMap<String, CursorEntry>,
    per_grant_order: HashMap<String, VecDeque<String>>,
}

#[derive(Serialize)]
struct RmcpListToolsJsonRpcEnvelope<'a> {
    jsonrpc: &'static str,
    id: &'a Value,
    result: &'a ListToolsResult,
}

/// In-memory opaque cursor store for deterministic, exact-byte-budgeted `tools/list`
/// pagination. Cursors are random handles bound to `(grant_id, policy_revision,
/// profile, catalog_version, permissions)` with strict `now >= expires_at` expiry
/// (matching `GrantStore`) and bounded per-grant retention (oldest evicted).
pub struct ListCursorStore {
    ttl: Duration,
    max_per_grant: usize,
    state: Mutex<CursorStoreState>,
}

impl Default for ListCursorStore {
    fn default() -> Self {
        Self::new(Duration::from_secs(CURSOR_TTL_SECS), MAX_CURSORS_PER_GRANT)
    }
}

impl ListCursorStore {
    pub fn new(ttl: Duration, max_per_grant: usize) -> Self {
        Self {
            ttl,
            max_per_grant: max_per_grant.max(1),
            state: Mutex::new(CursorStoreState::default()),
        }
    }

    /// Paginate the deterministic `observer.v1` tool catalog for `grant`, sizing
    /// every page against the ACTUAL serialized `rmcp 3.17.1` `ListToolsResult`
    /// JSON-RPC envelope (including the caller's actual `rpc_id`, `nextCursor`,
    /// and all SDK fields such as `resultType`, `ttlMs`, and `cacheScope`).
    pub fn paginate_for_grant(
        &self,
        grant: &GrantView,
        rpc_id: &Value,
        cursor: Option<&str>,
        max_wire_bytes: usize,
        now: Instant,
    ) -> Result<(Vec<ToolDescriptor>, Option<String>), ToolServiceError> {
        let all_tools = catalog_for(grant);
        let binding = CursorBinding::from_grant(grant);

        let start_offset = if let Some(handle) = cursor {
            if handle.is_empty() || handle.len() > MAX_CURSOR_HANDLE_CHARS {
                return Err(ToolServiceError::InvalidParams("invalid_cursor".into()));
            }
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            prune_expired(&mut guard, now);
            let Some(entry) = guard.entries.get(handle) else {
                return Err(ToolServiceError::InvalidParams("invalid_cursor".into()));
            };
            // Unified expiry rule (S02): `now >= expires_at` is expired, matching GrantStore.
            if entry.binding != binding || now >= entry.expires_at {
                return Err(ToolServiceError::InvalidParams("invalid_cursor".into()));
            }
            entry.offset
        } else {
            0
        };

        if start_offset >= all_tools.len() {
            return Ok((Vec::new(), None));
        }

        let mut page = Vec::new();
        for idx in start_offset..all_tools.len() {
            let candidate = &all_tools[idx];
            page.push(candidate.clone());
            let has_more = idx + 1 < all_tools.len();
            let placeholder_cursor = has_more.then_some(PLACEHOLDER_CURSOR_HANDLE);
            let wire_len = measure_list_tools_wire_bytes(rpc_id, &page, placeholder_cursor);
            if wire_len > max_wire_bytes {
                page.pop();
                if page.is_empty() {
                    return Err(ToolServiceError::InvalidParams("result_too_large".into()));
                }
                break;
            }
        }

        let next_offset = start_offset + page.len();
        if next_offset < all_tools.len() {
            let handle = format!("cur-{}", uuid::Uuid::new_v4().simple());
            debug_assert_eq!(handle.len(), PLACEHOLDER_CURSOR_HANDLE.len());
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let state = &mut *guard;
            prune_expired(state, now);
            let queue = state
                .per_grant_order
                .entry(binding.grant_id.clone())
                .or_default();
            while queue.len() >= self.max_per_grant {
                if let Some(oldest) = queue.pop_front() {
                    state.entries.remove(&oldest);
                }
            }
            queue.push_back(handle.clone());
            state.entries.insert(
                handle.clone(),
                CursorEntry {
                    binding,
                    offset: next_offset,
                    expires_at: now + self.ttl,
                },
            );
            Ok((page, Some(handle)))
        } else {
            Ok((page, None))
        }
    }

    /// Immediately purge all active cursors owned by `grant_id`.
    pub fn revoke_grant(&self, grant_id: &str) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(queue) = guard.per_grant_order.remove(grant_id) {
            for handle in queue {
                guard.entries.remove(&handle);
            }
        }
    }

    /// Immediately purge all active cursors owned by `grant_id` (typed hook for
    /// `GrantStore::register_revocation_callback`).
    pub fn purge_grant(&self, grant_id: &GrantId) {
        self.revoke_grant(grant_id.as_str());
    }

    /// Number of currently stored cursors for `grant_id` (for deterministic testing).
    pub fn len_for_grant(&self, grant_id: &str) -> usize {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard
            .per_grant_order
            .get(grant_id)
            .map(VecDeque::len)
            .unwrap_or(0)
    }
}

fn prune_expired(state: &mut CursorStoreState, now: Instant) {
    // Active iff `now < entry.expires_at`; expired when `now >= entry.expires_at`.
    state.entries.retain(|_, entry| now < entry.expires_at);
    for queue in state.per_grant_order.values_mut() {
        queue.retain(|handle| state.entries.contains_key(handle));
    }
    state.per_grant_order.retain(|_, queue| !queue.is_empty());
}

/// Construct the exact `rmcp 3.17.1` `ListToolsResult` shared by both
/// `RmcpToolAdapter::list_tools` and exact wire-byte pagination sizing.
///
/// Explicitly pins `ttlMs = 0` and `cacheScope = "private"` (SEP-2549) because
/// the exposed tool catalog is grant-scoped and must never be cached across
/// authorization contexts (matching HTTP `Cache-Control: no-store`).
pub(crate) fn build_rmcp_list_tools_result(
    tools: Vec<ToolDescriptor>,
    next_cursor: Option<String>,
) -> ListToolsResult {
    let rmcp_tools: Vec<Tool> = tools.into_iter().map(descriptor_to_rmcp_tool).collect();
    let mut result = ListToolsResult::with_all_items(rmcp_tools)
        .with_ttl_ms(0)
        .with_cache_scope(CacheScope::Private);
    result.next_cursor = next_cursor;
    result
}

/// Measure the exact serialized UTF-8 byte length of the `rmcp 3.17.1`
/// JSON-RPC 2.0 `tools/list` response using the actual `rmcp::model::ListToolsResult`
/// serializer (including `rpc_id`, `nextCursor`, `ttlMs`, `cacheScope`, and `resultType`).
pub fn measure_list_tools_wire_bytes(
    rpc_id: &Value,
    tools: &[ToolDescriptor],
    next_cursor: Option<&str>,
) -> usize {
    let result = build_rmcp_list_tools_result(tools.to_vec(), next_cursor.map(str::to_owned));
    let envelope = RmcpListToolsJsonRpcEnvelope {
        jsonrpc: "2.0",
        id: rpc_id,
        result: &result,
    };
    serde_json::to_vec(&envelope)
        .map(|v| v.len())
        .unwrap_or(usize::MAX)
}
