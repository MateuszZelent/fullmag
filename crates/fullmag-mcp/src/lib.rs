//! Fullmag MCP protocol adapter.
//!
//! This crate owns the MCP wire protocol, Tower transport boundary, closed JSON
//! Schemas, response byte-budget enforcement, and error mapping. It deliberately
//! has no dependency on `fullmag-api`, `AppState`, session storage, filesystem
//! paths, or native solvers.

pub mod transport;

pub use transport::{
    build_transport, McpBody, McpService, ToolCallContext, ToolCallReply, ToolDescriptor,
    ToolListPage, ToolService, ToolServiceError, ToolServiceFuture, WireProfile,
    JSONRPC_HEADER_MISMATCH_CODE, JSONRPC_UNSUPPORTED_PROTOCOL_VERSION_CODE,
    MAX_REQUEST_BODY_BYTES, MAX_RESPONSE_WIRE_BYTES, MAX_RPC_ID_BYTES,
    MCP_PROTOCOL_VERSION_2025_11_25, MCP_PROTOCOL_VERSION_2026_07_28,
};
