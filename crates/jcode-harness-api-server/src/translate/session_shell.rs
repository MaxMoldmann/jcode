use super::{BridgeState, ErrorCode, Outbound, SimpleKind};
use serde_json::{Value, json};

pub(super) fn shell_for_subscribe(request: &Value) -> Result<Option<&Value>, &'static str> {
    let shell = request.get("shell").filter(|value| !value.is_null());
    if let Some(shell) = shell
        && !valid_shell_shape(shell)
    {
        return Err("shell requires an env object of strings and a path array of strings");
    }
    Ok(shell)
}

impl BridgeState {
    pub(super) fn session_control_request(
        &mut self,
        api_id: u64,
        req: &str,
        request: &Value,
    ) -> Vec<Outbound> {
        let id = self.legacy_id();
        let legacy = match session_control_legacy_request(req, request, id) {
            Ok(legacy) => legacy,
            Err(message) => {
                return Self::error_reply(api_id, ErrorCode::InvalidRequest, message);
            }
        };
        self.pending_simple.push((id, api_id, SimpleKind::OkOnDone));
        vec![Outbound::Legacy(legacy)]
    }
}

fn session_control_legacy_request(
    req: &str,
    request: &Value,
    id: u64,
) -> Result<Value, &'static str> {
    match req {
        "set_session_env" => {
            let valid = request
                .get("env")
                .and_then(Value::as_object)
                .is_some_and(|env| env.values().all(Value::is_string));
            if !valid {
                return Err("set_session_env requires an env object containing string values");
            }
            Ok(json!({
                "type": "set_session_env", "id": id, "env": request["env"].clone()
            }))
        }
        "set_session_shell" => {
            if !request.get("shell").is_some_and(valid_shell_shape) {
                return Err(
                    "set_session_shell requires an env object of strings and a path array of strings",
                );
            }
            Ok(json!({
                "type": "set_session_shell", "id": id, "shell": request["shell"].clone()
            }))
        }
        _ => Err("unknown session control request"),
    }
}

/// Shape check before the shell reaches the daemon: malformed wire JSON there
/// would fail request decoding and drop the whole attachment.
fn valid_shell_shape(shell: &Value) -> bool {
    let Some(object) = shell.as_object() else {
        return false;
    };
    let env_ok = object.get("env").is_none_or(|env| {
        env.as_object()
            .is_some_and(|map| map.values().all(Value::is_string))
    });
    let path_ok = object.get("path").is_none_or(|path| {
        path.as_array()
            .is_some_and(|list| list.iter().all(Value::is_string))
    });
    env_ok && path_ok
}

#[cfg(test)]
#[path = "session_shell_tests.rs"]
mod tests;
