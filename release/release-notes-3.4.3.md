# Pot Translate Next 3.4.3 简体中文版

本版本新增**本地 AI 翻译**（自动硬件体检、翻译特化模型推荐与 GPU 加速）以及**浏览器插件本地 HTTP 桥接接口**。

## 新增：本地 AI 翻译

- **自动硬件体检与分级推荐**：自动探测 CPU、内存、GPU（NVIDIA CUDA / AMD 与 Intel Vulkan / Apple Silicon Metal）、NPU（Intel AI Boost、AMD Ryzen AI、Qualcomm Hexagon、Apple ANE）及本机 Ollama 环境，按可用显存/内存预算给出 T0–T4 硬件档位与最优部署建议。
- **翻译特化小模型目录（上限 ≤ 7B）**：内置 Hugging Face 最新开源翻译特化模型（`tencent/Hy-MT3-1.8B`、`HY-MT1.5-1.8B`、`google/translategemma-4b-it`、`tencent/Hy-MT3-7B`、`ByteDance-Seed/Seed-X-PPO-7B`），并按模型自动匹配专属翻译提示词模板。
- **国内镜像下载与本地管理**：默认优先 ModelScope 魔搭镜像（自动回退 HF-Mirror），支持 `Range` 断点续传、GGUF 文件头与 SHA-256 校验、自定义模型存储目录与手动导入本地 `.gguf` 文件。
- **按需懒加载与显存释放**：支持流式输出、空闲自动卸载（默认 5 分钟，可配置或手动释放显存）、GPU 初始化失败自动回退 CPU，以及应用退出自动清理推理进程；支持复用本机已有 Ollama 模型。
- **V2 NPU 路线预留**：V1 完整识别各平台 NPU 型号并在体检报告中展示，执行阶段自动使用 GPU/CPU 加速，后端已预留 `InferenceBackend` 抽象层供后续接入 OpenVINO / ONNX Runtime QNN / CoreML 原生 NPU 加速。

## 新增：浏览器插件本地 HTTP 桥接接口

- 新增本地回环 API（默认 `http://127.0.0.1:60828`），支持 Chrome、Edge、Safari 等浏览器扩展与本地 Pot-Translate-Next 服务设置实时联动：
  - `GET /api/v1/health`、`GET /api/v1/services`、`POST /api/v1/detect`、`POST /api/v1/translate`、`POST /api/v1/open-config`。
- 严格校验请求 `Origin`，仅放行浏览器扩展与本机回环地址，防止外部网页滥用本地接口。

## 安装与验证

- 从本页下载 `Pot.Translate.Next_3.4.3_x64_zh-CN.msi`，可直接升级现有安装；个人服务和配置保留在本地。
- 前端 99 项 Node 单元测试、Rust 38 项单元测试（3 项硬件/外部环境测试跳过）与生产构建通过。
- MSI 产品版本、简体中文语言、x64 架构、固定升级标识和内置程序哈希均通过校验。
- `SHA256SUMS-3.4.3.txt` 和 `verification-3.4.3.json` 随安装包提供。

仅提供 Windows x64 简体中文 MSI。翻译文字由用户所选服务处理，发布文件不包含个人配置或凭据。
