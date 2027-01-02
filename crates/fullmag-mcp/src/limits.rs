//! Bounded resource, pagination, identifier, and wire-budget constants for
//! `fullmag.mcp.observer.v1`.

pub use crate::transport::{
    MAX_REQUEST_BODY_BYTES, MAX_RESPONSE_WIRE_BYTES, MAX_RPC_ID_BYTES,
};
pub use fullmag_application::agent_control::{
    DEFAULT_PAGE_LIMIT, MAX_CURSOR_HANDLE_CHARS, MAX_DIAGNOSTICS_SCAN, MAX_DOMAIN_ID_BYTES,
    MAX_PAGE_LIMIT, MAX_RESULT_REFS, MAX_RESULT_SCALARS, MAX_STAGE_IDS,
};

/// Schema identifier versioning the observer payload independently of MCP wire version.
pub const OBSERVER_SCHEMA_VERSION: &str = "fullmag.mcp.observer.v1";

/// Time-to-live for opaque pagination cursors in seconds.
pub const CURSOR_TTL_SECS: u64 = 60;

/// Maximum number of active opaque cursors retained per grant (oldest evicted).
pub const MAX_CURSORS_PER_GRANT: usize = 32;

/// Maximum concurrent in-flight RPC calls per grant.
pub const MAX_CONCURRENT_RPCS_PER_GRANT: usize = 2;

/// Maximum concurrent in-flight RPC calls across the backend process.
pub const MAX_CONCURRENT_RPCS_PER_PROCESS: usize = 8;

/// Maximum RPC calls per minute per grant (pilot default).
pub const MAX_RPCS_PER_MINUTE_PER_GRANT: u32 = 60;

/// Maximum wall-clock duration in seconds for a single observer RPC request
/// including response serialization (`2 s`, spec §6.3).
pub const MAX_REQUEST_TIMEOUT_SECS: u64 = 2;
