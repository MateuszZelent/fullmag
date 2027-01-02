//! Fullmag MCP protocol adapter.
//!
//! This crate owns the MCP wire protocol, Tower transport boundary, closed JSON
//! Schemas, response byte-budget enforcement, and error mapping. It deliberately
//! has no dependency on `fullmag-api`, `AppState`, session storage, filesystem
//! paths, or native solvers.

pub mod catalog;
pub mod errors;
pub mod limits;
pub mod observer;
pub mod pagination;
pub mod protocol;
pub mod transport;
pub mod wire;

pub use catalog::{catalog_for, parse_tool_query, rmcp_catalog_for};
pub use errors::{domain_error_envelope, DomainErrorBody, WireError, WireErrorEnvelope};
pub use limits::{
    CURSOR_TTL_SECS, DEFAULT_PAGE_LIMIT, MAX_CONCURRENT_RPCS_PER_GRANT,
    MAX_CONCURRENT_RPCS_PER_PROCESS, MAX_CURSORS_PER_GRANT, MAX_CURSOR_HANDLE_CHARS,
    MAX_DIAGNOSTICS_SCAN, MAX_DOMAIN_ID_BYTES, MAX_PAGE_LIMIT, MAX_REQUEST_BODY_BYTES,
    MAX_REQUEST_TIMEOUT_SECS, MAX_RESPONSE_WIRE_BYTES, MAX_RESULT_REFS, MAX_RESULT_SCALARS,
    MAX_RPCS_PER_MINUTE_PER_GRANT, MAX_RPC_ID_BYTES, MAX_STAGE_IDS, OBSERVER_SCHEMA_VERSION,
};
pub use observer::ObserverToolService;
pub use pagination::{measure_list_tools_wire_bytes, ListCursorStore};
pub use protocol::{decode_percent_utf8, ProtocolRejection, ValidatedRequest};
pub use transport::{
    build_transport, build_transport_with_config, GrantLivenessCheck, McpBody, McpService,
    McpTransportConfig, ToolCallContext, ToolCallReply, ToolDescriptor, ToolListPage, ToolService,
    ToolServiceError, ToolServiceFuture, WireProfile, JSONRPC_HEADER_MISMATCH_CODE,
    JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE, MCP_PROTOCOL_VERSION_2025_06_18,
    MCP_PROTOCOL_VERSION_2025_11_25, MCP_PROTOCOL_VERSION_2026_07_28,
};
pub use wire::{
    encode_error, encode_result, measure_call_tool_wire_bytes, validate_against_schema, RequestId,
    WireReply,
};
