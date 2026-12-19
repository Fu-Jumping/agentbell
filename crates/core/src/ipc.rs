use serde_json::Value;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

/// 单条本地通信消息的最大字节数（防异常或恶意进程打满内存）。
pub const MAX_IPC_BYTES: usize = 512 * 1024;

#[cfg(windows)]
const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
#[cfg(windows)]
const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;
#[cfg(windows)]
const ERROR_PIPE_BUSY: i32 = 231;

/// Windows 命名管道繁忙时的指数退避（8、16、32、64ms，封顶 64ms）。
fn pipe_busy_backoff_ms(attempt: u32) -> u64 {
    (8u64 << attempt.min(3)).min(64)
}

/// 连接到后台：
/// - Windows：命名管道 \\.\pipe\agentbell.v1.<user>（限制模拟级别为 Identification，防被冒充提权；遇忙碌短暂退避重试）
/// - Unix：域套接字（见 paths::socket_path）
#[cfg(windows)]
async fn connect() -> Result<tokio::net::windows::named_pipe::NamedPipeClient, String> {
    let name = crate::paths::pipe_name();
    let mut attempt = 0u32;
    loop {
        match tokio::net::windows::named_pipe::ClientOptions::new()
            .security_qos_flags(SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION)
            .open(&name)
        {
            Ok(client) => return Ok(client),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                tokio::time::sleep(Duration::from_millis(pipe_busy_backoff_ms(attempt))).await;
                attempt = attempt.saturating_add(1);
            }
            Err(e) => return Err(e.to_string()),
        }
    }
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
    if line.len() > MAX_IPC_BYTES {
        return Err(format!("ipc payload exceeds {} bytes", MAX_IPC_BYTES));
    }

    let response = tokio::time::timeout(Duration::from_millis(budget_ms), async {
        let mut client = connect().await?;
        client.write_all(&line).await.map_err(|e| e.to_string())?;
        client.flush().await.map_err(|e| e.to_string())?;
        let mut limited = BufReader::new(client.take((MAX_IPC_BYTES + 1) as u64));
        let mut buf = String::new();
        limited
            .read_line(&mut buf)
            .await
            .map_err(|e| e.to_string())?;
        if buf.len() > MAX_IPC_BYTES {
            return Err("ipc response too large".to_string());
        }
        if buf.trim().is_empty() {
            return Err("empty response".to_string());
        }
        Ok::<String, String>(buf)
    })
    .await
    .map_err(|_| "ipc timeout".to_string())??;

    serde_json::from_str(response.trim()).map_err(|e| e.to_string())
}

pub async fn send_event(event: &crate::event::Event) -> Result<Value, String> {
    send_event_with(event, 120).await
}

pub async fn send_event_with(event: &crate::event::Event, budget_ms: u64) -> Result<Value, String> {
    let payload = serde_json::to_value(event).map_err(|e| e.to_string())?;
    roundtrip(&payload, budget_ms).await
}

/// 构建命令信封：忽略 extra 里的保留字段，避免外部参数覆盖 v/kind/id/action。
pub fn build_command_payload(action: &str, extra: Value) -> Value {
    let mut obj = serde_json::Map::new();
    if let Value::Object(extra_obj) = extra {
        for (k, v) in extra_obj {
            if matches!(k.as_str(), "v" | "kind" | "id" | "action") {
                continue;
            }
            obj.insert(k, v);
        }
    }
    obj.insert("v".into(), Value::from(crate::event::PROTOCOL_VERSION));
    obj.insert("kind".into(), Value::from("command"));
    obj.insert("id".into(), Value::from(uuid::Uuid::new_v4().to_string()));
    obj.insert("action".into(), Value::from(action));
    Value::Object(obj)
}

pub async fn send_command(action: &str, extra: Value) -> Result<Value, String> {
    let payload = build_command_payload(action, extra);
    roundtrip(&payload, 800).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_command_payload_protects_envelope_fields() {
        let built = build_command_payload(
            "status",
            serde_json::json!({
                "action": "quit",
                "kind": "event",
                "v": 99,
                "id": "forged",
                "minutes": 5
            }),
        );
        assert_eq!(built["v"], crate::event::PROTOCOL_VERSION);
        assert_eq!(built["kind"], "command");
        assert_eq!(built["action"], "status");
        assert_ne!(built["id"], "forged");
        assert_eq!(built["minutes"], 5);
    }

    #[test]
    fn roundtrip_rejects_oversized_payload() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let huge = serde_json::json!({ "blob": "x".repeat(MAX_IPC_BYTES + 16) });
        let err = rt.block_on(roundtrip(&huge, 100)).unwrap_err();
        assert!(err.contains("exceeds"), "{err}");
    }

    #[test]
    fn pipe_busy_backoff_caps_at_64ms() {
        assert_eq!(pipe_busy_backoff_ms(0), 8);
        assert_eq!(pipe_busy_backoff_ms(1), 16);
        assert_eq!(pipe_busy_backoff_ms(2), 32);
        assert_eq!(pipe_busy_backoff_ms(3), 64);
        assert_eq!(pipe_busy_backoff_ms(10), 64);
        assert_eq!(pipe_busy_backoff_ms(u32::MAX), 64);
    }
}
