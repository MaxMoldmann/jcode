use super::*;

#[test]
fn session_shell_roundtrips_on_create_attach_and_set() {
    use jcode_sdk::{CreateSessionOptions, SessionShell};

    let (ours, theirs) = UnixStream::pair().expect("socket pair");
    let (tx, rx) = channel();
    let server = std::thread::spawn(move || {
        let mut reader = BufReader::new(theirs.try_clone().expect("clone"));
        let mut writer = theirs;
        for index in 0..5 {
            let mut line = String::new();
            reader.read_line(&mut line).expect("read frame");
            let wire: serde_json::Value = serde_json::from_str(&line).expect("JSON frame");
            let frame: ClientFrame = serde_json::from_value(wire.clone()).expect("client frame");
            if index == 0 {
                reply(
                    &frame,
                    ApiEvent::HelloOk {
                        version: API_VERSION_MAJOR,
                        server: "fake-harness/1.0".into(),
                        capabilities: vec!["sessions".into()],
                    },
                    &mut writer,
                );
            } else {
                tx.send(wire).expect("capture wire");
                let event = match &frame.request {
                    ApiRequest::SetSessionShell { .. } => ApiEvent::Ok,
                    _ => ApiEvent::Attached {
                        session: session("session-1"),
                    },
                };
                reply(&frame, event, &mut writer);
            }
        }
    });
    let client = JcodeClient::connect_with(
        Box::new(PairTransport(ours)),
        ConnectOptions {
            request_timeout: Some(Duration::from_secs(5)),
            ensure_runtime: false,
            ..Default::default()
        },
    )
    .expect("connect");
    let shell = SessionShell {
        env: std::collections::HashMap::from([("TASK_KEY".into(), "private-secret".into())]),
        path: vec!["/opt/task/bin".into(), "/usr/bin".into()],
    };
    client
        .create_session_with_options(CreateSessionOptions {
            shell: Some(shell.clone()),
            ..Default::default()
        })
        .expect("create with shell");
    let wire = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(wire["req"], "create_session");
    assert_eq!(wire["shell"], serde_json::to_value(&shell).unwrap());

    client
        .attach_session_with_shell("session-1", Some(shell.clone()))
        .expect("attach with shell");
    let wire = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(wire["req"], "attach_session");
    assert_eq!(wire["session_id"], "session-1");
    assert_eq!(wire["shell"], serde_json::to_value(&shell).unwrap());

    client
        .attach_session("session-1")
        .expect("attach without shell");
    let wire = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(wire["req"], "attach_session");
    assert!(wire.get("shell").is_none());

    client
        .set_session_shell("session-1", shell.clone())
        .expect("set shell");
    let wire = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(wire["req"], "set_session_shell");
    assert_eq!(wire["session_id"], "session-1");
    assert_eq!(wire["shell"], serde_json::to_value(&shell).unwrap());
    drop(client);
    server.join().expect("server thread");
}
