use serde::{Deserialize, Serialize};

use super::backend::{EndpointInfo, RuntimeStatus};
use super::catalog::{load_catalog, Catalog};
use super::hardware_probe::{probe_hardware, HardwareProfile};
use super::model_manager::{
    cancel_download, delete_model, download_model, import_local_gguf, list_installed_models,
    list_partial_downloads, load_settings, update_settings, DownloadSource, InstalledModelInfo,
    LocalAiSettings, LocalAiSettingsPatch, PartialDownloadInfo,
};
use super::recommender::{recommend, DeploymentRecommendation};
use super::runtime_manager::{
    current_status, ensure_running, install_runtime, list_installed_runtimes, unload_runtime,
    EnsureRunningRequest, InstalledRuntimeInfo,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareReport {
    pub profile: HardwareProfile,
    pub recommendation: DeploymentRecommendation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalAiStateSnapshot {
    pub settings: LocalAiSettings,
    pub installed_models: Vec<InstalledModelInfo>,
    pub partial_downloads: Vec<PartialDownloadInfo>,
    pub installed_runtimes: Vec<InstalledRuntimeInfo>,
    pub runtime_status: RuntimeStatus,
}

#[tauri::command]
pub async fn local_ai_probe_hardware(
    ollama_endpoint: Option<String>,
) -> Result<HardwareReport, String> {
    let profile = probe_hardware(ollama_endpoint.as_deref()).await;
    let recommendation = recommend(&profile);
    Ok(HardwareReport {
        profile,
        recommendation,
    })
}

#[tauri::command]
pub fn local_ai_get_catalog() -> Catalog {
    load_catalog()
}

#[tauri::command]
pub fn local_ai_get_state(app: tauri::AppHandle) -> Result<LocalAiStateSnapshot, String> {
    let settings = load_settings(&app)?;
    super::runtime_manager::set_idle_timeout(settings.idle_timeout_secs);
    let installed_models = list_installed_models(&app)?;
    let partial_downloads = list_partial_downloads(&app)?;
    let installed_runtimes = list_installed_runtimes(&app);
    let runtime_status = current_status();
    Ok(LocalAiStateSnapshot {
        settings,
        installed_models,
        partial_downloads,
        installed_runtimes,
        runtime_status,
    })
}

#[tauri::command]
pub fn local_ai_update_settings(
    app: tauri::AppHandle,
    patch: LocalAiSettingsPatch,
) -> Result<LocalAiSettings, String> {
    update_settings(&app, patch)
}

#[tauri::command]
pub async fn local_ai_download_model(
    app: tauri::AppHandle,
    model_id: String,
    source: Option<DownloadSource>,
) -> Result<InstalledModelInfo, String> {
    download_model(app, model_id, source).await
}

#[tauri::command]
pub fn local_ai_cancel_download(model_id: String) {
    cancel_download(&model_id);
}

#[tauri::command]
pub fn local_ai_delete_model(
    app: tauri::AppHandle,
    model_id: String,
) -> Result<(), String> {
    delete_model(&app, &model_id)
}

#[tauri::command]
pub fn local_ai_import_gguf(
    app: tauri::AppHandle,
    path: String,
    copy_to_dir: bool,
) -> Result<InstalledModelInfo, String> {
    import_local_gguf(&app, &path, copy_to_dir)
}

#[tauri::command]
pub async fn local_ai_install_runtime(
    app: tauri::AppHandle,
    runtime_id: String,
) -> Result<InstalledRuntimeInfo, String> {
    install_runtime(app, runtime_id).await
}

#[tauri::command]
pub async fn local_ai_ensure_running(
    app: tauri::AppHandle,
    request: EnsureRunningRequest,
) -> Result<EndpointInfo, String> {
    ensure_running(app, request).await
}

#[tauri::command]
pub fn local_ai_unload_runtime(app: tauri::AppHandle) -> RuntimeStatus {
    unload_runtime(Some(&app))
}

#[tauri::command]
pub fn local_ai_runtime_status() -> RuntimeStatus {
    current_status()
}
