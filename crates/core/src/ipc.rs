use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// 连接到后台：
/// - Windows：命名管道 \\.\pipe\agentbell.v1.<user>
/// - Unix：域套接字 <data>/agentbell.<user>.sock
#[cfg(windows)]
async fn connect() -> Result<tokio::net::windows::named_pipe::NamedPipeClient, String> {
    tokio::net::windows::named_pipe::ClientOptions::new()
        .open(crate::paths::pipe_name())
        .map_err(|e| e.to_string())
}

#[cfg(unix)]
async fn connect() -> Result<tokio::net::UnixStream, String> {
    tokio::net::UnixStream::connect(crate::paths::socket_path())
        .await
        .map_err(|e| e.to_string())
}

pub async fn roundtrip(payload: &Value, budget_ms: u64) -> Result<Value, String> {
    let line = {
        let mut line = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        line.push(b'\n');
        line
    };

    let response = tokio::time::timeout(Duration::from_millis(budget_ms), async {
        let mut client = connect().await?;
        client.write_all(&line).await.map_err(|e| e.to_string())?;
        client.flush().await.map_err(|e| e.to_string())?;
        let mut reader = BufReader::new(client);
        let mut buf = String::new();
        reader.read_line(&mut buf).await.map_err(|e| e.to_string())?;
        if buf.trim().is_empty() {
            return Err("empty response".to_string());
        }
        Ok::<String, String>(buf)
    })
    .await
    .map_err(|_| "pipe timeout".to_string())??;

    serde_json::from_str(response.trim()).map_err(|e| e.to_string())
}

pub async fn send_event(event: &crate::event::Event) -> Result<Value, String> {
    send_event_with(event, 120).await
}

pub async fn send_event_with(
    event: &crate::event::Event,
    budget_ms: u64,
) -> Result<Value, String> {
    let payload = serde_json::to_value(event).map_err(|e| e.to_string())?;
    roundtrip(&payload, budget_ms).await
}

pub async fn send_command(action: &str, extra: Value) -> Result<Value, String> {
    let mut payload = serde_json::json!({
        "v": crate::event::PROTOCOL_VERSION,
        "kind": "command",
        "id": uuid::Uuid::new_v4().to_string(),
        "action": action,
    });
    if let (Some(obj), Some(extra_obj)) = (payload.as_object_mut(), extra.as_object()) {
        for (k, v) in extra_obj {
            obj.insert(k.clone(), v.clone());
        }
    }
    roundtrip(&payload, 800).await
}
