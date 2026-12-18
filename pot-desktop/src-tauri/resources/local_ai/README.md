# 本地 AI 内置推理运行时目录

本目录用于存放随安装包分发的轻量 `llama-server` 运行时：

- Windows Vulkan 通用 GPU 运行时：`win-vulkan/llama-server.exe`（构建 MSI 前运行 `.scripts/fetch-llama-runtime.ps1` 自动准备）
- macOS Apple Silicon Metal 运行时：`macos-metal/llama-server`（构建 macOS 应用前运行 `.scripts/fetch-llama-runtime.sh` 自动准备）

若未预先准备二进制文件，用户在首次使用时也可在应用内「本地 AI 翻译」配置页直接点击「下载安装推理引擎」按需获取。
