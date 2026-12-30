//! Ephemeral per-session shell overlays for session-owned command launches.
//!
//! A shell combines an environment overlay with ordered `PATH` entries. Values
//! may be credentials. Never log or persist this registry. Each launch takes an
//! owned snapshot, so updates cannot change accepted jobs. Shells are lost on
//! daemon restart and must be reapplied before resuming.

use anyhow::{Result, bail};
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

pub use jcode_session_types::SessionShell;

static SESSION_SHELLS: LazyLock<RwLock<HashMap<String, SessionShell>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn is_path_key(key: &str) -> bool {
    if cfg!(windows) {
        key.eq_ignore_ascii_case("PATH")
    } else {
        key == "PATH"
    }
}

fn path_separator() -> &'static str {
    if cfg!(windows) { ";" } else { ":" }
}

fn validate_env(env: &HashMap<String, String>) -> Result<()> {
    for (key, value) in env {
        if key.is_empty() || key.contains(['=', '\0']) || value.contains('\0') {
            bail!(
                "Invalid session environment: keys must be nonempty and contain neither '=' nor NUL, and values must not contain NUL"
            );
        }
        if key.to_ascii_uppercase().starts_with("JCODE_") {
            bail!("Session environment cannot override reserved JCODE_* variables");
        }
    }
    Ok(())
}

fn validate_path(path: &[String]) -> Result<()> {
    for entry in path {
        if entry.is_empty()
            || entry.contains('\0')
            || entry.contains(path_separator())
            || !std::path::Path::new(entry).is_absolute()
        {
            // Never echo the entry: paths can carry caller-identifying text.
            bail!(
                "Invalid session shell path: entries must be absolute directories without NUL or the PATH separator"
            );
        }
    }
    Ok(())
}

/// Validate a complete shell without mutating the registry. Errors never echo
/// keys or values, since either may be confidential caller input.
pub fn validate_session_shell(shell: &SessionShell) -> Result<()> {
    validate_env(&shell.env)?;
    validate_path(&shell.path)
}

/// Replace a session's entire shell atomically. An empty shell clears the entry.
/// Invalid updates leave the previous shell untouched.
pub fn set_session_shell(session_id: &str, shell: SessionShell) -> Result<()> {
    validate_session_shell(&shell)?;
    let mut entries = SESSION_SHELLS.write().unwrap_or_else(|e| e.into_inner());
    if shell.is_empty() {
        entries.remove(session_id);
    } else {
        entries.insert(session_id.to_owned(), shell);
    }
    crate::tool::session_http::prune(&entries);
    Ok(())
}

/// Replace only the environment overlay. An old env-only client keeps any
/// already-bound PATH list; an empty map clears the environment part.
pub fn set_session_env(session_id: &str, env: HashMap<String, String>) -> Result<()> {
    validate_env(&env)?;
    let mut entries = SESSION_SHELLS.write().unwrap_or_else(|e| e.into_inner());
    let path = entries
        .get(session_id)
        .map(|shell| shell.path.clone())
        .unwrap_or_else(Vec::new);
    let shell = SessionShell { env, path };
    if shell.is_empty() {
        entries.remove(session_id);
    } else {
        entries.insert(session_id.to_owned(), shell);
    }
    crate::tool::session_http::prune(&entries);
    Ok(())
}

/// Hold the registry read lock through client selection so cleanup cannot race it.
pub(crate) fn with_session_env<T>(
    session: &str,
    f: impl FnOnce(&HashMap<String, String>) -> T,
) -> T {
    let entries = SESSION_SHELLS.read().unwrap_or_else(|e| e.into_inner());
    let empty = HashMap::new();
    let env = entries.get(session).map_or(&empty, |shell| &shell.env);
    f(env)
}

/// Return an owned launch-time environment snapshot. Do not serialize it into diagnostics.
pub fn session_env(session_id: &str) -> HashMap<String, String> {
    session_shell(session_id).env
}

/// Return an owned launch-time shell snapshot. Do not serialize it into diagnostics.
pub fn session_shell(session_id: &str) -> SessionShell {
    SESSION_SHELLS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(session_id)
        .cloned()
        .unwrap_or_else(SessionShell::default)
}

/// Give a child an independent copy of its parent's current shell.
pub fn inherit_session_shell(parent: &str, child: &str) {
    let mut entries = SESSION_SHELLS.write().unwrap_or_else(|e| e.into_inner());
    if let Some(shell) = entries.get(parent).cloned() {
        entries.insert(child.to_owned(), shell);
    } else {
        entries.remove(child);
    }
    crate::tool::session_http::prune(&entries);
}

/// Compatibility alias for callers that inherit the complete shell.
pub fn inherit_session_env(parent: &str, child: &str) {
    inherit_session_shell(parent, child);
}

/// Forget a destroyed session. Already-launched jobs retain their snapshots.
pub fn remove_session_shell(session_id: &str) {
    let mut entries = SESSION_SHELLS.write().unwrap_or_else(|e| e.into_inner());
    entries.remove(session_id);
    crate::tool::session_http::prune(&entries);
}

/// Compatibility name for complete session-shell cleanup.
pub fn remove_session_env(session_id: &str) {
    remove_session_shell(session_id);
}

fn session_path_value(env: &HashMap<String, String>) -> Option<String> {
    env.iter()
        .find(|(key, _)| is_path_key(key))
        .map(|(_, value)| value.clone())
}

/// Final `PATH` for a launched child: session path entries first, then a
/// session `PATH` when present, otherwise the daemon `PATH`.
pub fn child_path(shell: &SessionShell) -> Option<String> {
    if !shell.path.is_empty() {
        let sep = path_separator();
        let base = session_path_value(&shell.env).or_else(|| match jcode_env::var("PATH") {
            Ok(path) => Some(path),
            Err(_) => None,
        });
        let prefix = shell.path.join(sep);
        return Some(match base.filter(|value| !value.is_empty()) {
            Some(base) => format!("{prefix}{sep}{base}"),
            None => prefix,
        });
    }
    session_path_value(&shell.env)
}

/// Apply a shell snapshot to one child command without touching the daemon
/// process environment or the process-wide overlay.
pub fn apply_to_tokio_command(cmd: &mut tokio::process::Command, shell: &SessionShell) {
    for (key, value) in &shell.env {
        if is_path_key(key) {
            continue;
        }
        cmd.env(key, value);
    }
    if let Some(path) = child_path(shell) {
        cmd.env("PATH", path);
    }
}

/// Apply a shell snapshot to one std child command.
pub fn apply_to_std_command(cmd: &mut std::process::Command, shell: &SessionShell) {
    for (key, value) in &shell.env {
        if is_path_key(key) {
            continue;
        }
        cmd.env(key, value);
    }
    if let Some(path) = child_path(shell) {
        cmd.env("PATH", path);
    }
}

tokio::task_local! {
    static CALL_SESSION_SHELL: SessionShell;
}

/// Run a routed worker tool call under its carried shell snapshot.
pub async fn with_call_shell<F: std::future::Future>(shell: SessionShell, future: F) -> F::Output {
    CALL_SESSION_SHELL.scope(shell, future).await
}

/// Shell override carried by the current routed call, when one exists.
pub fn current_call_shell() -> Option<SessionShell> {
    match CALL_SESSION_SHELL.try_with(Clone::clone) {
        Ok(shell) => Some(shell),
        Err(_) => None,
    }
}

/// Launch-time shell snapshot for a tool call, preferring its carried worker
/// snapshot over the runtime's live registry.
pub fn current_shell(session_id: &str) -> SessionShell {
    current_call_shell().unwrap_or_else(|| session_shell(session_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(value: &str) -> HashMap<String, String> {
        HashMap::from([("HTTPS_PROXY".into(), value.into())])
    }

    fn shell(env_value: &str, path_entry: &str) -> SessionShell {
        SessionShell {
            env: HashMap::from([("TASK_KEY".into(), env_value.into())]),
            path: vec![path_entry.into()],
        }
    }

    #[test]
    fn invalid_updates_are_atomic_and_do_not_disclose_input() {
        let sid = "env-invalid-update";
        set_session_env(sid, vars("original")).unwrap();
        for (key, value) in [
            ("", "secret"),
            ("secret=key", "secret"),
            ("secret\0key", "secret"),
            ("KEY", "secret\0value"),
            ("JCODE_SESSION_ID", "secret"),
            ("jcode_internal", "secret"),
        ] {
            let err =
                set_session_env(sid, HashMap::from([(key.into(), value.into())])).unwrap_err();
            assert!(!err.to_string().contains("secret"));
            assert_eq!(session_env(sid), vars("original"));
        }
        remove_session_env(sid);
    }

    #[test]
    fn invalid_shell_fields_are_rejected_without_echoing_values() {
        let sid = "shell-invalid";
        let original = shell("original-secret", "/original/bin");
        set_session_shell(sid, original.clone()).unwrap();
        let invalid_envs = [
            HashMap::from([("BAD=KEY".to_string(), "secret-value".to_string())]),
            HashMap::from([("BAD\0KEY".to_string(), "secret-value".to_string())]),
            HashMap::from([("".to_string(), "secret-value".to_string())]),
            HashMap::from([("GOOD".to_string(), "secret\0value".to_string())]),
            HashMap::from([("JCODE_SESSION_ID".to_string(), "secret-value".to_string())]),
            HashMap::from([("jcode_flag".to_string(), "secret-value".to_string())]),
        ];
        for env in invalid_envs {
            let err = set_session_shell(
                sid,
                SessionShell {
                    env,
                    path: vec!["/secret/path".into()],
                },
            )
            .unwrap_err();
            let message = err.to_string();
            assert!(!message.contains("secret"));
            assert_eq!(session_shell(sid), original);
        }
        for path in [
            vec!["".to_string()],
            vec!["/tmp/secret\0path".to_string()],
            vec!["relative/secret".to_string()],
            vec![format!("/secret{}path", path_separator())],
        ] {
            let err = set_session_shell(
                sid,
                SessionShell {
                    env: HashMap::from([("TASK_KEY".into(), "secret-value".into())]),
                    path,
                },
            )
            .unwrap_err();
            let message = err.to_string();
            assert!(!message.contains("secret"));
            assert_eq!(session_shell(sid), original);
        }
        remove_session_shell(sid);
    }

    #[test]
    fn snapshots_and_children_are_independent_and_cleanup_removes_entries() {
        let parent = "env-parent";
        let child = "env-child";
        let other = "env-other";
        set_session_env(parent, vars("parent")).unwrap();
        set_session_env(other, vars("other")).unwrap();
        let snapshot = session_env(parent);
        inherit_session_env(parent, child);
        set_session_env(parent, vars("replacement")).unwrap();
        assert_eq!(snapshot, vars("parent"));
        assert_eq!(session_env(child), vars("parent"));
        assert_eq!(session_env(other), vars("other"));
        set_session_env(parent, HashMap::new()).unwrap();
        assert!(!SESSION_SHELLS.read().unwrap().contains_key(parent));
        remove_session_env(child);
        assert!(!SESSION_SHELLS.read().unwrap().contains_key(child));
        assert_eq!(snapshot, vars("parent"));
        remove_session_env(other);
    }

    #[test]
    fn old_env_updates_keep_a_bound_path_and_new_shells_copy_independently() {
        let parent = "shell-parent";
        let child = "shell-child";
        let original = shell("parent-secret", "/parent/bin");
        set_session_shell(parent, original.clone()).unwrap();
        set_session_env(
            parent,
            HashMap::from([("TASK_KEY".into(), "replacement".into())]),
        )
        .unwrap();
        assert_eq!(session_shell(parent).path, ["/parent/bin"]);
        assert_eq!(session_env(parent)["TASK_KEY"], "replacement");

        set_session_shell(parent, original.clone()).unwrap();
        inherit_session_shell(parent, child);
        let mut next = original.clone();
        next.env.insert("TASK_KEY".into(), "parent-next".into());
        next.path.push("/next/bin".into());
        set_session_shell(parent, next.clone()).unwrap();
        assert_eq!(session_shell(child), original);
        assert_eq!(
            format!("{:?}", session_shell(parent)),
            format!("{:?}", next)
        );
        assert!(!format!("{:?}", session_shell(parent)).contains("parent-next"));
        assert!(!format!("{:?}", session_shell(parent)).contains("/next/bin"));
        remove_session_shell(parent);
        remove_session_shell(child);
    }

    #[test]
    fn child_path_precedes_session_and_daemon_path_entries() {
        let shell = SessionShell {
            env: HashMap::from([("PATH".into(), "/session/bin:/daemon/extra".into())]),
            path: vec!["/task/one".into(), "/task/two".into()],
        };
        let sep = path_separator();
        assert_eq!(
            child_path(&shell).unwrap(),
            format!("/task/one{sep}/task/two{sep}/session/bin:/daemon/extra")
        );
        let path_only = SessionShell {
            env: HashMap::new(),
            path: vec!["/task/one".into()],
        };
        let daemon_path = jcode_env::var("PATH").unwrap_or_default();
        let expected = if daemon_path.is_empty() {
            "/task/one".to_string()
        } else {
            format!("/task/one{sep}{daemon_path}")
        };
        assert_eq!(child_path(&path_only).unwrap(), expected);
    }
}
