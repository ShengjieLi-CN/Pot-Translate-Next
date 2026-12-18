use serde::{Deserialize, Serialize};

const RAW_CATALOG: &str = include_str!("../../local_ai/catalog.json");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HardwareTier {
    T0,
    T1,
    T2,
    T3,
    T4,
}

impl HardwareTier {
    pub fn label(&self) -> &'static str {
        match self {
            HardwareTier::T0 => "T0 · 轻量端侧 (1.8B 4-bit)",
            HardwareTier::T1 => "T1 · 入门加速 (4B 4-bit)",
            HardwareTier::T2 => "T2 · 主流推荐 (4B 4-bit / 8-bit)",
            HardwareTier::T3 => "T3 · 高性能 (7B 4-bit)",
            HardwareTier::T4 => "T4 · 旗舰性能 (7B 4-bit 满速)",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogModel {
    pub id: String,
    pub name: String,
    pub repo: String,
    pub params_b: f32,
    pub quant: String,
    pub tier_min: HardwareTier,
    pub tier_max: HardwareTier,
    pub vram_required_mb: u64,
    pub disk_size_mb: u64,
    pub languages_count: u32,
    pub highlights: String,
    pub license_notice: Option<String>,
    pub filename: String,
    pub sha256: Option<String>,
    pub modelscope_url: String,
    pub hf_mirror_url: String,
    pub prompt_profile: String,
    pub default_temperature: f32,
    pub default_top_p: f32,
    #[serde(default)]
    pub ollama_aliases: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeDescriptor {
    pub id: String,
    pub platform: String,
    pub arch: String,
    pub backend: String,
    pub display_name: String,
    pub bundled_rel_path: Option<String>,
    pub executable: String,
    pub version: String,
    pub min_cuda_major: Option<u32>,
    pub download_url: String,
    pub fallback_url: Option<String>,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NpuRoadmapEntry {
    pub id: String,
    pub vendor: String,
    pub display_name: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Catalog {
    pub version: String,
    pub models: Vec<CatalogModel>,
    pub runtimes: Vec<RuntimeDescriptor>,
    #[serde(default)]
    pub npu_roadmap: Vec<NpuRoadmapEntry>,
}

pub fn load_catalog() -> Catalog {
    serde_json::from_str(RAW_CATALOG).expect("embedded local_ai/catalog.json must be valid")
}

pub fn find_model(id: &str) -> Option<CatalogModel> {
    load_catalog().models.into_iter().find(|m| m.id == id)
}

pub fn find_runtime(id: &str) -> Option<RuntimeDescriptor> {
    load_catalog().runtimes.into_iter().find(|r| r.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_catalog_parses_and_enforces_7b_cap() {
        let catalog = load_catalog();
        assert!(!catalog.models.is_empty());
        assert!(!catalog.runtimes.is_empty());
        for model in &catalog.models {
            assert!(
                model.params_b <= 7.0,
                "model {} exceeds 7B cap: {}",
                model.id,
                model.params_b
            );
            assert!(model.modelscope_url.starts_with("https://"));
            assert!(model.hf_mirror_url.starts_with("https://"));
        }
        assert!(catalog
            .models
            .iter()
            .any(|m| m.id == "translategemma-4b-q4" && m.params_b == 4.0));
        assert!(catalog
            .models
            .iter()
            .any(|m| m.id == "hy-mt3-7b-q4" && m.quant == "Q4_K_M"));
    }
}
