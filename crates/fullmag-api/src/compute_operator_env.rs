pub use fullmag_runtime_control::process_environment::{
    remove_local_compute_operator_token, LOCAL_COMPUTE_OPERATOR_TOKEN_ENV,
    SCRIPT_AUTHORING_PIN_ENV,
};

#[cfg(test)]
mod tests {
    use super::{
        remove_local_compute_operator_token, LOCAL_COMPUTE_OPERATOR_TOKEN_ENV,
        SCRIPT_AUTHORING_PIN_ENV,
    };
    use std::{ffi::OsStr, process::Command};

    #[test]
    fn child_commands_cannot_inherit_the_local_operator_capability() {
        let mut command = Command::new("worker");
        command.env(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV, "secret");
        command.env(SCRIPT_AUTHORING_PIN_ENV, "authoring-secret");

        remove_local_compute_operator_token(&mut command);

        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV) && value.is_none()
        }));
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(SCRIPT_AUTHORING_PIN_ENV) && value.is_none()
        }));
    }

    #[test]
    fn python_command_scrubs_operator_token_and_script_authoring_pin() {
        let command = crate::script::python_command(&crate::script::repo_root())
            .expect("python command should resolve");
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(LOCAL_COMPUTE_OPERATOR_TOKEN_ENV) && value.is_none()
        }));
        assert!(command.get_envs().any(|(key, value)| {
            key == OsStr::new(SCRIPT_AUTHORING_PIN_ENV) && value.is_none()
        }));
    }
}
