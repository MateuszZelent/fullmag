//! Local MCP observer control plane (P03–P08) inside `fullmag-api`.
//!
//! P03 introduces fail-closed profile activation, process-local grant storage,
//! Unix control-socket issuance with peer/credential verification, and bounded
//! secret-free auditing. Public HTTP ingress (`/v2/mcp`) is wired in P08.

pub(crate) mod audit;
pub(crate) mod auth;
pub(crate) mod config;
pub(crate) mod context;
pub(crate) mod diagnostics;
pub(crate) mod execution;
pub(crate) mod ingress;
pub(crate) mod issuer;
pub(crate) mod model;
pub(crate) mod observer;
pub(crate) mod performance;
pub(crate) mod results;
pub(crate) mod script;
pub(crate) mod session;
pub(crate) mod solver;

#[cfg(test)]
mod auth_tests;
#[cfg(test)]
mod authoring_read_tests;
#[cfg(test)]
mod context_tests;
#[cfg(test)]
mod execution_tests;
#[cfg(test)]
mod ingress_tests;
#[cfg(test)]
mod observation_tests;
