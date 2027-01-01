//! Local MCP observer control plane (P03–P08) inside `fullmag-api`.
//!
//! P03 introduces fail-closed profile activation, process-local grant storage,
//! Unix control-socket issuance with peer/credential verification, and bounded
//! secret-free auditing. Public HTTP ingress (`/v2/mcp`) is wired in P08.

pub(crate) mod audit;
pub(crate) mod auth;
pub(crate) mod config;
pub(crate) mod issuer;

#[cfg(test)]
mod auth_tests;
