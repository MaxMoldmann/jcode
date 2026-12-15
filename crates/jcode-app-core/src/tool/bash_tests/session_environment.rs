use super::*;

#[tokio::test]
async fn session_env_foreground_sessions_are_isolated() {
    use crate::session_env::{remove_session_env, set_session_env};
    for (sid, value) in [("env-bash-a", "proxy-a"), ("env-bash-b", "proxy-b")] {
        set_session_env(
            sid,
            std::collections::HashMap::from([("HTTPS_PROXY".into(), value.into())]),
        )
        .unwrap();
    }
    let mut a = make_ctx(None);
    a.session_id = "env-bash-a".into();
    let mut b = make_ctx(None);
    b.session_id = "env-bash-b".into();
    let tool = BashTool::new();
    let command = json!({"command": "printf '%s:%s' \"$HTTPS_PROXY\" \"$JCODE_SESSION_ID\""});
    let (a, b) = tokio::join!(tool.execute(command.clone(), a), tool.execute(command, b));
    let a = a.unwrap().output;
    let b = b.unwrap().output;
    assert!(a.contains("proxy-a:env-bash-a"), "{a}");
    assert!(!a.contains("proxy-b"));
    assert!(b.contains("proxy-b:env-bash-b"), "{b}");
    assert!(!b.contains("proxy-a"));
    remove_session_env("env-bash-a");
    remove_session_env("env-bash-b");
}

#[cfg(unix)]
#[tokio::test]
async fn session_env_reload_persistable_command_receives_overrides() {
    let mut ctx = make_agent_ctx(jcode_agent_runtime::InterruptSignal::new());
    ctx.session_id = "env-bash-detached".into();
    crate::session_env::set_session_env(
        &ctx.session_id,
        std::collections::HashMap::from([("HTTPS_PROXY".into(), "proxy-detached".into())]),
    )
    .unwrap();
    let result = BashTool::new()
        .execute(
            json!({"command": "printf '%s:%s' \"$HTTPS_PROXY\" \"$JCODE_SESSION_ID\""}),
            ctx,
        )
        .await
        .unwrap();
    assert!(
        result.output.contains("proxy-detached:env-bash-detached"),
        "{}",
        result.output
    );
    crate::session_env::remove_session_env("env-bash-detached");
}

#[tokio::test]
async fn session_env_updates_affect_only_new_launches_and_invalid_updates_keep_bash_working() {
    use crate::session_env::{remove_session_env, set_session_env};
    let sid = "env-bash-updates";
    let mut ctx = make_ctx(None);
    ctx.session_id = sid.into();
    let tool = BashTool::new();
    let input = json!({"command": "printf '%s' \"${SESSION_ENV_REGRESSION_PROBE-unset}\""});
    for value in ["first", "second"] {
        set_session_env(
            sid,
            std::collections::HashMap::from([(
                "SESSION_ENV_REGRESSION_PROBE".into(),
                value.into(),
            )]),
        )
        .unwrap();
        assert!(
            set_session_env(
                sid,
                std::collections::HashMap::from([(
                    "SESSION_ENV_REGRESSION_PROBE".into(),
                    "invalid\0value".into()
                ),])
            )
            .is_err()
        );
        let result = tool.execute(input.clone(), ctx.clone()).await.unwrap();
        assert!(result.output.contains(value), "{}", result.output);
    }
    set_session_env(sid, std::collections::HashMap::new()).unwrap();
    let result = tool.execute(input, ctx).await.unwrap();
    assert!(result.output.contains("unset"), "{}", result.output);
    remove_session_env(sid);
}

#[tokio::test]
async fn session_env_background_snapshots_before_deferred_launch() {
    use crate::session_env::{remove_session_env, set_session_env};
    for clear in [false, true] {
        let sid = format!("env-bash-race-{clear}");
        let original =
            std::collections::HashMap::from([("HTTPS_PROXY".into(), "proxy-original".into())]);
        set_session_env(&sid, original).unwrap();
        let (reached_tx, reached_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        SESSION_ENV_LAUNCH_GATES
            .lock()
            .unwrap()
            .insert(sid.clone(), (reached_tx, release_rx));
        let mut ctx = make_ctx(None);
        ctx.session_id = sid.clone();
        let result = BashTool::new()
            .execute(
                json!({
                    "command": "printf '%s:%s\\n' \"$HTTPS_PROXY\" \"$JCODE_SESSION_ID\"",
                    "run_in_background": true, "notify": false,
                }),
                ctx,
            )
            .await
            .unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), reached_rx)
            .await
            .unwrap()
            .unwrap();
        if clear {
            set_session_env(&sid, std::collections::HashMap::new()).unwrap();
        } else {
            set_session_env(
                &sid,
                std::collections::HashMap::from([("HTTPS_PROXY".into(), "proxy-replaced".into())]),
            )
            .unwrap();
        }
        // Teardown must not erase the snapshot of this already-accepted job.
        remove_session_env(&sid);
        release_tx.send(()).unwrap();
        let metadata = result.metadata.unwrap();
        let task_id = metadata["task_id"].as_str().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let status = crate::background::global().status(task_id).await.unwrap();
                if status.status != BackgroundTaskStatus::Running {
                    assert_eq!(status.status, BackgroundTaskStatus::Completed);
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let output = crate::background::global().output(task_id).await.unwrap();
        assert!(
            output.contains(&format!("proxy-original:{sid}")),
            "{output}"
        );
        assert!(!output.contains("proxy-replaced"));
    }
}

#[cfg(unix)]
fn write_probe(dir: &std::path::Path, label: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("session-shell-probe");
    std::fs::write(&path, format!("#!/bin/sh\necho {label}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn session_shell_foreground_isolates_env_path_git_identity_and_folder() {
    use crate::session_env::{SessionShell, remove_session_env, set_session_shell};
    use std::collections::HashMap;

    let bin_a = tempfile::tempdir().unwrap();
    let bin_b = tempfile::tempdir().unwrap();
    let folder_a = tempfile::tempdir().unwrap();
    let folder_b = tempfile::tempdir().unwrap();
    write_probe(bin_a.path(), "path-a");
    write_probe(bin_b.path(), "path-b");
    let shell_a = SessionShell {
        env: HashMap::from([
            ("TASK_SHELL_KEY".into(), "alpha-key".into()),
            ("GIT_AUTHOR_NAME".into(), "Alice Author".into()),
            ("GIT_AUTHOR_EMAIL".into(), "alice@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Alice Committer".into()),
            (
                "GIT_COMMITTER_EMAIL".into(),
                "alice-committer@example.invalid".into(),
            ),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ]),
        path: vec![bin_a.path().to_string_lossy().into_owned()],
    };
    let shell_b = SessionShell {
        env: HashMap::from([
            ("TASK_SHELL_KEY".into(), "beta-key".into()),
            ("GIT_AUTHOR_NAME".into(), "Bob Author".into()),
            ("GIT_AUTHOR_EMAIL".into(), "bob@example.invalid".into()),
            ("GIT_COMMITTER_NAME".into(), "Bob Committer".into()),
            (
                "GIT_COMMITTER_EMAIL".into(),
                "bob-committer@example.invalid".into(),
            ),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ]),
        path: vec![bin_b.path().to_string_lossy().into_owned()],
    };
    let sid_a = "shell-bash-a";
    let sid_b = "shell-bash-b";
    set_session_shell(sid_a, shell_a).unwrap();
    set_session_shell(sid_b, shell_b).unwrap();
    let mut ctx_a = make_ctx(None);
    ctx_a.session_id = sid_a.into();
    ctx_a.working_dir = Some(folder_a.path().to_path_buf());
    let mut ctx_b = make_ctx(None);
    ctx_b.session_id = sid_b.into();
    ctx_b.working_dir = Some(folder_b.path().to_path_buf());
    let command = json!({
        "command": "printf '%s|%s|%s:%s|%s:%s|%s' \"${TASK_SHELL_KEY-unset}\" \"$(session-shell-probe)\" \"${GIT_AUTHOR_NAME-unset}\" \"${GIT_AUTHOR_EMAIL-unset}\" \"${GIT_COMMITTER_NAME-unset}\" \"${GIT_COMMITTER_EMAIL-unset}\" \"$PWD\""
    });
    let tool = BashTool::new();
    let (a, b) = tokio::join!(
        tool.execute(command.clone(), ctx_a),
        tool.execute(command, ctx_b)
    );
    let a = a.unwrap().output;
    let b = b.unwrap().output;
    let real_a = folder_a.path().canonicalize().unwrap();
    let real_b = folder_b.path().canonicalize().unwrap();
    assert!(
        a.contains(&format!(
            "alpha-key|path-a|Alice Author:alice@example.invalid|Alice Committer:alice-committer@example.invalid|{}",
            real_a.to_string_lossy()
        )),
        "{a}"
    );
    assert!(
        b.contains(&format!(
            "beta-key|path-b|Bob Author:bob@example.invalid|Bob Committer:bob-committer@example.invalid|{}",
            real_b.to_string_lossy()
        )),
        "{b}"
    );
    assert!(!a.contains("beta-key") && !a.contains("path-b") && !a.contains("Bob Author"));
    assert!(!b.contains("alpha-key") && !b.contains("path-a") && !b.contains("Alice Author"));
    assert!(
        std::env::var_os("TASK_SHELL_KEY").is_none(),
        "session shell must not mutate the daemon environment"
    );
    assert!(
        jcode_env::var("TASK_SHELL_KEY").is_err(),
        "session shell must not mutate the process-wide overlay"
    );
    remove_session_env(sid_a);
    remove_session_env(sid_b);
}

#[cfg(unix)]
#[tokio::test]
async fn session_shell_background_and_promoted_commands_keep_launch_snapshot() {
    use crate::session_env::{SessionShell, remove_session_env, set_session_shell};
    use std::collections::HashMap;

    let bin_a = tempfile::tempdir().unwrap();
    let bin_b = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    write_probe(bin_a.path(), "probe-a");
    write_probe(bin_b.path(), "probe-b");
    let make_shell = |key: &str, path: &std::path::Path| SessionShell {
        env: HashMap::from([("TASK_SHELL_KEY".into(), key.into())]),
        path: vec![path.to_string_lossy().into_owned()],
    };
    let sid = "shell-bash-background";
    let tool = BashTool::new();
    let mut ctx = make_ctx(None);
    ctx.session_id = sid.into();
    ctx.working_dir = Some(folder.path().to_path_buf());

    set_session_shell(sid, make_shell("background-key", bin_a.path())).unwrap();
    let command = "sleep 0.15; printf '%s|%s|%s' \"${TASK_SHELL_KEY-unset}\" \"$(session-shell-probe)\" \"$PWD\"";
    let result = tool
        .execute(
            json!({"command": command, "run_in_background": true, "notify": false}),
            ctx.clone(),
        )
        .await
        .unwrap();
    let metadata = result.metadata.expect("background metadata");
    let task_id = metadata["task_id"].as_str().unwrap().to_string();
    set_session_shell(sid, make_shell("foreground-key", bin_b.path())).unwrap();
    wait_background_done(&task_id).await;
    let output = crate::background::global().output(&task_id).await.unwrap();
    let real_folder = folder.path().canonicalize().unwrap();
    assert!(
        output.contains(&format!(
            "background-key|probe-a|{}",
            real_folder.to_string_lossy()
        )),
        "{output}"
    );
    assert!(!output.contains("foreground-key"));

    let foreground = tool
        .execute(
            json!({"command": "printf '%s|%s' \"${TASK_SHELL_KEY-unset}\" \"$(session-shell-probe)\""}),
            ctx.clone(),
        )
        .await
        .unwrap();
    assert!(
        foreground.output.contains("foreground-key|probe-b"),
        "{}",
        foreground.output
    );

    set_session_shell(sid, make_shell("promoted-key", bin_a.path())).unwrap();
    let result = tool
        .execute(
            json!({
                "command": "sleep 0.4; printf '%s|%s|%s' \"${TASK_SHELL_KEY-unset}\" \"$(session-shell-probe)\" \"$PWD\"",
                "timeout": 100
            }),
            ctx,
        )
        .await
        .unwrap();
    assert!(
        result.output.contains("continuing in background"),
        "{}",
        result.output
    );
    let metadata = result.metadata.unwrap();
    assert_eq!(metadata["timeout_promoted"], true);
    let task_id = metadata["task_id"].as_str().unwrap().to_string();
    set_session_shell(sid, make_shell("later-key", bin_b.path())).unwrap();
    wait_background_done(&task_id).await;
    let output = crate::background::global().output(&task_id).await.unwrap();
    assert!(
        output.contains(&format!(
            "promoted-key|probe-a|{}",
            real_folder.to_string_lossy()
        )),
        "{output}"
    );
    assert!(!output.contains("later-key"));
    remove_session_env(sid);
}

#[cfg(unix)]
async fn wait_background_done(task_id: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let status = crate::background::global().status(task_id).await.unwrap();
            if status.status != BackgroundTaskStatus::Running {
                assert_eq!(status.status, BackgroundTaskStatus::Completed);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn session_shell_reload_persistable_command_keeps_shell_snapshot() {
    use crate::session_env::{SessionShell, remove_session_env, set_session_shell};
    use std::collections::HashMap;

    let bin = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    write_probe(bin.path(), "detached-probe");
    let sid = "shell-bash-detached";
    let shell = SessionShell {
        env: HashMap::from([
            ("TASK_SHELL_KEY".into(), "detached-key".into()),
            ("GIT_AUTHOR_NAME".into(), "Detached Author".into()),
        ]),
        path: vec![bin.path().to_string_lossy().into_owned()],
    };
    set_session_shell(sid, shell).unwrap();
    let mut ctx = make_agent_ctx(jcode_agent_runtime::InterruptSignal::new());
    ctx.session_id = sid.into();
    ctx.working_dir = Some(folder.path().to_path_buf());
    let result = BashTool::new()
        .execute(
            json!({
                "command": "sleep 0.4; printf '%s|%s|%s|%s' \"${TASK_SHELL_KEY-unset}\" \"$(session-shell-probe)\" \"${GIT_AUTHOR_NAME-unset}\" \"$PWD\"",
                "timeout": 100
            }),
            ctx,
        )
        .await
        .unwrap();
    let metadata = result.metadata.expect("background metadata");
    assert_eq!(metadata["background"], true);
    assert_eq!(metadata["timeout_promoted"], true);
    let task_id = metadata["task_id"].as_str().unwrap().to_string();
    let output_file = metadata["output_file"]
        .as_str()
        .map(std::path::PathBuf::from);
    let status_file = metadata["status_file"]
        .as_str()
        .map(std::path::PathBuf::from);
    set_session_shell(
        sid,
        SessionShell {
            env: HashMap::from([("TASK_SHELL_KEY".into(), "later-key".into())]),
            path: Vec::new(),
        },
    )
    .unwrap();
    wait_background_done(&task_id).await;
    let output = crate::background::global().output(&task_id).await.unwrap();
    let real_folder = folder.path().canonicalize().unwrap();
    assert!(
        output.contains(&format!(
            "detached-key|detached-probe|Detached Author|{}",
            real_folder.to_string_lossy()
        )),
        "{output}"
    );
    assert!(!output.contains("later-key"));
    if let Some(path) = output_file {
        let _ = tokio::fs::remove_file(path).await;
    }
    if let Some(path) = status_file {
        let _ = tokio::fs::remove_file(path).await;
    }
    remove_session_env(sid);
}

#[cfg(unix)]
#[test]
fn session_shell_detached_wrapper_keeps_path_after_login_profile_reset() {
    use crate::session_env::{SessionShell, apply_to_std_command};
    use std::collections::HashMap;

    let bin = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let folder = tempfile::tempdir().unwrap();
    write_probe(bin.path(), "login-probe");
    std::fs::write(
        home.path().join(".bash_profile"),
        "export PATH=/usr/bin:/bin\nexport DETACHED_SHELL_KEY=profile-override\nexport LOGIN_PROFILE_RAN=1\n",
    )
    .unwrap();
    let shell = SessionShell {
        env: HashMap::from([
            ("DETACHED_SHELL_KEY".into(), "login-key".into()),
            ("PATH".into(), "/usr/bin:/bin".into()),
        ]),
        path: vec![bin.path().to_string_lossy().into_owned()],
    };
    let mut cmd = build_detached_shell_wrapper(
        "printf '%s|%s|%s|%s' \"${DETACHED_SHELL_KEY-unset}\" \"$(session-shell-probe)\" \"${LOGIN_PROFILE_RAN-unset}\" \"$PWD\"",
        &shell,
    );
    apply_to_std_command(&mut cmd, &shell);
    cmd.env("HOME", home.path())
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .current_dir(folder.path());
    let output = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stdout={stdout} stderr={stderr}");
    let real_folder = folder.path().canonicalize().unwrap();
    assert!(
        stdout.contains(&format!(
            "login-key|login-probe|1|{}",
            real_folder.to_string_lossy()
        )),
        "stdout={stdout} stderr={stderr}"
    );
}
