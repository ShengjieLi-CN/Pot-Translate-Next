use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsKind {
    Windows,
    MacOs,
    Linux,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuVendor {
    Nvidia,
    Amd,
    Intel,
    Apple,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GpuAdapterInfo {
    pub name: String,
    pub vendor: GpuVendor,
    pub vendor_id: u32,
    pub dedicated_vram_mb: u64,
    pub shared_vram_mb: u64,
    pub is_discrete: bool,
    pub driver_version: Option<String>,
    pub supports_vulkan: bool,
    pub supports_metal: bool,
    pub cuda_driver_version: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NpuVendor {
    Intel,
    Amd,
    Qualcomm,
    Apple,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NpuInfo {
    pub name: String,
    pub vendor: NpuVendor,
    pub driver_status: String,
    pub backend_hint: String,
    pub ready_in_v1: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OllamaInfo {
    pub reachable: bool,
    pub endpoint: String,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub os: OsKind,
    pub arch: String,
    pub cpu_name: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub avx2: bool,
    pub avx512: bool,
    pub neon: bool,
    pub gpus: Vec<GpuAdapterInfo>,
    pub npus: Vec<NpuInfo>,
    pub ollama: OllamaInfo,
    pub probed_at_epoch_ms: u64,
}

pub fn vendor_from_pci_id(vendor_id: u32) -> GpuVendor {
    match vendor_id {
        0x10DE => GpuVendor::Nvidia,
        0x1002 | 0x1022 => GpuVendor::Amd,
        0x8086 => GpuVendor::Intel,
        0x106B => GpuVendor::Apple,
        _ => GpuVendor::Other,
    }
}

pub fn format_cuda_version(raw: i32) -> Option<String> {
    if raw <= 0 {
        return None;
    }
    let major = raw / 1000;
    let minor = (raw % 1000) / 10;
    Some(format!("{major}.{minor}"))
}

pub fn parse_ollama_tags(body: &str) -> Vec<String> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(models) = json.get("models").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    models
        .iter()
        .filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(str::to_owned))
        .collect()
}

pub fn parse_windows_npu_devices(output: &str) -> Vec<NpuInfo> {
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut current = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                blocks.push(current);
                current = Vec::new();
            }
        } else {
            current.push(trimmed);
        }
    }
    if !current.is_empty() {
        blocks.push(current);
    }

    let mut result = Vec::new();
    for block in blocks {
        let mut description: Option<String> = None;
        let mut class_name: Option<String> = None;
        let mut status: Option<String> = None;
        let mut instance_id: Option<String> = None;

        for line in &block {
            if let Some((_, val)) = split_kv(line) {
                let lower = line.to_ascii_lowercase();
                if lower.starts_with("device description") || lower.starts_with("设备描述") {
                    description = Some(val.to_string());
                } else if lower.starts_with("class name") || lower.starts_with("类名") {
                    class_name = Some(val.to_string());
                } else if lower.starts_with("status") || lower.starts_with("状态") {
                    status = Some(val.to_string());
                } else if lower.starts_with("instance id") || lower.starts_with("实例 id") {
                    instance_id = Some(val.to_string());
                }
            }
        }

        let name = match description {
            Some(d) if !d.is_empty() => d,
            _ => continue,
        };
        let combined = format!(
            "{} {} {}",
            name,
            class_name.as_deref().unwrap_or(""),
            instance_id.as_deref().unwrap_or("")
        )
        .to_ascii_lowercase();

        let is_npu = combined.contains("computeaccelerator")
            || combined.contains("ai boost")
            || combined.contains("npu")
            || combined.contains("ryzen ai")
            || combined.contains("amd ipu")
            || combined.contains("hexagon")
            || combined.contains("neural");

        if !is_npu {
            continue;
        }

        let (vendor, backend_hint) = if combined.contains("intel") || combined.contains("8086") {
            (NpuVendor::Intel, "openvino_npu")
        } else if combined.contains("amd") || combined.contains("ryzen") || combined.contains("1022") {
            (NpuVendor::Amd, "ryzen_ai_npu")
        } else if combined.contains("qualcomm") || combined.contains("hexagon") || combined.contains("qcom") {
            (NpuVendor::Qualcomm, "onnx_qnn")
        } else {
            (NpuVendor::Other, "onnx_directml")
        };

        if !result.iter().any(|existing: &NpuInfo| existing.name == name) {
            result.push(NpuInfo {
                name,
                vendor,
                driver_status: status.unwrap_or_else(|| "已就绪".to_string()),
                backend_hint: backend_hint.to_string(),
                ready_in_v1: false,
            });
        }
    }
    result
}

fn split_kv(line: &str) -> Option<(&str, &str)> {
    let idx = line.find(':').or_else(|| line.find('：'))?;
    let key = line[..idx].trim();
    let sep_len = if line[idx..].starts_with('：') {
        '：'.len_utf8()
    } else {
        1
    };
    let val = line[idx + sep_len..].trim();
    Some((key, val))
}

pub fn parse_macos_displays_json(
    raw: &str,
    total_ram_mb: u64,
    arch: &str,
) -> (Vec<GpuAdapterInfo>, Vec<NpuInfo>) {
    let mut gpus = Vec::new();
    let mut npus = Vec::new();
    let is_apple_silicon = arch == "aarch64";

    if let Ok(json) = serde_json::from_str::<serde_json::Value>(raw) {
        if let Some(items) = json.get("SPDisplaysDataType").and_then(|v| v.as_array()) {
            for item in items {
                let name = item
                    .get("sppci_model")
                    .or_else(|| item.get("_name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Apple GPU")
                    .to_string();
                let vendor_str = item
                    .get("spdisplays_vendor")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let metal_supported = item
                    .get("spdisplays_metal")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_ascii_lowercase().contains("supported") || s.contains("spdisplays_metal"))
                    .unwrap_or(is_apple_silicon);
                let vram_raw = item
                    .get("spdisplays_vram")
                    .or_else(|| item.get("spdisplays_vram_shared"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let parsed_vram = parse_vram_string_mb(vram_raw);

                let (vendor, vendor_id, dedicated, shared, is_discrete) =
                    if is_apple_silicon || vendor_str.contains("apple") || name.contains("Apple M") {
                        (
                            GpuVendor::Apple,
                            0x106B,
                            0,
                            total_ram_mb,
                            false,
                        )
                    } else if vendor_str.contains("amd") || vendor_str.contains("ati") {
                        (GpuVendor::Amd, 0x1002, parsed_vram, 0, parsed_vram >= 1024)
                    } else if vendor_str.contains("nvidia") {
                        (GpuVendor::Nvidia, 0x10DE, parsed_vram, 0, parsed_vram >= 1024)
                    } else if vendor_str.contains("intel") {
                        (GpuVendor::Intel, 0x8086, 0, parsed_vram.max(1536), false)
                    } else {
                        (GpuVendor::Other, 0, parsed_vram, 0, false)
                    };

                gpus.push(GpuAdapterInfo {
                    name,
                    vendor,
                    vendor_id,
                    dedicated_vram_mb: dedicated,
                    shared_vram_mb: shared,
                    is_discrete,
                    driver_version: item
                        .get("spdisplays_metal")
                        .and_then(|v| v.as_str())
                        .map(str::to_owned),
                    supports_vulkan: false,
                    supports_metal: metal_supported,
                    cuda_driver_version: None,
                });
            }
        }
    }

    if is_apple_silicon {
        npus.push(NpuInfo {
            name: "Apple Neural Engine (ANE)".to_string(),
            vendor: NpuVendor::Apple,
            driver_status: "已就绪".to_string(),
            backend_hint: "coreml_ane".to_string(),
            ready_in_v1: false,
        });
    }

    (gpus, npus)
}

fn parse_vram_string_mb(s: &str) -> u64 {
    let lower = s.to_ascii_lowercase();
    let num: f64 = lower
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|tok| !tok.is_empty())
        .and_then(|tok| tok.parse().ok())
        .unwrap_or(0.0);
    if num <= 0.0 {
        return 0;
    }
    if lower.contains("gb") {
        (num * 1024.0) as u64
    } else {
        num as u64
    }
}

pub async fn probe_ollama(endpoint: &str) -> OllamaInfo {
    let normalized = endpoint.trim_end_matches('/');
    let url = format!("{normalized}/api/tags");
    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_millis(400))
        .timeout(Duration::from_millis(800))
        .build()
    {
        Ok(c) => c,
        Err(_) => {
            return OllamaInfo {
                reachable: false,
                endpoint: normalized.to_string(),
                models: Vec::new(),
            }
        }
    };

    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => match resp.text().await {
            Ok(body) => OllamaInfo {
                reachable: true,
                endpoint: normalized.to_string(),
                models: parse_ollama_tags(&body),
            },
            Err(_) => OllamaInfo {
                reachable: true,
                endpoint: normalized.to_string(),
                models: Vec::new(),
            },
        },
        _ => OllamaInfo {
            reachable: false,
            endpoint: normalized.to_string(),
            models: Vec::new(),
        },
    }
}

pub async fn probe_hardware(ollama_endpoint: Option<&str>) -> HardwareProfile {
    let endpoint = ollama_endpoint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("http://127.0.0.1:11434")
        .to_string();

    let ollama_handle = tauri::async_runtime::spawn(async move { probe_ollama(&endpoint).await });
    let base = tauri::async_runtime::spawn_blocking(probe_hardware_sync).await;
    let ollama = ollama_handle.await.unwrap_or_default();

    let mut profile = base.unwrap_or_else(|_| fallback_profile());
    profile.ollama = ollama;
    profile
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn fallback_profile() -> HardwareProfile {
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    HardwareProfile {
        os: current_os(),
        arch: std::env::consts::ARCH.to_string(),
        cpu_name: "Unknown CPU".to_string(),
        physical_cores: logical,
        logical_cores: logical,
        total_ram_mb: 8192,
        available_ram_mb: 4096,
        avx2: false,
        avx512: false,
        neon: cfg!(target_arch = "aarch64"),
        gpus: Vec::new(),
        npus: Vec::new(),
        ollama: OllamaInfo::default(),
        probed_at_epoch_ms: now_epoch_ms(),
    }
}

fn current_os() -> OsKind {
    if cfg!(target_os = "windows") {
        OsKind::Windows
    } else if cfg!(target_os = "macos") {
        OsKind::MacOs
    } else if cfg!(target_os = "linux") {
        OsKind::Linux
    } else {
        OsKind::Unknown
    }
}

#[cfg(target_os = "windows")]
fn probe_hardware_sync() -> HardwareProfile {
    use windows::core::{s, w};
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

    let logical_cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);

    let (total_ram_mb, available_ram_mb) = unsafe {
        let mut mem = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        if GlobalMemoryStatusEx(&mut mem).is_ok() {
            (
                mem.ullTotalPhys / (1024 * 1024),
                mem.ullAvailPhys / (1024 * 1024),
            )
        } else {
            (8192, 4096)
        }
    };

    let vulkan_available = unsafe {
        match LoadLibraryW(w!("vulkan-1.dll")) {
            Ok(h) if !h.is_invalid() => {
                let _ = FreeLibrary(h);
                true
            }
            _ => false,
        }
    };

    let cuda_version = unsafe {
        match LoadLibraryW(w!("nvcuda.dll")) {
            Ok(h) if !h.is_invalid() => {
                let ver = if let Some(sym) = GetProcAddress(h, s!("cuDriverGetVersion")) {
                    let func: unsafe extern "system" fn(*mut i32) -> i32 =
                        std::mem::transmute(sym);
                    let mut raw: i32 = 0;
                    if func(&mut raw) == 0 {
                        format_cuda_version(raw)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let _ = FreeLibrary(h);
                ver
            }
            _ => None,
        }
    };

    let mut gpus = Vec::new();
    unsafe {
        if let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() {
            let mut idx = 0u32;
            while let Ok(adapter) = factory.EnumAdapters1(idx) {
                idx += 1;
                if let Ok(desc) = adapter.GetDesc1() {
                    // Skip Microsoft Basic Render Driver / software adapters
                    if (desc.Flags & 2) != 0 || desc.VendorId == 0x1414 {
                        continue;
                    }
                    let len = desc
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.Description.len());
                    let name = String::from_utf16_lossy(&desc.Description[..len])
                        .trim()
                        .to_string();
                    let vendor = vendor_from_pci_id(desc.VendorId);
                    let dedicated_vram_mb = (desc.DedicatedVideoMemory as u64) / (1024 * 1024);
                    let shared_vram_mb = (desc.SharedSystemMemory as u64) / (1024 * 1024);
                    let is_discrete = match vendor {
                        GpuVendor::Nvidia | GpuVendor::Amd => dedicated_vram_mb >= 512,
                        GpuVendor::Intel => dedicated_vram_mb >= 2048,
                        _ => dedicated_vram_mb >= 1024,
                    };
                    let adapter_cuda = if vendor == GpuVendor::Nvidia {
                        cuda_version.clone()
                    } else {
                        None
                    };
                    gpus.push(GpuAdapterInfo {
                        name,
                        vendor,
                        vendor_id: desc.VendorId,
                        dedicated_vram_mb,
                        shared_vram_mb,
                        is_discrete,
                        driver_version: None,
                        supports_vulkan: vulkan_available,
                        supports_metal: false,
                        cuda_driver_version: adapter_cuda,
                    });
                }
            }
        }
    }

    let npus = probe_windows_npus();
    let cpu_name = probe_windows_cpu_name();

    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    let (avx2, avx512) = (
        std::is_x86_feature_detected!("avx2"),
        std::is_x86_feature_detected!("avx512f"),
    );
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    let (avx2, avx512) = (false, false);

    HardwareProfile {
        os: OsKind::Windows,
        arch: std::env::consts::ARCH.to_string(),
        cpu_name,
        physical_cores: logical_cores,
        logical_cores,
        total_ram_mb,
        available_ram_mb,
        avx2,
        avx512,
        neon: cfg!(target_arch = "aarch64"),
        gpus,
        npus,
        ollama: OllamaInfo::default(),
        probed_at_epoch_ms: now_epoch_ms(),
    }
}

#[cfg(target_os = "windows")]
fn probe_windows_cpu_name() -> String {
    #[cfg(target_arch = "x86_64")]
    {
        let max_ext = std::arch::x86_64::__cpuid(0x80000000).eax;
        if max_ext >= 0x80000004 {
            let mut bytes = Vec::with_capacity(48);
            for leaf in [0x80000002u32, 0x80000003u32, 0x80000004u32] {
                let res = std::arch::x86_64::__cpuid(leaf);
                bytes.extend_from_slice(&res.eax.to_le_bytes());
                bytes.extend_from_slice(&res.ebx.to_le_bytes());
                bytes.extend_from_slice(&res.ecx.to_le_bytes());
                bytes.extend_from_slice(&res.edx.to_le_bytes());
            }
            let raw = String::from_utf8_lossy(&bytes);
            let trimmed = raw.trim_matches(char::from(0)).trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "Windows CPU".to_string())
}

#[cfg(target_os = "windows")]
fn probe_windows_npus() -> Vec<NpuInfo> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    let run_pnputil = |args: &[&str]| -> Option<String> {
        let mut cmd = Command::new("pnputil");
        cmd.args(args).creation_flags(0x08000000);
        let out = cmd.output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    };

    if let Some(out) = run_pnputil(&["/enum-devices", "/class", "ComputeAccelerator", "/connected"]) {
        let parsed = parse_windows_npu_devices(&out);
        if !parsed.is_empty() {
            return parsed;
        }
    }
    if let Some(out) = run_pnputil(&["/enum-devices", "/connected"]) {
        return parse_windows_npu_devices(&out);
    }
    Vec::new()
}

#[cfg(target_os = "macos")]
fn probe_hardware_sync() -> HardwareProfile {
    use std::process::Command;

    let sysctl_str = |key: &str| -> Option<String> {
        let out = Command::new("sysctl").args(["-n", key]).output().ok()?;
        if !out.status.success() {
            return None;
        }
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    };

    let cpu_name = sysctl_str("machdep.cpu.brand_string").unwrap_or_else(|| "Apple Silicon".to_string());
    let total_ram_mb = sysctl_str("hw.memsize")
        .and_then(|v| v.parse::<u64>().ok())
        .map(|b| b / (1024 * 1024))
        .unwrap_or(8192);
    let physical_cores = sysctl_str("hw.physicalcpu")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(4);
    let logical_cores = sysctl_str("hw.logicalcpu")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(physical_cores);
    let avx2 = sysctl_str("hw.optional.avx2_0").as_deref() == Some("1");
    let avx512 = sysctl_str("hw.optional.avx512f").as_deref() == Some("1");

    let displays_raw = Command::new("system_profiler")
        .args(["SPDisplaysDataType", "-json"])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    let (gpus, npus) = parse_macos_displays_json(&displays_raw, total_ram_mb, std::env::consts::ARCH);

    HardwareProfile {
        os: OsKind::MacOs,
        arch: std::env::consts::ARCH.to_string(),
        cpu_name,
        physical_cores,
        logical_cores,
        total_ram_mb,
        available_ram_mb: total_ram_mb / 2,
        avx2,
        avx512,
        neon: cfg!(target_arch = "aarch64"),
        gpus,
        npus,
        ollama: OllamaInfo::default(),
        probed_at_epoch_ms: now_epoch_ms(),
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn probe_hardware_sync() -> HardwareProfile {
    fallback_profile()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_windows_intel_amd_qualcomm_npus_from_pnputil() {
        let sample = r#"
Microsoft PnP Utility

Instance ID:                PCI\VEN_8086&DEV_7D1D&SUBSYS_00000000\3&11583659&0&58
Device Description:         Intel(R) AI Boost
Class Name:                 ComputeAccelerator
Status:                     Started

Instance ID:                PCI\VEN_1022&DEV_1502&SUBSYS_00000000\4&123456&0&02
Device Description:         AMD IPU Device (Ryzen AI)
Class Name:                 ComputeAccelerator
Status:                     Started

Instance ID:                ACPI\QCOM0C0A\1
Device Description:         Qualcomm(R) Hexagon(TM) NPU
Class Name:                 ComputeAccelerator
Status:                     Started

Instance ID:                PCI\VEN_10DE&DEV_2684\1
Device Description:         NVIDIA GeForce RTX 4090
Class Name:                 Display
Status:                     Started
"#;
        let npus = parse_windows_npu_devices(sample);
        assert_eq!(npus.len(), 3);
        assert_eq!(npus[0].vendor, NpuVendor::Intel);
        assert_eq!(npus[0].backend_hint, "openvino_npu");
        assert!(!npus[0].ready_in_v1);
        assert_eq!(npus[1].vendor, NpuVendor::Amd);
        assert_eq!(npus[1].backend_hint, "ryzen_ai_npu");
        assert_eq!(npus[2].vendor, NpuVendor::Qualcomm);
        assert_eq!(npus[2].backend_hint, "onnx_qnn");
    }

    #[test]
    fn parses_macos_apple_silicon_displays_and_ane() {
        let sample = r#"{
            "SPDisplaysDataType": [
                {
                    "_name": "Apple M3 Pro",
                    "sppci_model": "Apple M3 Pro",
                    "spdisplays_vendor": "sppci_vendor_Apple",
                    "spdisplays_metal": "spdisplays_metal3"
                }
            ]
        }"#;
        let (gpus, npus) = parse_macos_displays_json(sample, 18432, "aarch64");
        assert_eq!(gpus.len(), 1);
        assert_eq!(gpus[0].vendor, GpuVendor::Apple);
        assert!(gpus[0].supports_metal);
        assert_eq!(gpus[0].shared_vram_mb, 18432);
        assert_eq!(npus.len(), 1);
        assert_eq!(npus[0].vendor, NpuVendor::Apple);
        assert_eq!(npus[0].backend_hint, "coreml_ane");
    }

    #[test]
    fn parses_cuda_version_and_ollama_tags() {
        assert_eq!(format_cuda_version(12040).as_deref(), Some("12.4"));
        assert_eq!(format_cuda_version(0), None);
        let tags = parse_ollama_tags(r#"{"models":[{"name":"translategemma:4b"},{"name":"hy-mt3:7b"}]}"#);
        assert_eq!(tags, vec!["translategemma:4b", "hy-mt3:7b"]);
    }
}
