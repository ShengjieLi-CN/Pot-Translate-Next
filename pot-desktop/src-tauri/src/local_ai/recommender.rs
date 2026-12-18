use serde::{Deserialize, Serialize};

use super::catalog::{load_catalog, CatalogModel, HardwareTier};
use super::hardware_probe::{GpuAdapterInfo, GpuVendor, HardwareProfile, OsKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Cuda,
    Vulkan,
    Metal,
    Cpu,
    Ollama,
}

impl BackendKind {
    pub fn display_name(&self) -> &'static str {
        match self {
            BackendKind::Cuda => "NVIDIA CUDA GPU 加速（按需下载）",
            BackendKind::Vulkan => "内置 Vulkan 通用 GPU 加速",
            BackendKind::Metal => "内置 Apple Metal GPU 加速",
            BackendKind::Cpu => "CPU 推理（AVX2 / NEON 回退）",
            BackendKind::Ollama => "复用本机 Ollama 服务",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRecommendation {
    pub model: CatalogModel,
    pub fit_level: String, // "best" | "alternative" | "fallback"
    pub reason: String,
    pub matched_ollama_model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeploymentRecommendation {
    pub tier: HardwareTier,
    pub tier_label: String,
    pub memory_budget_mb: u64,
    pub primary_backend: BackendKind,
    pub fallback_backend: BackendKind,
    pub backend_reason: String,
    pub npu_summary: String,
    pub ollama_reusable_models: Vec<String>,
    pub primary_model_id: String,
    pub recommendations: Vec<ModelRecommendation>,
}

pub fn select_best_gpu(profile: &HardwareProfile) -> Option<&GpuAdapterInfo> {
    profile.gpus.iter().max_by_key(|g| {
        let discrete_bonus = if g.is_discrete { 100_000 } else { 0 };
        let cuda_bonus = if g.cuda_driver_version.is_some() { 10_000 } else { 0 };
        let metal_bonus = if g.supports_metal && g.vendor == GpuVendor::Apple { 50_000 } else { 0 };
        discrete_bonus + cuda_bonus + metal_bonus + g.dedicated_vram_mb + (g.shared_vram_mb / 4)
    })
}

pub fn compute_memory_budget_mb(profile: &HardwareProfile) -> u64 {
    if profile.os == OsKind::MacOs && profile.arch == "aarch64" {
        return (profile.total_ram_mb * 65) / 100;
    }
    if let Some(gpu) = select_best_gpu(profile) {
        if gpu.is_discrete && gpu.dedicated_vram_mb > 0 {
            return (gpu.dedicated_vram_mb * 80) / 100;
        }
        if gpu.shared_vram_mb > 0 && gpu.supports_vulkan {
            return gpu.shared_vram_mb.min(profile.total_ram_mb / 2) * 75 / 100;
        }
    }
    let ram_base = profile.available_ram_mb.max(profile.total_ram_mb / 2);
    (ram_base * 55) / 100
}

pub fn classify_tier(profile: &HardwareProfile, budget_mb: u64) -> HardwareTier {
    let has_capable_gpu = select_best_gpu(profile)
        .map(|g| g.is_discrete || (g.vendor == GpuVendor::Apple && g.supports_metal) || g.supports_vulkan)
        .unwrap_or(false);

    if !has_capable_gpu && budget_mb < 4096 {
        return HardwareTier::T0;
    }
    if budget_mb >= 13_000 {
        HardwareTier::T4
    } else if budget_mb >= 11_200 {
        HardwareTier::T3
    } else if budget_mb >= 6_000 {
        HardwareTier::T2
    } else if budget_mb >= 3_200 {
        HardwareTier::T1
    } else {
        HardwareTier::T0
    }
}

pub fn recommend_backend(profile: &HardwareProfile) -> (BackendKind, BackendKind, String) {
    if profile.os == OsKind::MacOs && profile.arch == "aarch64" {
        return (
            BackendKind::Metal,
            BackendKind::Cpu,
            "检测到 Apple Silicon 统一内存架构，已默认选用内置 Metal GPU 加速。".to_string(),
        );
    }

    if let Some(gpu) = select_best_gpu(profile) {
        if gpu.vendor == GpuVendor::Nvidia {
            if let Some(ref cuda_ver) = gpu.cuda_driver_version {
                let major = cuda_ver
                    .split('.')
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(0);
                if major >= 12 {
                    return (
                        BackendKind::Cuda,
                        BackendKind::Vulkan,
                        format!(
                            "检测到 {}（CUDA 驱动 {}），推荐下载 CUDA 加速引擎以获得最佳性能，并可随时回退内置 Vulkan。",
                            gpu.name, cuda_ver
                        ),
                    );
                }
            }
        }
        if gpu.supports_vulkan || (profile.os == OsKind::MacOs && gpu.supports_metal) {
            let kind = if profile.os == OsKind::MacOs {
                BackendKind::Metal
            } else {
                BackendKind::Vulkan
            };
            return (
                kind,
                BackendKind::Cpu,
                format!("检测到 {}，将直接使用内置 {} 通用 GPU 加速，开箱即用。", gpu.name, if kind == BackendKind::Metal { "Metal" } else { "Vulkan" }),
            );
        }
    }

    (
        BackendKind::Cpu,
        BackendKind::Cpu,
        "未检测到可用 GPU 加速设备，将自动使用 CPU 模式运行轻量 1.8B 翻译模型。".to_string(),
    )
}

fn match_ollama_model(model: &CatalogModel, ollama_models: &[String]) -> Option<String> {
    for installed in ollama_models {
        let lower = installed.to_ascii_lowercase();
        if model
            .ollama_aliases
            .iter()
            .any(|alias| lower == *alias || lower.starts_with(alias))
        {
            return Some(installed.clone());
        }
    }
    None
}

pub fn recommend(profile: &HardwareProfile) -> DeploymentRecommendation {
    let catalog = load_catalog();
    let budget_mb = compute_memory_budget_mb(profile);
    let tier = classify_tier(profile, budget_mb);
    let (primary_backend, fallback_backend, backend_reason) = recommend_backend(profile);

    let primary_id = match tier {
        HardwareTier::T0 => "hy-mt3-1.8b-q4",
        HardwareTier::T1 | HardwareTier::T2 => "translategemma-4b-q4",
        HardwareTier::T3 | HardwareTier::T4 => "hy-mt3-7b-q4",
    };

    let npu_summary = if profile.npus.is_empty() {
        "未检测到独立 NPU 设备；当前版本通过 GPU / CPU 执行本地推理。".to_string()
    } else {
        let names = profile
            .npus
            .iter()
            .map(|n| n.name.as_str())
            .collect::<Vec<_>>()
            .join("、");
        format!(
            "已识别 NPU：{}。V1 版本优先启用 GPU 加速（{}），后续 V2 将直接支持该 NPU 原生低功耗加速。",
            names,
            primary_backend.display_name()
        )
    };

    let mut ollama_reusable = Vec::new();
    let mut recommendations = Vec::new();

    for model in catalog.models {
        let matched = match_ollama_model(&model, &profile.ollama.models);
        if let Some(ref tag) = matched {
            if !ollama_reusable.contains(tag) {
                ollama_reusable.push(tag.clone());
            }
        }

        let fits_budget = model.vram_required_mb <= budget_mb.max(1600);
        let in_tier = tier >= model.tier_min && tier <= model.tier_max;

        let (fit_level, reason) = if model.id == primary_id {
            (
                "best".to_string(),
                format!("最匹配当前 {} 硬件预算（约 {} MB 可用）的主推翻译特化模型。", tier.label(), budget_mb),
            )
        } else if in_tier && fits_budget {
            (
                "alternative".to_string(),
                format!("适配当前档位的同级备选方案（{}）。", model.highlights),
            )
        } else if fits_budget {
            (
                "fallback".to_string(),
                "轻量兼容方案，占用更低显存以换取更快响应或更高并发。".to_string(),
            )
        } else {
            continue;
        };

        recommendations.push(ModelRecommendation {
            model,
            fit_level,
            reason,
            matched_ollama_model: matched,
        });
    }

    recommendations.sort_by_key(|r| match r.fit_level.as_str() {
        "best" => 0,
        "alternative" => 1,
        _ => 2,
    });

    DeploymentRecommendation {
        tier,
        tier_label: tier.label().to_string(),
        memory_budget_mb: budget_mb,
        primary_backend,
        fallback_backend,
        backend_reason,
        npu_summary,
        ollama_reusable_models: ollama_reusable,
        primary_model_id: primary_id.to_string(),
        recommendations,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_ai::hardware_probe::{NpuInfo, NpuVendor, OllamaInfo};

    fn base_profile(os: OsKind, arch: &str, total_ram_mb: u64) -> HardwareProfile {
        HardwareProfile {
            os,
            arch: arch.to_string(),
            cpu_name: "Test CPU".to_string(),
            physical_cores: 8,
            logical_cores: 16,
            total_ram_mb,
            available_ram_mb: total_ram_mb / 2,
            avx2: true,
            avx512: false,
            neon: arch == "aarch64",
            gpus: Vec::new(),
            npus: Vec::new(),
            ollama: OllamaInfo::default(),
            probed_at_epoch_ms: 0,
        }
    }

    #[test]
    fn cpu_only_8gb_gets_t0_and_1_8b() {
        let profile = base_profile(OsKind::Windows, "x86_64", 8192);
        let rec = recommend(&profile);
        assert_eq!(rec.tier, HardwareTier::T0);
        assert_eq!(rec.primary_backend, BackendKind::Cpu);
        assert_eq!(rec.primary_model_id, "hy-mt3-1.8b-q4");
    }

    #[test]
    fn rtx_4060_8gb_gets_t2_4b_and_cuda_with_vulkan_fallback() {
        let mut profile = base_profile(OsKind::Windows, "x86_64", 16384);
        profile.gpus.push(GpuAdapterInfo {
            name: "NVIDIA GeForce RTX 4060".to_string(),
            vendor: GpuVendor::Nvidia,
            vendor_id: 0x10DE,
            dedicated_vram_mb: 8192,
            shared_vram_mb: 8192,
            is_discrete: true,
            driver_version: None,
            supports_vulkan: true,
            supports_metal: false,
            cuda_driver_version: Some("12.4".to_string()),
        });
        let rec = recommend(&profile);
        assert_eq!(rec.tier, HardwareTier::T2);
        assert_eq!(rec.primary_backend, BackendKind::Cuda);
        assert_eq!(rec.fallback_backend, BackendKind::Vulkan);
        assert_eq!(rec.primary_model_id, "translategemma-4b-q4");
    }

    #[test]
    fn rtx_4080_16gb_gets_t4_7b_4bit() {
        let mut profile = base_profile(OsKind::Windows, "x86_64", 32768);
        profile.gpus.push(GpuAdapterInfo {
            name: "NVIDIA GeForce RTX 4080".to_string(),
            vendor: GpuVendor::Nvidia,
            vendor_id: 0x10DE,
            dedicated_vram_mb: 16384,
            shared_vram_mb: 16384,
            is_discrete: true,
            driver_version: None,
            supports_vulkan: true,
            supports_metal: false,
            cuda_driver_version: Some("12.6".to_string()),
        });
        let rec = recommend(&profile);
        assert_eq!(rec.tier, HardwareTier::T4);
        assert_eq!(rec.primary_model_id, "hy-mt3-7b-q4");
    }

    #[test]
    fn apple_silicon_16gb_gets_t2_metal_4b_and_ane_notice() {
        let mut profile = base_profile(OsKind::MacOs, "aarch64", 16384);
        profile.gpus.push(GpuAdapterInfo {
            name: "Apple M3".to_string(),
            vendor: GpuVendor::Apple,
            vendor_id: 0x106B,
            dedicated_vram_mb: 0,
            shared_vram_mb: 16384,
            is_discrete: false,
            driver_version: None,
            supports_vulkan: false,
            supports_metal: true,
            cuda_driver_version: None,
        });
        profile.npus.push(NpuInfo {
            name: "Apple Neural Engine (ANE)".to_string(),
            vendor: NpuVendor::Apple,
            driver_status: "已就绪".to_string(),
            backend_hint: "coreml_ane".to_string(),
            ready_in_v1: false,
        });
        let rec = recommend(&profile);
        assert_eq!(rec.tier, HardwareTier::T2);
        assert_eq!(rec.primary_backend, BackendKind::Metal);
        assert_eq!(rec.primary_model_id, "translategemma-4b-q4");
        assert!(rec.npu_summary.contains("Apple Neural Engine"));
    }

    #[test]
    fn ollama_reusable_model_is_detected() {
        let mut profile = base_profile(OsKind::MacOs, "aarch64", 24576);
        profile.gpus.push(GpuAdapterInfo {
            name: "Apple M4 Pro".to_string(),
            vendor: GpuVendor::Apple,
            vendor_id: 0x106B,
            dedicated_vram_mb: 0,
            shared_vram_mb: 24576,
            is_discrete: false,
            driver_version: None,
            supports_vulkan: false,
            supports_metal: true,
            cuda_driver_version: None,
        });
        profile.ollama = OllamaInfo {
            reachable: true,
            endpoint: "http://127.0.0.1:11434".to_string(),
            models: vec!["hy-mt3:7b".to_string()],
        };
        let rec = recommend(&profile);
        assert_eq!(rec.tier, HardwareTier::T4);
        assert_eq!(rec.ollama_reusable_models, vec!["hy-mt3:7b"]);
    }
}
