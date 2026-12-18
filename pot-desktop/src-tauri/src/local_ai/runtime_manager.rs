use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, Once,
};
use std::time::{Duration, Instant};
use tauri::Manager;

use super::backend::{
    probe_http_health, EndpointInfo, InferenceBackend, OllamaBackend, RuntimeConfig, RuntimeStatus,
};
use super::catalog::{find_runtime, load_catalog, RuntimeDescriptor};
use super::recommender::BackendKind;

static RUNTIME_STATE: Lazy<Mutex<ManagedRuntime>> =
    Lazy::new(|| Mutex::new(ManagedRuntime::default()));
static REAPER_INIT: Once = Once::new();
static INSTALLING_RUNTIME: AtomicBool = AtomicBool::new(false);

struct ManagedRuntime {
    child: Option<Child>,
    backend_kind: Option<BackendKind>,
    model_id: Option<String>,
    model_path: Option<PathBuf>,
    endpoint: Option<String>,
    vram_offload_layers: i32,
    idle_timeout_secs: u64,
    last_used_at: Instant,
    last_error: Option<String>,
}

impl Default for ManagedRuntime {
    fn default() -> Self {
        Self {
            child: None,
            backend_kind: None,
            model_id: None,
            model_path: None,
            endpoint: None,
            vram_offload_layers: 0,
            idle_timeout_secs: 300,
            last_used_at: Instant::now(),
            last_error: None,
        }
    }
}

impl ManagedRuntime {
    fn stop_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.endpoint = None;
        self.backend_kind = None;
        self.model_id = None;
        self.model_path = None;
        self.vram_offload_layers = 0;
    }

    fn snapshot(&mut self) -> RuntimeStatus {
        let mut running = false;
        if let Some(child) = self.child.as_mut() {
            match child.try_wait() {
                Ok(None) => running = true,
                Ok(Some(code)) => {
                    self.last_error = Some(format!("本地推理进程已退出（退出码：{code}）"));
                    self.child = None;
                    self.endpoint = None;
                }
                Err(err) => {
                    self.last_error = Some(format!("无法查询推理进程状态：{err}"));
                    self.child = None;
                    self.endpoint = None;
                }
            }
        }
        RuntimeStatus {
            running,
            backend: self
                .backend_kind
                .map(|b| backend_slug(b).to_string())
                .unwrap_or_else(|| "none".to_string()),
            model_id: self.model_id.clone(),
            model_path: self
                .model_path
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned()),
            endpoint: self.endpoint.clone(),
            idle_timeout_secs: self.idle_timeout_secs,
            idle_elapsed_secs: if running {
                self.last_used_at.elapsed().as_secs()
            } else {
                0
            },
            vram_offload_layers: self.vram_offload_layers,
            last_error: self.last_error.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledRuntimeInfo {
    pub id: String,
    pub backend: String,
    pub display_name: String,
    pub installed: bool,
    pub bundled: bool,
    pub executable_path: Option<String>,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnsureRunningRequest {
    pub backend: BackendKind,
    pub model_id: String,
    pub model_path: Option<String>,
    pub ollama_endpoint: Option<String>,
    pub ollama_model: Option<String>,
    pub idle_timeout_secs: Option<u64>,
    pub config: Option<RuntimeConfig>,
}

pub fn backend_slug(kind: BackendKind) -> &'static str {
    match kind {
        BackendKind::Cuda => "cuda",
        BackendKind::Vulkan => "vulkan",
        BackendKind::Metal => "metal",
        BackendKind::Cpu => "cpu",
        BackendKind::Ollama => "ollama",
    }
}

pub fn runtime_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path_resolver()
        .app_local_data_dir()
        .map(|p| p.join("local_ai").join("runtimes"))
        .ok_or_else(|| "无法定位本地应用数据目录。".to_string())
}

pub fn resolve_runtime_executable(
    app: &tauri::AppHandle,
    descriptor: &RuntimeDescriptor,
) -> Option<(PathBuf, bool)> {
    if let Ok(root) = runtime_root(app) {
        let user_dir = root.join(&descriptor.id);
        let direct = user_dir.join(&descriptor.executable);
        if direct.is_file() {
            return Some((direct, false));
        }
        if let Some(found) = find_executable_recursive(&user_dir, &descriptor.executable, 3) {
            return Some((found, false));
        }
    }
    if let Some(rel) = &descriptor.bundled_rel_path {
        if let Some(res_dir) = app.path_resolver().resource_dir() {
            let candidate = res_dir.join(rel);
            if candidate.is_file() {
                return Some((candidate, true));
            }
            let alt = res_dir.join("resources").join(rel);
            if alt.is_file() {
                return Some((alt, true));
            }
        }
    }
    None
}

fn find_executable_recursive(dir: &Path, target: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.eq_ignore_ascii_case(target))
                .unwrap_or(false)
        {
            return Some(path);
        }
        if path.is_dir() {
            if let Some(found) = find_executable_recursive(&path, target, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

pub fn list_installed_runtimes(app: &tauri::AppHandle) -> Vec<InstalledRuntimeInfo> {
    let current_platform = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    load_catalog()
        .runtimes
        .into_iter()
        .filter(|r| r.platform == current_platform)
        .map(|r| {
            let resolved = resolve_runtime_executable(app, &r);
            InstalledRuntimeInfo {
                id: r.id,
                backend: r.backend,
                display_name: r.display_name,
                installed: resolved.is_some(),
                bundled: resolved.as_ref().map(|(_, b)| *b).unwrap_or(false),
                executable_path: resolved.map(|(p, _)| p.to_string_lossy().into_owned()),
                version: r.version,
            }
        })
        .collect()
}

pub fn current_status() -> RuntimeStatus {
    let mut guard = RUNTIME_STATE.lock().unwrap();
    guard.snapshot()
}

pub fn set_idle_timeout(secs: u64) {
    let mut guard = RUNTIME_STATE.lock().unwrap();
    guard.idle_timeout_secs = secs;
}

pub fn unload_runtime(app: Option<&tauri::AppHandle>) -> RuntimeStatus {
    let status = {
        let mut guard = RUNTIME_STATE.lock().unwrap();
        guard.stop_child();
        guard.last_error = None;
        guard.snapshot()
    };
    if let Some(handle) = app {
        let _ = handle.emit_all("local-ai://runtime-status", &status);
    }
    status
}

pub fn shutdown_on_exit() {
    if let Ok(mut guard) = RUNTIME_STATE.lock() {
        guard.stop_child();
    }
}

fn ensure_reaper_started(app: tauri::AppHandle) {
    REAPER_INIT.call_once(|| {
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(15));
            let unloaded = {
                let mut guard = RUNTIME_STATE.lock().unwrap();
                let should_unload = guard.child.is_some()
                    && guard.idle_timeout_secs > 0
                    && guard.last_used_at.elapsed().as_secs() >= guard.idle_timeout_secs;
                if should_unload {
                    guard.stop_child();
                    guard.last_error = None;
                    Some(guard.snapshot())
                } else {
                    None
                }
            };
            if let Some(status) = unloaded {
                let _ = app.emit_all("local-ai://runtime-status", &status);
            }
        });
    });
}

fn pick_free_port() -> Result<u16, String> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("无法分配本地推理端口：{e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("无法读取本地推理端口：{e}"))?
        .port();
    Ok(port)
}

fn select_executable_for_backend(
    app: &tauri::AppHandle,
    requested: BackendKind,
) -> Result<(PathBuf, BackendKind, Option<String>), String> {
    let catalog = load_catalog();
    let platform = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };

    let try_find = |backend_str: &str| -> Option<PathBuf> {
        catalog
            .runtimes
            .iter()
            .filter(|r| r.platform == platform && r.backend == backend_str)
            .find_map(|r| resolve_runtime_executable(app, r).map(|(p, _)| p))
    };

    if let Some(path) = try_find(backend_slug(requested)) {
        return Ok((path, requested, None));
    }

    // Fallback chain: CUDA -> Vulkan -> CPU, Metal -> CPU
    if requested == BackendKind::Cuda {
        if let Some(path) = try_find("vulkan") {
            return Ok((
                path,
                BackendKind::Vulkan,
                Some("CUDA 引擎尚未安装，已自动回退到内置 Vulkan GPU 引擎。".to_string()),
            ));
        }
        if let Some(path) = try_find("cpu") {
            return Ok((
                path,
                BackendKind::Cpu,
                Some("未检测到 GPU 推理引擎，已自动回退到 CPU 引擎。".to_string()),
            ));
        }
    } else if requested == BackendKind::Vulkan || requested == BackendKind::Metal {
        if let Some(path) = try_find("cpu") {
            return Ok((
                path,
                BackendKind::Cpu,
                Some("GPU 推理引擎缺失，已自动回退到 CPU 引擎。".to_string()),
            ));
        }
    }

    Err("未找到本地推理引擎（llama-server），请先在设置面板点击「下载/安装推理引擎」。".to_string())
}

fn spawn_llama_server(
    exe_path: &Path,
    model_path: &Path,
    port: u16,
    ngl: i32,
    cfg: &RuntimeConfig,
) -> Result<Child, String> {
    let mut cmd = Command::new(exe_path);
    if let Some(parent) = exe_path.parent() {
        cmd.current_dir(parent);
    }
    cmd.arg("--model")
        .arg(model_path)
        .arg("--host")
        .arg("127.0.0.1")
        .arg("--port")
        .arg(port.to_string())
        .arg("--ctx-size")
        .arg(cfg.ctx_size.to_string())
        .arg("--parallel")
        .arg(cfg.parallel.to_string())
        .arg("--n-gpu-layers")
        .arg(ngl.to_string())
        .arg("--jinja")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    if let Some(threads) = cfg.threads {
        cmd.arg("--threads").arg(threads.to_string());
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }

    cmd.spawn()
        .map_err(|e| format!("无法启动本地推理进程（{}）：{e}", exe_path.display()))
}

fn wait_until_healthy(child: &mut Child, endpoint: &str, timeout: Duration) -> Result<(), String> {
    let start = Instant::now();
    let health_url = format!("{endpoint}/health");
    while start.elapsed() < timeout {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("推理进程启动失败并提前退出（退出码：{status}）。"));
        }
        if probe_http_health(&health_url) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("本地模型加载超时，请检查显存占用或改用更小参数模型。".to_string())
}

pub async fn ensure_running(
    app: tauri::AppHandle,
    req: EnsureRunningRequest,
) -> Result<EndpointInfo, String> {
    ensure_reaper_started(app.clone());

    if req.backend == BackendKind::Ollama {
        let ep = req
            .ollama_endpoint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("http://127.0.0.1:11434")
            .trim_end_matches('/')
            .to_string();
        let ep_check = ep.clone();
        let ok = tauri::async_runtime::spawn_blocking(move || OllamaBackend.health_check(&ep_check))
            .await
            .unwrap_or(false);
        if !ok {
            return Err(format!("无法连接到本机 Ollama 服务（{ep}），请确认 Ollama 已启动。"));
        }
        return Ok(EndpointInfo {
            endpoint: ep,
            backend: "ollama".to_string(),
            model_name: req.ollama_model.unwrap_or_else(|| req.model_id.clone()),
            reused: true,
            fallback_notice: None,
        });
    }

    let model_path_str = req
        .model_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "尚未选择或下载本地 GGUF 模型文件。".to_string())?;
    let model_path = PathBuf::from(model_path_str);
    if !model_path.is_file() {
        return Err(format!("找不到模型文件：{}", model_path.display()));
    }

    let idle_timeout = req.idle_timeout_secs.unwrap_or(300);

    // Fast path: reuse running process if same model and healthy.
    {
        let mut guard = RUNTIME_STATE.lock().unwrap();
        guard.idle_timeout_secs = idle_timeout;
        let status = guard.snapshot();
        if status.running
            && guard.model_path.as_ref() == Some(&model_path)
            && guard.backend_kind == Some(req.backend)
        {
            if let Some(ep) = guard.endpoint.clone() {
                guard.last_used_at = Instant::now();
                return Ok(EndpointInfo {
                    endpoint: ep,
                    backend: backend_slug(req.backend).to_string(),
                    model_name: req.model_id,
                    reused: true,
                    fallback_notice: None,
                });
            }
        }
        guard.stop_child();
    }

    let (exe_path, effective_backend, initial_fallback_notice) =
        select_executable_for_backend(&app, req.backend)?;
    let cfg = req.config.unwrap_or_default();
    let requested_ngl = if effective_backend == BackendKind::Cpu {
        0
    } else {
        cfg.n_gpu_layers
    };

    let app_clone = app.clone();
    let model_id_clone = req.model_id.clone();
    let model_path_clone = model_path.clone();

    let (endpoint, final_backend, final_ngl, child, fallback_notice) =
        tauri::async_runtime::spawn_blocking(move || {
            let port = pick_free_port()?;
            let ep = format!("http://127.0.0.1:{port}");
            let mut child =
                spawn_llama_server(&exe_path, &model_path_clone, port, requested_ngl, &cfg)?;
            match wait_until_healthy(&mut child, &ep, Duration::from_secs(75)) {
                Ok(()) => Ok((
                    ep,
                    effective_backend,
                    requested_ngl,
                    child,
                    initial_fallback_notice,
                )),
                Err(gpu_err) if requested_ngl > 0 => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let retry_port = pick_free_port()?;
                    let retry_ep = format!("http://127.0.0.1:{retry_port}");
                    let mut cpu_child =
                        spawn_llama_server(&exe_path, &model_path_clone, retry_port, 0, &cfg)?;
                    wait_until_healthy(&mut cpu_child, &retry_ep, Duration::from_secs(90))
                        .map_err(|cpu_err| {
                            format!("GPU 启动失败（{gpu_err}），且 CPU 回退也失败（{cpu_err}）。")
                        })?;
                    let notice = Some(format!(
                        "GPU 初始化失败（{gpu_err}），已自动回退到 CPU 推理。"
                    ));
                    Ok((retry_ep, BackendKind::Cpu, 0, cpu_child, notice))
                }
                Err(err) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    Err(err)
                }
            }
        })
        .await
        .map_err(|e| format!("启动本地模型线程异常：{e}"))??;

    let status_snapshot = {
        let mut guard = RUNTIME_STATE.lock().unwrap();
        guard.child = Some(child);
        guard.backend_kind = Some(final_backend);
        guard.model_id = Some(model_id_clone.clone());
        guard.model_path = Some(model_path);
        guard.endpoint = Some(endpoint.clone());
        guard.vram_offload_layers = final_ngl;
        guard.idle_timeout_secs = idle_timeout;
        guard.last_used_at = Instant::now();
        guard.last_error = fallback_notice.clone();
        guard.snapshot()
    };
    let _ = app_clone.emit_all("local-ai://runtime-status", &status_snapshot);

    Ok(EndpointInfo {
        endpoint,
        backend: backend_slug(final_backend).to_string(),
        model_name: model_id_clone,
        reused: false,
        fallback_notice,
    })
}

struct RuntimeInstallGuard;
impl Drop for RuntimeInstallGuard {
    fn drop(&mut self) {
        INSTALLING_RUNTIME.store(false, Ordering::SeqCst);
    }
}

pub async fn install_runtime(
    app: tauri::AppHandle,
    runtime_id: String,
) -> Result<InstalledRuntimeInfo, String> {
    if INSTALLING_RUNTIME.swap(true, Ordering::SeqCst) {
        return Err("正在下载并安装推理引擎，请稍候。".to_string());
    }
    let _guard = RuntimeInstallGuard;

    let descriptor = find_runtime(&runtime_id)
        .ok_or_else(|| format!("未找到推理引擎配置：{runtime_id}"))?;
    let target_dir = runtime_root(&app)?.join(&descriptor.id);
    fs::create_dir_all(&target_dir)
        .map_err(|e| format!("无法创建推理引擎目录：{e}"))?;

    let _ = app.emit_all(
        "local-ai://runtime-progress",
        json!({ "runtime_id": descriptor.id, "percent": 0, "detail": "正在连接下载源..." }),
    );

    let archive_path = target_dir.join("runtime.zip");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("无法创建下载客户端：{e}"))?;

    let mut urls = vec![descriptor.download_url.clone()];
    if let Some(ref fb) = descriptor.fallback_url {
        urls.push(fb.clone());
    }

    let mut downloaded_ok = false;
    let mut last_err = String::new();
    for url in urls {
        match download_archive_to(&app, &client, &descriptor.id, &url, &archive_path).await {
            Ok(()) => {
                downloaded_ok = true;
                break;
            }
            Err(e) => last_err = e,
        }
    }
    if !downloaded_ok {
        return Err(format!("推理引擎下载失败：{last_err}"));
    }

    if let Some(expected) = descriptor.sha256.as_deref() {
        let actual = file_sha256(&archive_path)?;
        if actual != expected.to_ascii_lowercase() {
            let _ = fs::remove_file(&archive_path);
            return Err("推理引擎安装包 SHA256 校验失败，请重试。".to_string());
        }
    }

    let _ = app.emit_all(
        "local-ai://runtime-progress",
        json!({ "runtime_id": descriptor.id, "percent": 92, "detail": "正在解压推理引擎..." }),
    );

    let extract_dir = target_dir.clone();
    let archive_clone = archive_path.clone();
    tauri::async_runtime::spawn_blocking(move || extract_zip_safe(&archive_clone, &extract_dir))
        .await
        .map_err(|e| format!("解压任务异常：{e}"))??;
    let _ = fs::remove_file(&archive_path);

    let resolved = resolve_runtime_executable(&app, &descriptor)
        .ok_or_else(|| format!("解压完成但未找到可执行文件 {}", descriptor.executable))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&resolved.0) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = fs::set_permissions(&resolved.0, perms);
        }
    }

    let _ = fs::write(
        target_dir.join("installed.json"),
        serde_json::to_vec_pretty(&json!({
            "id": descriptor.id,
            "version": descriptor.version,
            "executable": resolved.0,
        }))
        .unwrap_or_default(),
    );

    let _ = app.emit_all(
        "local-ai://runtime-progress",
        json!({ "runtime_id": descriptor.id, "percent": 100, "detail": "推理引擎已就绪" }),
    );

    Ok(InstalledRuntimeInfo {
        id: descriptor.id,
        backend: descriptor.backend,
        display_name: descriptor.display_name,
        installed: true,
        bundled: false,
        executable_path: Some(resolved.0.to_string_lossy().into_owned()),
        version: descriptor.version,
    })
}

async fn download_archive_to(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    runtime_id: &str,
    url: &str,
    dest: &Path,
) -> Result<(), String> {
    let mut resp = client
        .get(url)
        .header("User-Agent", "Pot-Translate-Next")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let total = resp.content_length().unwrap_or(0);
    let mut file = fs::File::create(dest).map_err(|e| e.to_string())?;
    let mut downloaded = 0u64;
    let mut last_emit = Instant::now();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;
        if last_emit.elapsed() >= Duration::from_millis(120) {
            let percent = if total > 0 {
                ((downloaded as f64 / total as f64) * 90.0).min(90.0) as u32
            } else {
                10
            };
            let _ = app.emit_all(
                "local-ai://runtime-progress",
                json!({
                    "runtime_id": runtime_id,
                    "percent": percent,
                    "downloaded": downloaded,
                    "total": total,
                    "detail": "正在下载推理引擎..."
                }),
            );
            last_emit = Instant::now();
        }
    }
    file.sync_all().map_err(|e| e.to_string())?;
    Ok(())
}

fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn extract_zip_safe(archive_path: &Path, target_dir: &Path) -> Result<(), String> {
    let file = fs::File::open(archive_path).map_err(|e| format!("无法打开压缩包：{e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("压缩包损坏：{e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let rel = entry
            .enclosed_name()
            .ok_or_else(|| "压缩包内包含不安全路径。".to_string())?
            .to_path_buf();
        let out_path = target_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut out_file = fs::File::create(&out_path).map_err(|e| e.to_string())?;
            std::io::copy(&mut entry, &mut out_file).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
