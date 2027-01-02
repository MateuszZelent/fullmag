//! Adapter bridging `Arc<dyn Observer>` to `ToolService` for P02 and P08.

use crate::catalog::parse_tool_query;
use crate::errors::WireError;
use crate::limits::{CURSOR_TTL_SECS, MAX_CURSORS_PER_GRANT, MAX_RESPONSE_WIRE_BYTES};
use crate::pagination::ListCursorStore;
use crate::transport::{
    ToolCallContext, ToolCallReply, ToolListPage, ToolService, ToolServiceError, ToolServiceFuture,
    MCP_PROTOCOL_VERSION_2025_06_18, MCP_PROTOCOL_VERSION_2025_11_25,
};
use crate::wire::{encode_error, encode_result, RequestId};
use fullmag_application::agent_control::{
    GrantId, Observer, ObserverPermission, ReadContext, ReadError,
};
use serde_json::{Map, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Headroom reserved for legacy `2025-11-25` Streamable HTTP SSE framing
/// (`id: ...\ndata: ...\n\n`) so paginated `tools/list` never exceeds 64 KiB on the wire.
const LEGACY_SSE_FRAMING_RESERVE_BYTES: usize = 128;

/// `ToolService` implementation backed by a transport-neutral `Observer`.
pub struct ObserverToolService {
    observer: Arc<dyn Observer>,
    cursors: Arc<ListCursorStore>,
}

impl ObserverToolService {
    pub fn new(observer: Arc<dyn Observer>) -> Self {
        Self::with_cursor_store(
            observer,
            Arc::new(ListCursorStore::new(
                Duration::from_secs(CURSOR_TTL_SECS),
                MAX_CURSORS_PER_GRANT,
            )),
        )
    }

    /// Construct an `ObserverToolService` backed by a caller-supplied shared
    /// [`ListCursorStore`] (e.g. wired into `GrantStore` revocation callbacks).
    pub fn with_cursor_store(observer: Arc<dyn Observer>, cursors: Arc<ListCursorStore>) -> Self {
        Self { observer, cursors }
    }

    /// Return the shared [`ListCursorStore`] handle so grant-revocation hooks can
    /// purge `tools/list` cursors immediately.
    pub fn cursor_store(&self) -> Arc<ListCursorStore> {
        Arc::clone(&self.cursors)
    }

    /// Immediately purge cached `tools/list` cursors belonging to a revoked grant.
    pub fn revoke_grant_cursors(&self, grant_id: &str) {
        self.cursors.revoke_grant(grant_id);
    }

    /// Immediately purge cached `tools/list` cursors belonging to a revoked grant
    /// (typed hook matching `GrantStore::register_revocation_callback`).
    pub fn purge_grant(&self, grant_id: &GrantId) {
        self.cursors.purge_grant(grant_id);
    }
}

impl ToolService for ObserverToolService {
    fn list_tools<'a>(
        &'a self,
        ctx: ToolCallContext,
        cursor: Option<String>,
    ) -> ToolServiceFuture<'a, ToolListPage> {
        let cursors = Arc::clone(&self.cursors);
        Box::pin(async move {
            let read_ctx = ctx
                .extensions
                .get::<ReadContext>()
                .cloned()
                .ok_or_else(|| {
                    ToolServiceError::Unauthorized("missing verified observer read context".into())
                })?;

            if !read_ctx.has_permission(ObserverPermission::SessionRead) {
                return Err(ToolServiceError::Forbidden(
                    "grant lacks session.read permission".into(),
                ));
            }

            let grant = read_ctx.grant_view();
            let effective_budget = if ctx.protocol_version == MCP_PROTOCOL_VERSION_2025_11_25
                || ctx.protocol_version == MCP_PROTOCOL_VERSION_2025_06_18
            {
                MAX_RESPONSE_WIRE_BYTES.saturating_sub(LEGACY_SSE_FRAMING_RESERVE_BYTES)
            } else {
                MAX_RESPONSE_WIRE_BYTES
            };
            let (tools, next_cursor) = cursors.paginate_for_grant(
                &grant,
                &ctx.rpc_request_id,
                cursor.as_deref(),
                effective_budget,
                Instant::now(),
            )?;

            Ok(ToolListPage { tools, next_cursor })
        })
    }

    fn call_tool<'a>(
        &'a self,
        ctx: ToolCallContext,
        name: String,
        arguments: Map<String, Value>,
    ) -> ToolServiceFuture<'a, ToolCallReply> {
        let observer = Arc::clone(&self.observer);
        let cursors = Arc::clone(&self.cursors);
        Box::pin(async move {
            let read_ctx = ctx
                .extensions
                .get::<ReadContext>()
                .cloned()
                .ok_or_else(|| {
                    ToolServiceError::Unauthorized("missing verified observer read context".into())
                })?;

            let rpc_id = RequestId::from_json_value(&ctx.rpc_request_id)
                .map_err(|e| ToolServiceError::InvalidParams(e.to_string()))?;

            let grant = read_ctx.grant_view();
            let query = parse_tool_query(&grant, &name, &arguments)?;
            let expected_tool_name = query.tool_name();
            let expected_source = query.expected_source();
            let request_id = read_ctx.request_id.clone();
            let grant_id_str = read_ctx.grant_id.as_str().to_owned();

            match observer.read(read_ctx, query).await {
                Ok(observation) => {
                    if observation.source != expected_source {
                        return Err(ToolServiceError::Internal(format!(
                            "observer returned source {:?} for {} (expected {:?})",
                            observation.source, expected_tool_name, expected_source
                        )));
                    }
                    if let Some(ref payload) = observation.data {
                        if payload.expected_tool_name() != expected_tool_name {
                            return Err(ToolServiceError::Internal(format!(
                                "observer returned {} payload for {}",
                                payload.expected_tool_name(),
                                expected_tool_name
                            )));
                        }
                    }

                    match encode_result(rpc_id.clone(), &request_id, observation) {
                        Ok(wire) => Ok(ToolCallReply {
                            text_json: wire.text_json,
                            structured_content: wire.structured_content,
                            is_error: wire.is_error,
                        }),
                        Err(WireError::ResultTooLarge { .. }) => {
                            let err_wire =
                                encode_error(rpc_id, &request_id, &ReadError::ResultTooLarge)
                                    .map_err(|e| ToolServiceError::Internal(e.to_string()))?;
                            Ok(ToolCallReply {
                                text_json: err_wire.text_json,
                                structured_content: err_wire.structured_content,
                                is_error: err_wire.is_error,
                            })
                        }
                        Err(other) => Err(ToolServiceError::Internal(other.to_string())),
                    }
                }
                Err(ReadError::GrantRevoked) => {
                    // Fail closed immediately with zero data and purge all cursors for this grant.
                    cursors.revoke_grant(&grant_id_str);
                    Err(ToolServiceError::Unauthorized("grant revoked".into()))
                }
                Err(read_err) => {
                    let err_wire = encode_error(rpc_id, &request_id, &read_err)
                        .map_err(|e| ToolServiceError::Internal(e.to_string()))?;
                    Ok(ToolCallReply {
                        text_json: err_wire.text_json,
                        structured_content: err_wire.structured_content,
                        is_error: err_wire.is_error,
                    })
                }
            }
        })
    }
}
