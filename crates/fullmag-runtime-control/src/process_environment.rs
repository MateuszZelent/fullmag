use std::process::Command;

/// Capability used by the local desktop operator to edit host compute policy.
pub const LOCAL_COMPUTE_OPERATOR_TOKEN_ENV: &str = "FULLMAG_LOCAL_COMPUTE_OPERATOR_TOKEN";

/// Optional explicit pin used to guard script authoring mutations.
pub const SCRIPT_AUTHORING_PIN_ENV: &str = "FULLMAG_SCRIPT_AUTHORING_PIN";

pub const FEM_RELAX_HANDOFF_KEY_ENV: &str = "FULLMAG_FEM_RELAX_HANDOFF_KEY";

/// Prevent server-side capabilities and signing keys from crossing a
/// child-process boundary, especially into interpreters or user-authored solver code.
pub fn remove_local_compute_operator_token(command: &mut Command) {
    command.env_remove(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV);
    command.env_remove(SCRIPT_AUTHORING_PIN_ENV);
    command.env_remove(FEM_RELAX_HANDOFF_KEY_ENV);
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
        remove_local_compute_operator_token, LOCAL_COMPUTE_OPERATOR_TOKEN_ENV,
        SCRIPT_AUTHORING_PIN_ENV,
    };
    use std::{ffi::OsStr, process::Command};

    #[test]
    fn child_commands_do_not_inherit_the_local_operator_capability() {
        let mut command = Command::new("worker");
        command.env(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV, "secret");
        command.env(SCRIPT_AUTHORING_PIN_ENV, "authoring-secret");
        command.env("FULLMAG_FEM_RELAX_HANDOFF_KEY", "signing-secret");

        remove_local_compute_operator_token(&mut command);

        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV) && value.is_none()
        }));
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(SCRIPT_AUTHORING_PIN_ENV) && value.is_none()
        }));
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new("FULLMAG_FEM_RELAX_HANDOFF_KEY") && value.is_none()
        }));
    }
}
