//! A new connection's provider fork has no receipt for a turn already in flight.

use super::*;
use crate::server::state::provider_for_session;

pub(super) fn busy_provider(session_id: &str, connection: &Arc<dyn Provider>) -> Arc<dyn Provider> {
    provider_for_session(session_id)
        .filter(|provider| provider.name() == "serverless")
        .unwrap_or_else(|| Arc::clone(connection))
}

pub(super) fn snapshot_model(provider: &dyn Provider, persisted: Option<String>) -> String {
    if provider.name() == "serverless" && provider.serving_account_key().is_some() {
        return provider.model();
    }
    persisted.unwrap_or_else(|| provider.model())
}

/// How long a History frame may make no progress toward its client.
///
/// The frame is written by the connection's own request loop, so a plain
/// `write_all` gives that loop back only once the client has read every byte.
/// An attach that stopped reading its socket therefore pinned the loop, and
/// every request behind it, an SDK tool result included: one reported
/// get_history stalled past 60s and the tool callback waiting behind it timed
/// out after 120s. Progress is bounded, not the payload, so a client on a slow
/// link that keeps accepting bytes keeps its connection.
pub(super) const HISTORY_WRITE_PROGRESS_LIMIT: Duration = Duration::from_secs(5);

/// Write a History frame, giving up when the client stops reading it.
///
/// The error ends the connection, which fails the client's in-flight SDK tool
/// call at once instead of at its 120-second deadline, and releases the request
/// loop with it.
pub(super) async fn write_history_frame(
    writer: &mut WriteHalf,
    bytes: &[u8],
    session_id: &str,
    progress_limit: Duration,
) -> std::io::Result<()> {
    let mut remaining = bytes;
    while !remaining.is_empty() {
        let accepted = match tokio::time::timeout(progress_limit, writer.write(remaining)).await {
            Ok(Ok(accepted)) => accepted,
            Ok(Err(error)) => return Err(error),
            Err(_) => {
                crate::logging::warn(&format!(
                    "History frame for session {session_id} stopped after {} of {} bytes: the client read nothing for {}s, so its connection is dropped instead of pinning the request loop",
                    bytes.len() - remaining.len(),
                    bytes.len(),
                    progress_limit.as_secs(),
                ));
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "history client stopped reading",
                ));
            }
        };
        if accepted == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "history client accepted no bytes",
            ));
        }
        remaining = &remaining[accepted..];
    }
    Ok(())
}

/// Write under one connection writer lock. History carries billing metadata,
/// but only a turn-scoped confirmation distinguishes a receipt from a pin.
pub(super) async fn write_history_snapshot(
    writer: &mut WriteHalf,
    json: &str,
    sessions: &SessionAgents,
    session_id: &str,
    supports_turn_identity: bool,
) -> std::io::Result<()> {
    let Some(observer) = supports_turn_identity
        .then(|| sessions.turn_observer(session_id))
        .flatten()
    else {
        return write_history_frame(
            writer,
            json.as_bytes(),
            session_id,
            HISTORY_WRITE_PROGRESS_LIMIT,
        )
        .await;
    };
    let (latest_turn_id, active) = observer.snapshot();
    let state = ServerEvent::TurnState {
        session_id: session_id.to_owned(),
        runtime_generation: observer.runtime_generation().to_owned(),
        turn_id: active.as_ref().map(|identity| identity.turn_id),
        latest_turn_id,
    };
    writer.write_all(encode_event(&state).as_bytes()).await?;
    write_history_frame(
        writer,
        json.as_bytes(),
        session_id,
        HISTORY_WRITE_PROGRESS_LIMIT,
    )
    .await?;

    // A large history can be backpressured across a credential switch or
    // even a new turn. Re-read the live provider and validate the turn fence.
    if let Some(identity) = active
        && let Some(provider) = provider_for_session(session_id)
        && provider.name() == "serverless"
        && observer.snapshot().1.as_ref() == Some(&identity)
    {
        // Keep the selected alias in History and ModelChanged. A reconnect
        // also needs the provider's response snapshot for the live footer.
        if let (Some(family), Some(model)) = (provider.serving_provider(), provider.serving_model())
        {
            let route = ServerEvent::TurnEvent {
                identity: identity.clone(),
                event: Box::new(ServerEvent::UpstreamProvider {
                    provider: family,
                    model: Some(model),
                    auth_method: provider.serving_auth_method(),
                }),
            };
            writer.write_all(encode_event(&route).as_bytes()).await?;
        }
        if provider.serving_account_key().is_none()
            || observer.snapshot().1.as_ref() != Some(&identity)
        {
            return Ok(());
        }
        let event = ServerEvent::TurnEvent {
            identity,
            event: Box::new(ServerEvent::ModelChanged {
                id: 0,
                model: provider.model(),
                provider_name: Some(provider.display_name()),
                context_window: Some(provider.context_window() as u64),
                error: None,
                resolved_credential: provider.active_resolved_credential(),
                provider_oauth_email: provider_oauth_email(provider.as_ref()),
                provider_oauth_account_label: provider.serving_oauth_account_label(),
                reasoning_effort: provider.reasoning_effort(),
            }),
        };
        writer.write_all(encode_event(&event).as_bytes()).await?;
    }
    Ok(())
}
