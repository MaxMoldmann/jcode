use super::super::*;
use serde_json::{Value, json};

fn state_with_session() -> BridgeState {
    BridgeState {
        session_id: Some("s1".into()),
        ..Default::default()
    }
}

#[test]
fn set_session_shell_requires_attachment_and_forwards_replacement() {
    let mut state = state_with_session();
    let shell = json!({
        "env": {"TASK_KEY": "private-secret"},
        "path": ["/opt/task/bin", "/usr/bin"],
    });
    let output = state.api_request_to_legacy(&json!({
        "id": 7, "req": "set_session_shell", "shell": shell,
    }));
    let [Outbound::Legacy(legacy)] = &output[..] else {
        panic!("expected legacy setter");
    };
    assert_eq!(legacy["type"], "set_session_shell");
    assert_eq!(legacy["shell"], shell);
    for shell in [
        Value::Null,
        json!([]),
        json!({"env": {"TOKEN": 42}}),
        json!({"path": [42]}),
        json!("not-an-object"),
    ] {
        let output = state.api_request_to_legacy(&json!({
            "id": 8, "req": "set_session_shell", "shell": shell,
        }));
        assert!(matches!(
            &output[..],
            [Outbound::Reply(ServerFrame {
                event: ApiEvent::Error { message, .. },
                ..
            })] if !message.contains("relative-secret")
        ));
    }
    let output = BridgeState::default().api_request_to_legacy(&json!({
        "id": 9, "req": "set_session_shell", "shell": shell,
    }));
    assert!(matches!(
        &output[..],
        [Outbound::Reply(ServerFrame {
            event: ApiEvent::Error { .. },
            ..
        })]
    ));
}

#[test]
fn create_and_attach_forward_shell_on_subscribe() {
    let shell = json!({
        "env": {"TASK_KEY": "private-secret"},
        "path": ["/opt/task/bin"],
    });
    let mut create_state = BridgeState::default();
    let output = create_state.api_request_to_legacy(&json!({
        "id": 11, "req": "create_session", "shell": shell,
    }));
    let subscribe = output
        .iter()
        .find_map(|out| match out {
            Outbound::Legacy(value) if value["type"] == "subscribe" => Some(value),
            _ => None,
        })
        .expect("create_session subscribe");
    assert_eq!(subscribe["shell"], shell);

    let mut attach_state = BridgeState::default();
    let output = attach_state.api_request_to_legacy(&json!({
        "id": 12, "req": "attach_session", "session_id": "target", "shell": shell,
    }));
    let subscribe = output
        .iter()
        .find_map(|out| match out {
            Outbound::Legacy(value) if value["type"] == "subscribe" => Some(value),
            _ => None,
        })
        .expect("attach_session subscribe");
    assert_eq!(subscribe["shell"], shell);
    assert_eq!(subscribe["target_session_id"], "target");

    for request in [
        json!({"id": 13, "req": "create_session", "shell": {"env": {"TOKEN": 42}}}),
        json!({"id": 14, "req": "attach_session", "session_id": "target", "shell": {"path": [42]}}),
    ] {
        let mut state = BridgeState::default();
        let output = state.api_request_to_legacy(&request);
        assert!(matches!(
            &output[..],
            [Outbound::Reply(ServerFrame {
                event: ApiEvent::Error { .. },
                ..
            })]
        ));
    }
}
