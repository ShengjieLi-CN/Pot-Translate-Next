use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeStatus {
    pub running: bool,
    pub backend: String,
    pub model_id: Option<String>,
    pub model_path: Option<String>,
    pub endpoint: Option<String>,
    pub idle_timeout_secs: u64,
    pub idle_elapsed_secs: u64,
    pub vram_offload_layers: i32,
    pub last_error: Option<String>,
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        Self {
            running: false,
            backend: "none".to_string(),
            model_id: None,
            model_path: None,
            endpoint: None,
            idle_timeout_secs: 300,
            idle_elapsed_secs: 0,
            vram_offload_layers: 0,
            last_error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndpointInfo {
    pub endpoint: String,
    pub backend: String,
    pub model_name: String,
    pub reused: bool,
    pub fallback_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    pub n_gpu_layers: i32,
    pub ctx_size: u32,
    pub parallel: u32,
    pub threads: Option<usize>,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            n_gpu_layers: 99,
            ctx_size: 4096,
            parallel: 2,
            threads: None,
        }
    }
}

pub trait InferenceBackend: Send + Sync {
    fn id(&self) -> &'static str;
    fn supports_model_path(&self, model_path: &Path) -> bool;
    fn health_check(&self, endpoint: &str) -> bool;
}

pub struct LlamaCppBackend {
    pub id: &'static str,
}

impl InferenceBackend for LlamaCppBackend {
    fn id(&self) -> &'static str {
        self.id
    }

    fn supports_model_path(&self, model_path: &Path) -> bool {
        model_path.is_file()
            && model_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("gguf"))
                .unwrap_or(false)
    }

    fn health_check(&self, endpoint: &str) -> bool {
        probe_http_health(&format!("{}/health", endpoint.trim_end_matches('/')))
    }
}

pub struct OllamaBackend;

impl InferenceBackend for OllamaBackend {
    fn id(&self) -> &'static str {
        "ollama"
    }

    fn supports_model_path(&self, _model_path: &Path) -> bool {
        true
    }

    fn health_check(&self, endpoint: &str) -> bool {
        probe_http_health(&format!("{}/api/tags", endpoint.trim_end_matches('/')))
    }
}

/// V2 NPU backend placeholder descriptor to keep the runtime registry uniform.
#[allow(dead_code)]
pub struct NpuBackendStub {
    pub id: &'static str,
    pub engine_name: &'static str,
}

impl InferenceBackend for NpuBackendStub {
    fn id(&self) -> &'static str {
        self.id
    }

    fn supports_model_path(&self, _model_path: &Path) -> bool {
        false
    }

    fn health_check(&self, _endpoint: &str) -> bool {
        false
    }
}

pub fn probe_http_health(url: &str) -> bool {
    use std::io::{Read, Write};
    use std::net::{TcpStream, ToSocketAddrs};

    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    let Ok(mut addrs) = host_port.to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(600)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host_port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(req.as_bytes()).is_err() {
        return false;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = stream.read(&mut buf) else {
        return false;
    };
    let header = String::from_utf8_lossy(&buf[..n]);
    header.starts_with("HTTP/1.1 200") || header.starts_with("HTTP/1.0 200")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn llama_backend_validates_gguf_extension() {
        let dir = std::env::temp_dir();
        let file = dir.join("pot_test_dummy.gguf");
        std::fs::write(&file, b"GGUF").unwrap();
        let backend = LlamaCppBackend { id: "vulkan" };
        assert!(backend.supports_model_path(&file));
        assert!(!backend.supports_model_path(&dir.join("missing.gguf")));
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn npu_stub_is_not_ready_in_v1() {
        let stub = NpuBackendStub {
            id: "openvino_npu",
            engine_name: "OpenVINO GenAI",
        };
        assert_eq!(stub.id(), "openvino_npu");
        assert!(!stub.health_check("http://127.0.0.1:1"));
    }
}
