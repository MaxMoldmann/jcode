//! Session shell binding and live replacement for client lifecycle requests.

use super::{SessionAgents, set_live_session_env, set_live_session_shell};
use crate::protocol::{Request, ServerEvent};
use crate::session_env::{SessionShell, validate_session_shell};
use std::collections::HashMap;
use tokio::sync::mpsc;

/// Malformed shell-bearing frames can make serde echo a raw value. Replace
/// that detail with a generic error before it reaches a client or log.
pub(super) fn decode_error_message(line: &str, error: &impl std::fmt::Display) -> String {
    let kind = match serde_json::from_str::<serde_json::Value>(line.trim()) {
        Ok(value) => value
            .get("type")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        Err(_) => None,
    };
    let shell_bearing = matches!(
        kind.as_deref(),
        Some("subscribe" | "resume_session" | "set_session_shell")
    ) && line.contains("\"shell\"");
    if shell_bearing {
        "Invalid request: invalid session shell".to_string()
    } else {
        format!("Invalid request: {error}")
    }
}

pub(super) fn validate_subscribe_request_shell(request: &Request) -> Result<(), String> {
    let shell = match request {
        Request::Subscribe { shell, .. } => shell.as_ref(),
        _ => None,
    };
    reject_invalid_shell_shell(shell)
}

fn reject_invalid_shell_shell(shell: Option<&SessionShell>) -> Result<(), String> {
    if let Some(shell) = shell {
        validate_session_shell(shell).map_err(|_| "Invalid session shell".to_string())?;
    }
    Ok(())
}

/// Send the daemon error for an invalid shell and return true so the caller
/// skips the request. Messages never echo shell keys, values, or paths.
pub(super) fn reject_invalid_shell(
    client_event_tx: &mpsc::UnboundedSender<ServerEvent>,
    id: u64,
    shell: Option<&SessionShell>,
) -> bool {
    if let Err(message) = reject_invalid_shell_shell(shell) {
        drop(client_event_tx.send(ServerEvent::Error {
            id,
            message,
            retry_after_secs: None,
        }));
        true
    } else {
        false
    }
}

/// Bind a supplied shell after the session identity is known. Returns true
/// when an error was sent and the caller must not mark the subscription ready.
/// Apply a shell re-supplied on attach/resume once the target session id is bound.
pub(super) fn bind_resume_shell(
    session_id: &str,
    shell: Option<&SessionShell>,
) -> anyhow::Result<()> {
    if let Some(shell) = shell {
        crate::session_env::set_session_shell(session_id, shell.clone())?;
    }
    Ok(())
}

pub(super) fn bind_parsed_shell(
    client_event_tx: &mpsc::UnboundedSender<ServerEvent>,
    id: u64,
    session_id: &str,
    shell: Option<SessionShell>,
) -> bool {
    let Some(shell) = shell else {
        return false;
    };
    if crate::session_env::set_session_shell(session_id, shell).is_err() {
        drop(client_event_tx.send(ServerEvent::Error {
            id,
            message: "Invalid session shell".to_string(),
            retry_after_secs: None,
        }));
        return true;
    }
    false
}

pub(super) async fn replace_live_session_env_event(
    sessions: &SessionAgents,
    session_id: &str,
    id: u64,
    env: HashMap<String, String>,
) -> ServerEvent {
    match set_live_session_env(sessions, session_id, env).await {
        Ok(()) => ServerEvent::Done { id },
        Err(_) => ServerEvent::Error {
            id,
            message: "Invalid session environment".to_string(),
            retry_after_secs: None,
        },
    }
}

pub(super) async fn replace_live_session_shell_event(
    sessions: &SessionAgents,
    session_id: &str,
    id: u64,
    shell: SessionShell,
) -> ServerEvent {
    match set_live_session_shell(sessions, session_id, shell).await {
        Ok(()) => ServerEvent::Done { id },
        Err(_) => ServerEvent::Error {
            id,
            message: "Invalid session shell".to_string(),
            retry_after_secs: None,
        },
    }
}
