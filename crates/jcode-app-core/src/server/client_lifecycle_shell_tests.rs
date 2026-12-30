use super::socket_workflows::SdkCallbackProvider;
use super::*;

#[tokio::test]
async fn session_shell_binds_on_create_attach_resume_and_live_updates() {
    let _lock = crate::storage::lock_test_env();
    let home = IsolatedReloadRecoveryEnv::new();
    let provider: Arc<dyn Provider> = Arc::new(SdkCallbackProvider::default());
    let sessions: SessionAgents =
        Arc::new(crate::server::SessionManager::from_agents(HashMap::new()));
    let global_session_id = Arc::new(RwLock::new(String::new()));
    let client_count = Arc::new(RwLock::new(0usize));
    let client_connections = Arc::new(RwLock::new(HashMap::new()));
    let swarm_members = Arc::new(RwLock::new(HashMap::new()));
    let swarms_by_id = Arc::new(RwLock::new(HashMap::new()));
    let shared_context = Arc::new(RwLock::new(HashMap::new()));
    let swarm_plans = Arc::new(RwLock::new(HashMap::new()));
    let swarm_coordinators = Arc::new(RwLock::new(HashMap::new()));
    let file_touch = FileTouchService::new();
    let channel_subscriptions = Arc::new(RwLock::new(HashMap::new()));
    let channel_subscriptions_by_session = Arc::new(RwLock::new(HashMap::new()));
    let client_debug_state = Arc::new(RwLock::new(ClientDebugState::default()));
    let (_debug_response_tx, _) = broadcast::channel(8);
    let event_history = Arc::new(RwLock::new(std::collections::VecDeque::new()));
    let event_counter = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (swarm_event_tx, _) = broadcast::channel(8);
    let global_is_processing = Arc::new(RwLock::new(false));
    let shutdown_signals = Arc::new(RwLock::new(HashMap::new()));
    let soft_interrupt_queues: SessionInterruptQueues = Arc::new(RwLock::new(HashMap::new()));
    let mcp_pool = Arc::new(crate::mcp::SharedMcpPool::from_default_config());
    let connect = || {
        let (server_stream, client_stream) = crate::transport::Stream::pair().expect("socket pair");
        let task = tokio::spawn(handle_client(
            server_stream,
            Arc::clone(&sessions),
            provider.clone(),
            global_is_processing.clone(),
            global_session_id.clone(),
            client_count.clone(),
            Arc::clone(&client_connections),
            swarm_members.clone(),
            swarms_by_id.clone(),
            shared_context.clone(),
            swarm_plans.clone(),
            swarm_coordinators.clone(),
            file_touch.clone(),
            channel_subscriptions.clone(),
            channel_subscriptions_by_session.clone(),
            client_debug_state.clone(),
            _debug_response_tx.clone(),
            event_history.clone(),
            event_counter.clone(),
            swarm_event_tx.clone(),
            "jcode-test".to_string(),
            "🧪".to_string(),
            mcp_pool.clone(),
            shutdown_signals.clone(),
            soft_interrupt_queues.clone(),
            AwaitMembersRuntime::default(),
            SwarmMutationRuntime::default(),
        ));
        (task, client_stream)
    };
    use serde_json::json;
    async fn send(writer: &mut crate::transport::WriteHalf, value: serde_json::Value) {
        writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }
    async fn until(
        reader: &mut BufReader<crate::transport::ReadHalf>,
        predicate: impl Fn(&ServerEvent) -> bool,
    ) -> ServerEvent {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let mut line = String::new();
                assert!(reader.read_line(&mut line).await.unwrap() > 0);
                let event: ServerEvent = serde_json::from_str(&line).unwrap();
                if predicate(&event) {
                    return event;
                }
            }
        })
        .await
        .expect("daemon event timeout")
    }
    let shell = |key: &str, path: &str| {
        json!({
            "env": {"SESSION_SHELL_SECRET": key, "GIT_AUTHOR_NAME": key},
            "path": [path],
        })
    };

    let (bad_task, bad_stream) = connect();
    let (bad_read, mut bad_write) = bad_stream.into_split();
    let mut bad_read = BufReader::new(bad_read);
    send(
        &mut bad_write,
        json!({
            "type":"subscribe",
            "id":1,
            "working_dir":home._home.path(),
            "shell":{"env":{"JCODE_BAD":"bad-secret-value"},"path":["/opt/bad/bin"]}
        }),
    )
    .await;
    let error = until(&mut bad_read, |event| {
        matches!(event, ServerEvent::Error { id: 1, .. })
    })
    .await;
    let ServerEvent::Error { message, .. } = error else {
        unreachable!()
    };
    assert!(!message.contains("bad-secret-value"), "{message}");
    assert!(!message.contains("JCODE_BAD"), "{message}");
    assert!(!message.contains("/opt/bad/bin"), "{message}");
    assert!(sessions.read().await.is_empty());
    drop(bad_write);
    drop(bad_read);
    let _ = tokio::time::timeout(Duration::from_secs(5), bad_task).await;

    let (task_a, stream_a) = connect();
    let (read_a, mut write_a) = stream_a.into_split();
    let mut read_a = BufReader::new(read_a);
    send(
        &mut write_a,
        json!({"type":"subscribe","id":1,"working_dir":home._home.path(),"shell":shell("alpha-key","/opt/alpha/bin")}),
    )
    .await;
    until(&mut read_a, |event| {
        matches!(event, ServerEvent::Done { id: 1 })
    })
    .await;
    let sid_a = sessions
        .read()
        .await
        .keys()
        .next()
        .cloned()
        .expect("session A");
    assert_eq!(
        crate::session_env::session_shell(&sid_a)
            .env
            .get("SESSION_SHELL_SECRET"),
        Some(&"alpha-key".to_string())
    );
    assert_eq!(
        crate::session_env::session_shell(&sid_a).path,
        vec!["/opt/alpha/bin".to_string()]
    );

    let (task_b, stream_b) = connect();
    let (read_b, mut write_b) = stream_b.into_split();
    let mut read_b = BufReader::new(read_b);
    send(
        &mut write_b,
        json!({"type":"subscribe","id":1,"working_dir":home._home.path(),"shell":shell("beta-key","/opt/beta/bin")}),
    )
    .await;
    until(&mut read_b, |event| {
        matches!(event, ServerEvent::Done { id: 1 })
    })
    .await;
    let sid_b = sessions
        .read()
        .await
        .keys()
        .find(|id| **id != sid_a)
        .cloned()
        .expect("session B");
    assert_eq!(
        crate::session_env::session_shell(&sid_b)
            .env
            .get("SESSION_SHELL_SECRET"),
        Some(&"beta-key".to_string())
    );

    send(
        &mut write_b,
        json!({
            "type":"subscribe",
            "id":2,
            "target_session_id":sid_a,
            "allow_session_takeover":true,
            "client_has_local_history":true
        }),
    )
    .await;
    until(&mut read_b, |event| {
        matches!(event, ServerEvent::Done { id: 2 })
    })
    .await;
    assert_eq!(
        crate::session_env::session_shell(&sid_a)
            .env
            .get("SESSION_SHELL_SECRET"),
        Some(&"alpha-key".to_string()),
        "attaching target must not apply the connecting session's shell"
    );

    send(
        &mut write_b,
        json!({"type":"set_session_shell","id":3,"shell":shell("alpha-next","/opt/alpha-next/bin")}),
    )
    .await;
    until(&mut read_b, |event| {
        matches!(event, ServerEvent::Done { id: 3 })
    })
    .await;
    assert_eq!(
        crate::session_env::session_shell(&sid_a).path,
        vec!["/opt/alpha-next/bin".to_string()]
    );
    send(
        &mut write_b,
        json!({
            "type":"set_session_shell",
            "id":4,
            "shell":{"env":{"JCODE_SESSION_ID":"secret-value"},"path":["relative-secret"]}
        }),
    )
    .await;
    let error = until(&mut read_b, |event| {
        matches!(event, ServerEvent::Error { id: 4, .. })
    })
    .await;
    let ServerEvent::Error { message, .. } = error else {
        unreachable!()
    };
    assert!(!message.contains("secret-value"), "{message}");
    assert!(!message.contains("relative-secret"), "{message}");
    assert!(!message.contains("JCODE_SESSION_ID"), "{message}");
    assert_eq!(
        crate::session_env::session_shell(&sid_a)
            .env
            .get("SESSION_SHELL_SECRET"),
        Some(&"alpha-next".to_string()),
        "invalid update must leave the previous shell active"
    );
    send(
        &mut write_b,
        json!({
            "type":"set_session_shell",
            "id":41,
            "shell":{"env":{"TOKEN":42},"path":["malformed-secret-path"]}
        }),
    )
    .await;
    let error = until(&mut read_b, |event| {
        matches!(event, ServerEvent::Error { message, .. } if message.contains("Invalid request"))
    })
    .await;
    let ServerEvent::Error { message, .. } = error else {
        unreachable!()
    };
    assert!(!message.contains("malformed-secret-path"), "{message}");
    assert!(!message.contains("TOKEN"), "{message}");
    assert_eq!(
        crate::session_env::session_shell(&sid_a)
            .env
            .get("SESSION_SHELL_SECRET"),
        Some(&"alpha-next".to_string())
    );

    send(
        &mut write_b,
        json!({
            "type":"resume_session",
            "id":5,
            "session_id":sid_a,
            "allow_session_takeover":true,
            "client_has_local_history":true,
            "shell":shell("alpha-resumed","/opt/alpha-resumed/bin")
        }),
    )
    .await;
    until(&mut read_b, |event| {
        matches!(event, ServerEvent::History { id: 5, .. })
    })
    .await;
    until(&mut read_b, |event| {
        matches!(event, ServerEvent::Done { id: 5 })
    })
    .await;
    assert_eq!(
        crate::session_env::session_shell(&sid_a).path,
        vec!["/opt/alpha-resumed/bin".to_string()]
    );

    // A restarted daemon has no live shell: attaching without re-supplying one
    // must not restore the previous session's values.
    crate::session_env::remove_session_shell(&sid_a);
    assert!(crate::session_env::session_shell(&sid_a).is_empty());
    let (task_c, stream_c) = connect();
    let (read_c, mut write_c) = stream_c.into_split();
    let mut read_c = BufReader::new(read_c);
    send(
        &mut write_c,
        json!({
            "type":"subscribe",
            "id":1,
            "target_session_id":sid_a,
            "allow_session_takeover":true,
            "client_has_local_history":true
        }),
    )
    .await;
    until(&mut read_c, |event| {
        matches!(event, ServerEvent::Done { id: 1 })
    })
    .await;
    assert!(
        crate::session_env::session_shell(&sid_a).is_empty(),
        "attach without re-supplied shell must keep the restarted shell empty"
    );
    send(
        &mut write_c,
        json!({"type":"set_session_shell","id":2,"shell":shell("alpha-fresh","/opt/alpha-fresh/bin")}),
    )
    .await;
    until(&mut read_c, |event| {
        matches!(event, ServerEvent::Done { id: 2 })
    })
    .await;
    assert_eq!(
        crate::session_env::session_shell(&sid_a)
            .env
            .get("SESSION_SHELL_SECRET"),
        Some(&"alpha-fresh".to_string())
    );

    drop(write_a);
    drop(read_a);
    drop(write_b);
    drop(read_b);
    drop(write_c);
    drop(read_c);
    for task in [task_a, task_b, task_c] {
        let _ = tokio::time::timeout(Duration::from_secs(5), task).await;
    }
    crate::session_env::remove_session_env(&sid_a);
    crate::session_env::remove_session_env(&sid_b);
}
