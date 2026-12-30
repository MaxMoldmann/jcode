use super::*;

impl JcodeClient {
    pub fn attach_session(&self, session_id: &str) -> Result<SessionInfo> {
        self.attach_session_with_shell(session_id, None)
    }

    /// Attach to an existing session, re-supplying its ephemeral shell when
    /// the daemon may have restarted or the client switched tasks.
    pub fn attach_session_with_shell(
        &self,
        session_id: &str,
        shell: Option<SessionShell>,
    ) -> Result<SessionInfo> {
        match self
            .request_ok(ApiRequest::AttachSession {
                session_id: session_id.to_string(),
                shell,
            })?
            .event
        {
            ApiEvent::Attached { session } => Ok(session),
            other => Err(unexpected("attached", &other)),
        }
    }

    /// Replace the session's process-local shell (environment and PATH).
    pub fn set_session_shell(&self, session_id: &str, shell: SessionShell) -> Result<()> {
        self.request_ok(ApiRequest::SetSessionShell {
            session_id: session_id.to_string(),
            shell,
        })
        .map(drop)
    }
}
