use super::*;

#[cfg(unix)]
struct AcpTestHome {
    _directory: tempfile::TempDir,
    previous_home: Option<std::ffi::OsString>,
    previous_runtime_dir: Option<std::ffi::OsString>,
    previous_socket: Option<std::ffi::OsString>,
}

#[cfg(unix)]
impl AcpTestHome {
    fn new() -> Self {
        let directory = tempfile::tempdir().expect("ACP test home");
        let previous_home = std::env::var_os("JCODE_HOME");
        let previous_runtime_dir = std::env::var_os("JCODE_RUNTIME_DIR");
        let previous_socket = std::env::var_os("JCODE_SOCKET");
        crate::env::set_var("JCODE_HOME", directory.path());
        crate::env::set_var("JCODE_RUNTIME_DIR", directory.path().join("runtime"));
        crate::env::set_var("JCODE_SOCKET", directory.path().join("jcode.sock"));
        Self {
            _directory: directory,
            previous_home,
            previous_runtime_dir,
            previous_socket,
        }
    }
}

#[cfg(unix)]
impl Drop for AcpTestHome {
    fn drop(&mut self) {
        if let Some(previous) = &self.previous_home {
            crate::env::set_var("JCODE_HOME", previous);
        } else {
            crate::env::remove_var("JCODE_HOME");
        }
        if let Some(previous) = &self.previous_runtime_dir {
            crate::env::set_var("JCODE_RUNTIME_DIR", previous);
        } else {
            crate::env::remove_var("JCODE_RUNTIME_DIR");
        }
        if let Some(previous) = &self.previous_socket {
            crate::env::set_var("JCODE_SOCKET", previous);
        } else {
            crate::env::remove_var("JCODE_SOCKET");
        }
    }
}

/// Answer each daemon request with `done`, capturing the first prompt message.
#[cfg(unix)]
fn spawn_fake_acp_daemon(
    listener: tokio::net::UnixListener,
) -> tokio::sync::oneshot::Receiver<Value> {
    let (prompt_tx, prompt_rx) = tokio::sync::oneshot::channel::<Value>();
    tokio::spawn(async move {
        let mut prompt_tx = Some(prompt_tx);
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let (reader, mut writer) = stream.into_split();
            let mut reader = BufReader::new(reader);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                    break;
                }
                let Ok(request) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if request["type"] == "message"
                    && let Some(tx) = prompt_tx.take()
                {
                    let _ = tx.send(request.clone());
                }
                let Some(id) = request.get("id") else {
                    continue;
                };
                let response = json!({"type": "done", "id": id});
                if writer
                    .write_all(format!("{response}\n").as_bytes())
                    .await
                    .is_err()
                {
                    break;
                }
            }
        }
    });
    prompt_rx
}

/// A fork must be addressable by the id it returns, so a prompt on the
/// requesting connection reaches the copy. This is the end-to-end proof that
/// the adapter registers the copy rather than the parent or a transient id.
#[cfg(unix)]
#[tokio::test]
async fn forked_session_accepts_a_prompt_on_the_requesting_connection() {
    let _guard = crate::storage::lock_test_env();
    let _home = AcpTestHome::new();
    let mut parent = crate::session::Session::create(None, None);
    parent.save_prepared().expect("save parent session");
    let parent_id = parent.id.clone();
    assert!(
        crate::session::session_exists(&parent_id),
        "parent session must be visible before forking"
    );

    let socket = crate::server::socket_path();
    std::fs::create_dir_all(socket.parent().expect("socket parent")).expect("runtime dir");
    let listener = tokio::net::UnixListener::bind(&socket).expect("bind fake daemon");
    let prompt_rx = spawn_fake_acp_daemon(listener);

    let runtime = AcpRuntime::new(AcpProfile::Standard, ProviderChoice::Claude, None, None);
    runtime
        .handle_session_fork(JsonRpcMessage {
            id: Some(json!(1)),
            method: Some("session/fork".into()),
            params: json!({"sessionId": parent_id}),
            result: None,
            error: None,
        })
        .await
        .expect("fork should attach");

    let child_id = {
        let sessions = runtime.sessions.lock().await;
        assert_eq!(sessions.len(), 1, "fork should register one session");
        sessions.keys().next().expect("forked session").clone()
    };
    assert_ne!(child_id, parent_id);

    runtime
        .handle_session_prompt(JsonRpcMessage {
            id: Some(json!(2)),
            method: Some("session/prompt".into()),
            params: json!({
                "sessionId": child_id,
                "prompt": [{"type": "text", "text": "continue in the fork"}]
            }),
            result: None,
            error: None,
        })
        .await
        .expect("prompt should be accepted");

    let prompt = tokio::time::timeout(std::time::Duration::from_secs(2), prompt_rx)
        .await
        .expect("prompt should reach the forked connection")
        .expect("fake daemon should observe the prompt");
    assert_eq!(prompt["content"], "continue in the fork");
}
