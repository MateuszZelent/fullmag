use std::process::Command;

/// Capability used by the local desktop operator to edit host compute policy.
pub const LOCAL_COMPUTE_OPERATOR_TOKEN_ENV: &str = "FULLMAG_LOCAL_COMPUTE_OPERATOR_TOKEN";

/// Optional explicit pin used to guard script authoring mutations.
pub const SCRIPT_AUTHORING_PIN_ENV: &str = "FULLMAG_SCRIPT_AUTHORING_PIN";

pub const FEM_RELAX_HANDOFF_KEY_ENV: &str = "FULLMAG_FEM_RELAX_HANDOFF_KEY";

/// API Bearer auth token (env or private file path); never inherited by workers/scripts.
pub const API_AUTH_TOKEN_ENV: &str = "FULLMAG_API_AUTH_TOKEN";
pub const API_AUTH_TOKEN_FILE_ENV: &str = "FULLMAG_API_AUTH_TOKEN_FILE";

/// Local MCP observer control & gateway attestation credentials; never inherited by workers/scripts.
pub const MCP_CONTROL_TOKEN_ENV: &str = "FULLMAG_MCP_CONTROL_TOKEN";
pub const MCP_CONTROL_TOKEN_SHA256_FILE_ENV: &str = "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE";
pub const MCP_GATEWAY_TOKEN_ENV: &str = "FULLMAG_MCP_GATEWAY_TOKEN";
pub const MCP_GATEWAY_TOKEN_SHA256_FILE_ENV: &str = "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE";

/// Prevent server-side capabilities and signing keys from crossing a
/// child-process boundary, especially into interpreters or user-authored solver code.
pub fn remove_local_compute_operator_token(command: &mut Command) {
    command.env_remove(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV);
    command.env_remove(SCRIPT_AUTHORING_PIN_ENV);
    command.env_remove(FEM_RELAX_HANDOFF_KEY_ENV);
    command.env_remove(API_AUTH_TOKEN_ENV);
    command.env_remove(API_AUTH_TOKEN_FILE_ENV);
    command.env_remove(MCP_CONTROL_TOKEN_ENV);
    command.env_remove(MCP_CONTROL_TOKEN_SHA256_FILE_ENV);
    command.env_remove(MCP_GATEWAY_TOKEN_ENV);
    command.env_remove(MCP_GATEWAY_TOKEN_SHA256_FILE_ENV);
}

/// Forward the signing key only to a verified Fullmag service, scheduler or
/// accepted worker that must verify a portable handoff. Never use for scripts.
pub fn forward_fem_relax_handoff_key_to_trusted_child(command: &mut Command) {
    match std::env::var_os(FEM_RELAX_HANDOFF_KEY_ENV) {
        Some(key) => { command.env(FEM_RELAX_HANDOFF_KEY_ENV, key); }
        None => { command.env_remove(FEM_RELAX_HANDOFF_KEY_ENV); }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        remove_local_compute_operator_token, API_AUTH_TOKEN_ENV, API_AUTH_TOKEN_FILE_ENV,
        LOCAL_COMPUTE_OPERATOR_TOKEN_ENV, MCP_CONTROL_TOKEN_ENV,
        MCP_CONTROL_TOKEN_SHA256_FILE_ENV, MCP_GATEWAY_TOKEN_ENV,
        MCP_GATEWAY_TOKEN_SHA256_FILE_ENV, SCRIPT_AUTHORING_PIN_ENV,
    };
    use std::{ffi::OsStr, process::Command};

    #[test]
    fn child_commands_do_not_inherit_the_local_operator_capability() {
        let mut command = Command::new("worker");
        for key in [
            LOCAL_COMPUTE_OPERATOR_TOKEN_ENV,
            SCRIPT_AUTHORING_PIN_ENV,
            "FULLMAG_FEM_RELAX_HANDOFF_KEY",
            API_AUTH_TOKEN_ENV,
            API_AUTH_TOKEN_FILE_ENV,
            MCP_CONTROL_TOKEN_ENV,
            MCP_CONTROL_TOKEN_SHA256_FILE_ENV,
            MCP_GATEWAY_TOKEN_ENV,
            MCP_GATEWAY_TOKEN_SHA256_FILE_ENV,
        ] {
            command.env(key, "secret");
        }

        remove_local_compute_operator_token(&mut command);

        for key in [
            LOCAL_COMPUTE_OPERATOR_TOKEN_ENV,
            SCRIPT_AUTHORING_PIN_ENV,
            "FULLMAG_FEM_RELAX_HANDOFF_KEY",
            API_AUTH_TOKEN_ENV,
            API_AUTH_TOKEN_FILE_ENV,
            MCP_CONTROL_TOKEN_ENV,
            MCP_CONTROL_TOKEN_SHA256_FILE_ENV,
            MCP_GATEWAY_TOKEN_ENV,
            MCP_GATEWAY_TOKEN_SHA256_FILE_ENV,
        ] {
            assert!(
                command
                    .get_envs()
                    .any(|(env_key, value)| env_key == OsStr::new(key) && value.is_none()),
                "{key} must be stripped from child command environment"
            );
        }
    }
}
