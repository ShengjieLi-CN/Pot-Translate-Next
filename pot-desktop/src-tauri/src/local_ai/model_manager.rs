use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tauri::Manager;

use super::catalog::{find_model, load_catalog};
use super::runtime_manager::{current_status, unload_runtime};

static ACTIVE_DOWNLOADS: Lazy<Mutex<HashMap<String, Arc<AtomicBool>>>> =
    Lazy::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadSource {
    Modelscope,
    HfMirror,
}

impl Default for DownloadSource {
    fn default() -> Self {
        DownloadSource::Modelscope
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportedModelEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub prompt_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiSettings {
    pub models_dir: String,
    pub preferred_source: DownloadSource,
    pub idle_timeout_secs: u64,
    #[serde(default)]
    pub imported_models: Vec<ImportedModelEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiSettingsPatch {
    pub models_dir: Option<String>,
    pub preferred_source: Option<DownloadSource>,
    pub idle_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledModelInfo {
    pub id: String,
    pub name: String,
    pub path: String,
    pub filename: String,
    pub size_bytes: u64,
    pub is_imported: bool,
    pub prompt_profile: String,
    pub quant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartialDownloadInfo {
    pub model_id: String,
    pub downloaded_bytes: u64,
}

fn data_root(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path_resolver()
        .app_local_data_dir()
        .map(|p| p.join("local_ai"))
        .ok_or_else(|| "无法定位本地应用数据目录。".to_string())
}

fn default_models_dir(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(data_root(app)?.join("models"))
}

fn settings_file(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    Ok(data_root(app)?.join("settings.json"))
}

pub fn load_settings(app: &tauri::AppHandle) -> Result<LocalAiSettings, String> {
    let default_dir = default_models_dir(app)?;
    let file = settings_file(app)?;
    let mut settings = if file.is_file() {
        let raw = fs::read_to_string(&file).map_err(|e| format!("读取本地 AI 配置失败：{e}"))?;
        serde_json::from_str::<LocalAiSettings>(&raw).unwrap_or_else(|_| LocalAiSettings {
            models_dir: default_dir.to_string_lossy().into_owned(),
            preferred_source: DownloadSource::Modelscope,
            idle_timeout_secs: 300,
            imported_models: Vec::new(),
        })
    } else {
        LocalAiSettings {
            models_dir: default_dir.to_string_lossy().into_owned(),
            preferred_source: DownloadSource::Modelscope,
            idle_timeout_secs: 300,
            imported_models: Vec::new(),
        }
    };
    if settings.models_dir.trim().is_empty() {
        settings.models_dir = default_dir.to_string_lossy().into_owned();
    }
    fs::create_dir_all(&settings.models_dir).ok();
    Ok(settings)
}

pub fn save_settings(app: &tauri::AppHandle, settings: &LocalAiSettings) -> Result<(), String> {
    let root = data_root(app)?;
    fs::create_dir_all(&root).map_err(|e| format!("无法创建本地 AI 配置目录：{e}"))?;
    let json = serde_json::to_vec_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(settings_file(app)?, json).map_err(|e| format!("保存本地 AI 配置失败：{e}"))?;
    Ok(())
}

pub fn update_settings(
    app: &tauri::AppHandle,
    patch: LocalAiSettingsPatch,
) -> Result<LocalAiSettings, String> {
    let mut settings = load_settings(app)?;
    if let Some(dir) = patch.models_dir {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            fs::create_dir_all(&path)
                .map_err(|e| format!("无法使用模型存储目录（{}）：{e}", path.display()))?;
            let probe = path.join(".pot_write_probe");
            fs::write(&probe, b"ok")
                .map_err(|e| format!("模型存储目录不可写（{}）：{e}", path.display()))?;
            let _ = fs::remove_file(probe);
            settings.models_dir = path.to_string_lossy().into_owned();
        }
    }
    if let Some(src) = patch.preferred_source {
        settings.preferred_source = src;
    }
    if let Some(timeout) = patch.idle_timeout_secs {
        settings.idle_timeout_secs = timeout;
        super::runtime_manager::set_idle_timeout(timeout);
    }
    save_settings(app, &settings)?;
    Ok(settings)
}

pub fn verify_gguf_magic(path: &Path) -> Result<(), String> {
    let mut file = fs::File::open(path).map_err(|e| format!("无法读取模型文件：{e}"))?;
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic)
        .map_err(|_| "模型文件大小异常或已损坏。".to_string())?;
    if &magic != b"GGUF" {
        return Err("文件头校验失败：该文件不是有效的 GGUF 模型文件。".to_string());
    }
    Ok(())
}

fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("读取模型校验文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn list_installed_models(app: &tauri::AppHandle) -> Result<Vec<InstalledModelInfo>, String> {
    let settings = load_settings(app)?;
    let catalog = load_catalog();
    let models_dir = PathBuf::from(&settings.models_dir);
    let mut result = Vec::new();

    if models_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&models_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let is_gguf = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("gguf"))
                    .unwrap_or(false);
                if !is_gguf {
                    continue;
                }
                let filename = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string();
                let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
                if let Some(cat) = catalog.models.iter().find(|m| m.filename == filename) {
                    result.push(InstalledModelInfo {
                        id: cat.id.clone(),
                        name: cat.name.clone(),
                        path: path.to_string_lossy().into_owned(),
                        filename,
                        size_bytes,
                        is_imported: false,
                        prompt_profile: cat.prompt_profile.clone(),
                        quant: Some(cat.quant.clone()),
                    });
                } else {
                    result.push(InstalledModelInfo {
                        id: format!("local:{filename}"),
                        name: filename.trim_end_matches(".gguf").to_string(),
                        path: path.to_string_lossy().into_owned(),
                        filename,
                        size_bytes,
                        is_imported: true,
                        prompt_profile: "generic".to_string(),
                        quant: None,
                    });
                }
            }
        }
    }

    for imp in &settings.imported_models {
        let p = PathBuf::from(&imp.path);
        if !p.is_file() {
            continue;
        }
        let path_str = p.to_string_lossy().into_owned();
        if result.iter().any(|r| r.path == path_str) {
            continue;
        }
        let filename = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&imp.name)
            .to_string();
        let size_bytes = fs::metadata(&p).map(|m| m.len()).unwrap_or(imp.size_bytes);
        result.push(InstalledModelInfo {
            id: imp.id.clone(),
            name: imp.name.clone(),
            path: path_str,
            filename,
            size_bytes,
            is_imported: true,
            prompt_profile: imp.prompt_profile.clone(),
            quant: None,
        });
    }

    Ok(result)
}

pub fn list_partial_downloads(app: &tauri::AppHandle) -> Result<Vec<PartialDownloadInfo>, String> {
    let settings = load_settings(app)?;
    let catalog = load_catalog();
    let models_dir = PathBuf::from(&settings.models_dir);
    let mut partials = Vec::new();
    for model in catalog.models {
        let part = models_dir.join(format!("{}.part", model.filename));
        if let Ok(meta) = fs::metadata(&part) {
            if meta.len() > 0 {
                partials.push(PartialDownloadInfo {
                    model_id: model.id,
                    downloaded_bytes: meta.len(),
                });
            }
        }
    }
    Ok(partials)
}

pub fn import_local_gguf(
    app: &tauri::AppHandle,
    source_path: &str,
    copy_to_dir: bool,
) -> Result<InstalledModelInfo, String> {
    let src = PathBuf::from(source_path.trim());
    if !src.is_file() {
        return Err("所选文件不存在。".to_string());
    }
    let is_gguf = src
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gguf"))
        .unwrap_or(false);
    if !is_gguf {
        return Err("仅支持导入 .gguf 格式的本地量化模型文件。".to_string());
    }
    verify_gguf_magic(&src)?;

    let mut settings = load_settings(app)?;
    let filename = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "无法读取模型文件名。".to_string())?
        .to_string();

    let final_path = if copy_to_dir {
        let models_dir = PathBuf::from(&settings.models_dir);
        fs::create_dir_all(&models_dir).map_err(|e| format!("无法创建模型目录：{e}"))?;
        let dest = models_dir.join(&filename);
        if src != dest {
            fs::copy(&src, &dest).map_err(|e| format!("复制模型文件失败：{e}"))?;
        }
        dest
    } else {
        src.clone()
    };

    let size_bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
    let path_str = final_path.to_string_lossy().into_owned();
    let id = format!("imported:{filename}");
    let display_name = filename.trim_end_matches(".gguf").to_string();

    settings.imported_models.retain(|m| m.path != path_str && m.id != id);
    settings.imported_models.push(ImportedModelEntry {
        id: id.clone(),
        name: display_name.clone(),
        path: path_str.clone(),
        size_bytes,
        prompt_profile: "generic".to_string(),
    });
    save_settings(app, &settings)?;

    Ok(InstalledModelInfo {
        id,
        name: display_name,
        path: path_str,
        filename,
        size_bytes,
        is_imported: true,
        prompt_profile: "generic".to_string(),
        quant: None,
    })
}

pub fn delete_model(app: &tauri::AppHandle, model_id_or_path: &str) -> Result<(), String> {
    let mut settings = load_settings(app)?;
    let models = list_installed_models(app)?;
    let target = models
        .into_iter()
        .find(|m| m.id == model_id_or_path || m.path == model_id_or_path);

    let models_dir = PathBuf::from(&settings.models_dir);
    if let Some(item) = target {
        let status = current_status();
        if status.running && status.model_path.as_deref() == Some(item.path.as_str()) {
            let _ = unload_runtime(Some(app));
        }
        let target_path = PathBuf::from(&item.path);
        // Delete managed files inside models_dir; for external referenced imports, only unlink.
        if target_path.starts_with(&models_dir) && target_path.is_file() {
            fs::remove_file(&target_path).map_err(|e| format!("删除模型文件失败：{e}"))?;
        }
        settings
            .imported_models
            .retain(|m| m.id != item.id && m.path != item.path);
        save_settings(app, &settings)?;
    }

    // Also remove partial download cache if matching catalog id
    if let Some(cat) = find_model(model_id_or_path) {
        let part = models_dir.join(format!("{}.part", cat.filename));
        let meta = models_dir.join(format!("{}.part.meta", cat.filename));
        let _ = fs::remove_file(part);
        let _ = fs::remove_file(meta);
    }

    Ok(())
}

pub fn cancel_download(model_id: &str) {
    if let Ok(guard) = ACTIVE_DOWNLOADS.lock() {
        if let Some(flag) = guard.get(model_id) {
            flag.store(true, Ordering::SeqCst);
        }
    }
}

struct DownloadRegistration {
    model_id: String,
}

impl Drop for DownloadRegistration {
    fn drop(&mut self) {
        if let Ok(mut guard) = ACTIVE_DOWNLOADS.lock() {
            guard.remove(&self.model_id);
        }
    }
}

#[derive(Serialize, Deserialize)]
struct PartMeta {
    url: String,
}

pub async fn download_model(
    app: tauri::AppHandle,
    model_id: String,
    source_override: Option<DownloadSource>,
) -> Result<InstalledModelInfo, String> {
    let model = find_model(&model_id)
        .ok_or_else(|| format!("未在模型目录中找到：{model_id}"))?;
    let settings = load_settings(&app)?;
    let models_dir = PathBuf::from(&settings.models_dir);
    fs::create_dir_all(&models_dir).map_err(|e| format!("无法创建模型目录：{e}"))?;

    let final_path = models_dir.join(&model.filename);
    if final_path.is_file() && verify_gguf_magic(&final_path).is_ok() {
        let size_bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
        return Ok(InstalledModelInfo {
            id: model.id,
            name: model.name,
            path: final_path.to_string_lossy().into_owned(),
            filename: model.filename,
            size_bytes,
            is_imported: false,
            prompt_profile: model.prompt_profile,
            quant: Some(model.quant),
        });
    }

    let cancel_flag = {
        let mut guard = ACTIVE_DOWNLOADS.lock().unwrap();
        if guard.contains_key(&model_id) {
            return Err("该模型正在下载中，请勿重复启动。".to_string());
        }
        let flag = Arc::new(AtomicBool::new(false));
        guard.insert(model_id.clone(), flag.clone());
        flag
    };
    let _reg = DownloadRegistration {
        model_id: model_id.clone(),
    };

    let preferred = source_override.unwrap_or(settings.preferred_source);
    let sources = match preferred {
        DownloadSource::Modelscope => [
            ("modelscope", model.modelscope_url.clone()),
            ("hf_mirror", model.hf_mirror_url.clone()),
        ],
        DownloadSource::HfMirror => [
            ("hf_mirror", model.hf_mirror_url.clone()),
            ("modelscope", model.modelscope_url.clone()),
        ],
    };

    let part_path = models_dir.join(format!("{}.part", model.filename));
    let meta_path = models_dir.join(format!("{}.part.meta", model.filename));

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(3600))
        .build()
        .map_err(|e| format!("无法初始化下载器：{e}"))?;

    let mut last_err = String::new();
    let mut succeeded = false;

    for (source_name, url) in sources {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err("已取消模型下载，断点缓存已保留。".to_string());
        }
        match download_resumable(
            &app,
            &client,
            &model.id,
            source_name,
            &url,
            &part_path,
            &meta_path,
            &cancel_flag,
        )
        .await
        {
            Ok(()) => {
                succeeded = true;
                break;
            }
            Err(e) => {
                if cancel_flag.load(Ordering::SeqCst) {
                    let _ = app.emit_all(
                        "local-ai://download-progress",
                        json!({
                            "model_id": model.id,
                            "status": "cancelled",
                            "detail": "已暂停下载"
                        }),
                    );
                    return Err("已暂停模型下载，下次可断点续传。".to_string());
                }
                last_err = format!("{source_name}: {e}");
            }
        }
    }

    if !succeeded {
        let _ = app.emit_all(
            "local-ai://download-progress",
            json!({
                "model_id": model.id,
                "status": "error",
                "detail": &last_err
            }),
        );
        return Err(format!("所有镜像源均下载失败（{last_err}）。可切换源重试或手动导入本地 GGUF 模型。"));
    }

    let _ = app.emit_all(
        "local-ai://download-progress",
        json!({
            "model_id": model.id,
            "status": "verifying",
            "detail": "正在校验 GGUF 文件完整性..."
        }),
    );

    if let Err(err) = verify_gguf_magic(&part_path) {
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&meta_path);
        return Err(err);
    }
    if let Some(expected) = model.sha256.as_deref() {
        let actual = file_sha256(&part_path)?;
        if actual != expected.to_ascii_lowercase() {
            let _ = fs::remove_file(&part_path);
            let _ = fs::remove_file(&meta_path);
            return Err("模型 SHA256 校验不匹配，已清理损坏文件，请重新下载。".to_string());
        }
    }

    fs::rename(&part_path, &final_path).map_err(|e| format!("保存模型文件失败：{e}"))?;
    let _ = fs::remove_file(&meta_path);

    let size_bytes = fs::metadata(&final_path).map(|m| m.len()).unwrap_or(0);
    let _ = app.emit_all(
        "local-ai://download-progress",
        json!({
            "model_id": model.id,
            "status": "completed",
            "downloaded_bytes": size_bytes,
            "total_bytes": size_bytes,
            "percent": 100
        }),
    );

    Ok(InstalledModelInfo {
        id: model.id,
        name: model.name,
        path: final_path.to_string_lossy().into_owned(),
        filename: model.filename,
        size_bytes,
        is_imported: false,
        prompt_profile: model.prompt_profile,
        quant: Some(model.quant),
    })
}

async fn download_resumable(
    app: &tauri::AppHandle,
    client: &reqwest::Client,
    model_id: &str,
    source_name: &str,
    url: &str,
    part_path: &Path,
    meta_path: &Path,
    cancel_flag: &AtomicBool,
) -> Result<(), String> {
    let mut existing_offset = 0u64;
    if part_path.is_file() {
        let same_url = fs::read_to_string(meta_path)
            .ok()
            .and_then(|s| serde_json::from_str::<PartMeta>(&s).ok())
            .map(|m| m.url == url)
            .unwrap_or(false);
        if same_url {
            existing_offset = fs::metadata(part_path).map(|m| m.len()).unwrap_or(0);
        }
    }

    let mut req = client.get(url).header("User-Agent", "Pot-Translate-Next");
    if existing_offset > 0 {
        req = req.header("Range", format!("bytes={existing_offset}-"));
    }

    let mut resp = req.send().await.map_err(|e| e.to_string())?;
    if existing_offset > 0 && resp.status() == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        return Ok(());
    }
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }

    let is_partial = resp.status() == reqwest::StatusCode::PARTIAL_CONTENT;
    let (mut file, mut downloaded) = if is_partial && existing_offset > 0 {
        let f = OpenOptions::new()
            .append(true)
            .open(part_path)
            .map_err(|e| e.to_string())?;
        (f, existing_offset)
    } else {
        let f = fs::File::create(part_path).map_err(|e| e.to_string())?;
        (f, 0u64)
    };

    let _ = fs::write(
        meta_path,
        serde_json::to_vec(&PartMeta {
            url: url.to_string(),
        })
        .unwrap_or_default(),
    );

    let remaining = resp.content_length().unwrap_or(0);
    let total_bytes = if remaining > 0 {
        downloaded + remaining
    } else {
        0
    };

    let start_time = Instant::now();
    let start_offset = downloaded;
    let mut last_emit = Instant::now();

    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if cancel_flag.load(Ordering::SeqCst) {
            let _ = file.flush();
            return Err("cancelled".to_string());
        }
        file.write_all(&chunk).map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;

        if last_emit.elapsed() >= Duration::from_millis(120) {
            let elapsed = start_time.elapsed().as_secs_f64().max(0.1);
            let speed = ((downloaded - start_offset) as f64 / elapsed) as u64;
            let percent = if total_bytes > 0 {
                ((downloaded as f64 / total_bytes as f64) * 100.0).min(99.9)
            } else {
                0.0
            };
            let _ = app.emit_all(
                "local-ai://download-progress",
                json!({
                    "model_id": model_id,
                    "source": source_name,
                    "status": "downloading",
                    "downloaded_bytes": downloaded,
                    "total_bytes": total_bytes,
                    "speed_bytes_per_sec": speed,
                    "percent": percent
                }),
            );
            last_emit = Instant::now();
        }
    }
    file.sync_all().map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gguf_magic_validation_accepts_gguf_and_rejects_html() {
        let dir = std::env::temp_dir();
        let good = dir.join("pot_test_valid_header.gguf");
        let bad = dir.join("pot_test_bad_header.gguf");
        fs::write(&good, b"GGUF\x03\x00\x00\x00").unwrap();
        fs::write(&bad, b"<!DOCTYPE html>").unwrap();

        assert!(verify_gguf_magic(&good).is_ok());
        assert!(verify_gguf_magic(&bad).is_err());

        let _ = fs::remove_file(good);
        let _ = fs::remove_file(bad);
    }
}
