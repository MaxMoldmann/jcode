use crate::protocol::Request;

/// The one subscription every ACP daemon connection sends: new sessions,
/// `session/load`/`session/resume`, forks, and reattaches after a daemon
/// restart. The daemon resets connection capabilities per socket, so each
/// connection must re-advertise them. ACP hosts cannot run the TUI's
/// client-side account countdown, so ACP always delegates usage/rate-limit
/// account failover to the daemon (`supports_server_failover`), which applies
/// the configured pool rules and retries the same turn.
pub(super) fn acp_subscription(
    id: u64,
    cwd: &std::path::Path,
    target_session_id: Option<String>,
) -> Request {
    Request::Subscribe {
        system_prompt: None,
        tool_allowlist: None,
        supports_pdf_panels: false,
        supports_user_response: false,
        supports_server_failover: true,
        supports_turn_identity: false,
        crash_on_disconnect: false,
        continue_on_disconnect: false,
        id,
        working_dir: Some(cwd.display().to_string()),
        selfdev: None,
        target_session_id,
        require_live: false,
        relay_handoff: None,
        client_instance_id: Some("acp".to_string()),
        client_has_local_history: false,
        history_base: None,
        allow_session_takeover: false,
        terminal_env: crate::terminal_launch::snapshot_client_terminal_env(),
        client_name: None,
        shell: None,
    }
}
