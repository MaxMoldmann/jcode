use super::*;

fn shell_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(unix)]
pub(super) fn build_detached_shell_wrapper(
    command: &str,
    shell: &crate::session_env::SessionShell,
) -> StdCommand {
    // A login profile runs before `-c` and may reset PATH or session overrides.
    // Re-export the session shell inside the command so both survive.
    let mut shell_export = String::new();
    for (key, value) in &shell.env {
        if key != "PATH" && shell_identifier(key) {
            shell_export.push_str(&format!("export {key}={}; ", shell_single_quote(value)));
        }
    }
    if let Some(path) = crate::session_env::child_path(shell) {
        shell_export.push_str(&format!("export PATH={}; ", shell_single_quote(&path)));
    }
    let mut cmd = StdCommand::new("bash");
    cmd.arg("-lc")
        .arg(format!(
            r#"{shell_export}eval "$JCODE_RELOAD_DETACH_COMMAND"; status=$?; printf '\n--- Command finished with exit code: %s ---\n' "$status"; exit "$status""#
        ))
        .env("JCODE_RELOAD_DETACH_COMMAND", command)
        .envs(NON_INTERACTIVE_ENV.iter().copied())
        .env_remove("SSH_ASKPASS");
    jcode_env::apply(&mut cmd);
    if let Some(dir) = tool_scratch_dir() {
        cmd.env("TMPDIR", &dir).env("JCODE_SCRATCH_DIR", dir);
    }
    cmd
}
