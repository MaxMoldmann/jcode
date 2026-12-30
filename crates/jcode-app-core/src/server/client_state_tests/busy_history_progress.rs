use super::*;

/// A session whose rendered History cannot fit in the socket's buffers: one
/// command whose output is far larger than any send buffer.
fn large_transcript_session(session_id: &str) -> crate::session::Session {
    let mut session = crate::session::Session::create_with_id(session_id.to_string(), None, None);
    session.model = Some("mock-model".to_string());
    session.append_stored_message(crate::session::StoredMessage {
        id: "msg-busy-unread-user".to_string(),
        role: crate::message::Role::User,
        content: vec![crate::message::ContentBlock::Text {
            text: "run the whole suite and paste the tail".to_string(),
            cache_control: None,
        }]
        .into(),
        display_role: None,
        timestamp: None,
        tool_duration_ms: None,
        token_usage: None,
    });
    let mut output = String::new();
    while output.len() < 16 * 1024 * 1024 {
        output.push_str("test result: ok. 412 passed; 0 failed; 0 ignored\n");
    }
    session.append_stored_message(crate::session::StoredMessage {
        id: "msg-busy-unread-tool".to_string(),
        role: crate::message::Role::User,
        content: vec![crate::message::ContentBlock::ToolResult {
            tool_use_id: "toolu_busy_unread".to_string(),
            content: output,
            is_error: None,
        }]
        .into(),
        display_role: None,
        timestamp: None,
        tool_duration_ms: Some(1_200),
        token_usage: None,
    });
    session
}

/// The connection's request loop writes a busy session's History itself, so a
/// client that stops reading used to pin that loop, and every later request on
/// the same connection, a tool result included, waited for bytes that never
/// drained.
///
/// Reproduces the reported incident: a busy session's get_history stalled past
/// 60s, and the SDK tool callback on the same connection timed out after 120s.
#[tokio::test]
#[expect(
    clippy::await_holding_lock,
    reason = "test holds the busy agent while the persisted snapshot is served"
)]
async fn busy_history_gives_up_on_a_client_that_never_reads() {
    let _env_guard = crate::storage::lock_test_env();
    let temp_home = tempfile::TempDir::new().unwrap();
    let prev_home = jcode_env::var_os("JCODE_HOME");
    crate::env::set_var("JCODE_HOME", temp_home.path());

    let session_id = "session_busy_history_unread";
    let mut session = large_transcript_session(session_id);
    session.save().expect("save session");

    let provider: Arc<dyn Provider> = Arc::new(MockProvider(None));
    let agent = Arc::new(Mutex::new(Agent::new_with_session(
        provider.clone(),
        Registry::empty(),
        session.clone(),
        None,
    )));
    // Agent construction persists its session; force a full snapshot of the
    // transcript the busy fallback must render.
    session.replace_messages(session.messages.clone());
    session.save().expect("restore persisted history snapshot");

    let sessions = Arc::new(crate::server::session_manager::SessionManager::from_agents(
        HashMap::from([(session_id.to_string(), agent.clone())]),
    ));
    let connections = Arc::new(RwLock::new(HashMap::new()));
    let count = Arc::new(RwLock::new(1));
    // The peer stays open and reads nothing, the way an attach that has wedged
    // holds its socket.
    let (stream, _peer) = crate::transport::stream_pair().unwrap();
    let (_reader, write_half) = stream.into_split();
    let writer = Arc::new(Mutex::new(write_half));
    let busy_guard = agent.lock().await;

    let limit = super::super::history_serving::HISTORY_WRITE_PROGRESS_LIMIT;
    let started = Instant::now();
    let result = tokio::time::timeout(
        limit * 3,
        handle_get_history(
            9,
            session_id,
            true,
            &agent,
            &provider,
            &sessions,
            &connections,
            &count,
            &writer,
            "test-server",
            "test",
            None,
            super::super::HistoryPayloadMode::Full,
            false,
            false,
            None,
        ),
    )
    .await
    .expect("busy history must not wait on a client that reads nothing");
    let elapsed = started.elapsed();
    result.expect_err("an unread client must lose the request, not pin the loop");
    assert!(
        elapsed >= limit,
        "the frame must get its whole progress window before giving up: {elapsed:?}"
    );

    drop(busy_guard);
    drop(writer);

    if let Some(home) = prev_home {
        crate::env::set_var("JCODE_HOME", home);
    } else {
        crate::env::remove_var("JCODE_HOME");
    }
}

/// The bound is on progress, not on the payload, so a client that keeps reading
/// a frame far slower than one progress window still receives all of it.
#[tokio::test]
async fn history_frame_reaches_a_slow_client_whole() {
    let (stream, peer) = crate::transport::stream_pair().unwrap();
    let (peer_reader, _peer_writer) = peer.into_split();
    let (_reader, mut write_half) = stream.into_split();

    let mut payload = Vec::new();
    while payload.len() < 256 * 1024 {
        payload.extend_from_slice(b"test result: ok. 412 passed; 0 failed; 0 ignored\n");
    }
    // The transfer below outlasts this window, so a whole-frame budget would
    // cut the client off where progress per read must not.
    let progress_limit = Duration::from_secs(1);
    let expected = payload.clone();
    let slow_reader = tokio::spawn(async move {
        let mut peer = peer_reader;
        let mut received = Vec::new();
        let mut chunk = [0u8; 4 * 1024];
        while received.len() < expected.len() {
            tokio::time::sleep(Duration::from_millis(30)).await;
            let read = tokio::io::AsyncReadExt::read(&mut peer, &mut chunk)
                .await
                .expect("read the frame");
            assert!(
                read > 0,
                "the writer must not close a client that keeps reading"
            );
            received.extend_from_slice(&chunk[..read]);
        }
        received
    });

    super::super::history_serving::write_history_frame(
        &mut write_half,
        &payload,
        "session_slow_history_reader",
        progress_limit,
    )
    .await
    .expect("a client that keeps reading must keep the frame");
    drop(write_half);

    let received = slow_reader.await.expect("reader task");
    assert_eq!(
        received, payload,
        "a slow reading client must receive every byte of the frame"
    );
}
