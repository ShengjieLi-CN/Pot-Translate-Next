use crate::window::get_daemon_window;
use log::{info, warn};
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Condvar, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

struct BridgeState {
    ready: AtomicBool,
    queue: (Mutex<VecDeque<Value>>, Condvar),
    pending: Mutex<HashMap<String, mpsc::Sender<Result<Value, String>>>>,
}

static BRIDGE: Lazy<BridgeState> = Lazy::new(|| BridgeState {
    ready: AtomicBool::new(false),
    queue: (Mutex::new(VecDeque::new()), Condvar::new()),
    pending: Mutex::new(HashMap::new()),
});

#[tauri::command]
pub fn bridge_ready() {
    info!("Bridge daemon ready");
    BRIDGE.ready.store(true, Ordering::SeqCst);
}

#[tauri::command]
pub async fn bridge_next() -> Result<Value, String> {
    info!("Bridge poll waiting");
    tauri::async_runtime::spawn_blocking(|| {
        let (lock, cvar) = &BRIDGE.queue;
        let mut queue = lock.lock().unwrap();
        loop {
            if let Some(task) = queue.pop_front() {
                info!("Bridge poll dispatched task");
                return Ok(task);
            }
            let (guard, timeout) = cvar
                .wait_timeout(queue, Duration::from_secs(25))
                .unwrap();
            queue = guard;
            if timeout.timed_out() && queue.is_empty() {
                return Ok(Value::Null);
            }
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn bridge_respond(
    id: String,
    ok: bool,
    data: Option<Value>,
    error_message: Option<String>,
) {
    info!("Bridge respond received id={} ok={}", id, ok);
    let sender = {
        let mut pending = BRIDGE.pending.lock().unwrap();
        pending.remove(&id)
    };
    if let Some(tx) = sender {
        let result = if ok {
            Ok(data.unwrap_or(Value::Null))
        } else {
            Err(error_message.unwrap_or_else(|| "Unknown bridge error".to_string()))
        };
        let _ = tx.send(result);
    }
}

pub fn is_daemon_ready() -> bool {
    BRIDGE.ready.load(Ordering::SeqCst)
}

pub fn is_allowed_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("chrome-extension://")
        || lower.starts_with("safari-web-extension://")
        || lower.starts_with("moz-extension://")
        || lower.starts_with("extension://")
        || lower == "http://localhost"
        || lower.starts_with("http://localhost:")
        || lower == "https://localhost"
        || lower.starts_with("https://localhost:")
        || lower == "http://127.0.0.1"
        || lower.starts_with("http://127.0.0.1:")
        || lower == "https://127.0.0.1"
        || lower.starts_with("https://127.0.0.1:")
        || lower.starts_with("tauri://")
        || lower == "https://tauri.localhost"
}

fn wait_for_daemon_ready(max_wait: Duration) -> bool {
    if is_daemon_ready() {
        return true;
    }
    let _ = get_daemon_window();
    let deadline = Instant::now() + max_wait;
    while Instant::now() < deadline {
        if is_daemon_ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    is_daemon_ready()
}

pub fn request_daemon(
    action: &str,
    payload: Value,
    timeout: Duration,
) -> Result<Value, (u16, String)> {
    if !wait_for_daemon_ready(Duration::from_secs(5)) {
        return Err((
            503,
            "Pot-Translate-Next 后台服务尚未就绪，请稍后重试".to_string(),
        ));
    }

    let id = Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::channel();
    {
        let mut pending = BRIDGE.pending.lock().unwrap();
        pending.insert(id.clone(), tx);
    }

    {
        let (lock, cvar) = &BRIDGE.queue;
        let mut queue = lock.lock().unwrap();
        queue.push_back(json!({
            "id": id,
            "action": action,
            "payload": payload,
        }));
        cvar.notify_one();
    }

    match rx.recv_timeout(timeout) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => {
            warn!("Bridge action {} returned error: {}", action, message);
            Err((400, message))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let mut pending = BRIDGE.pending.lock().unwrap();
            pending.remove(&id);
            warn!("Bridge action {} timed out ({})", action, id);
            Err((504, "Pot-Translate-Next 处理请求超时".to_string()))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err((500, "Pot-Translate-Next 后台服务通道已关闭".to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::is_allowed_origin;

    #[test]
    fn allows_browser_extensions_and_loopback_origins() {
        assert!(is_allowed_origin(""));
        assert!(is_allowed_origin("chrome-extension://abcdefghijklmnop"));
        assert!(is_allowed_origin("safari-web-extension://12345678-1234"));
        assert!(is_allowed_origin("moz-extension://abcdef"));
        assert!(is_allowed_origin("http://127.0.0.1:60828"));
        assert!(is_allowed_origin("http://localhost:5173"));
    }

    #[test]
    fn rejects_arbitrary_web_origins() {
        assert!(!is_allowed_origin("https://example.com"));
        assert!(!is_allowed_origin("http://localhost.evil.com"));
        assert!(!is_allowed_origin("http://127.0.0.1.evil.com"));
    }
}
