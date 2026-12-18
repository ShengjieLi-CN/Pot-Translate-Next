# Pot Translate Next 3.4.4 简体中文版

移除 3.4.3 中引入的本地 AI 翻译功能，完整保留浏览器插件本地 HTTP 桥接接口（Chrome / Edge / Safari 扩展与服务设置实时联动）。

- 移除内置「本地 AI 翻译」服务、硬件检测与本地模型管理相关模块。
- 完整保留本地回环 HTTP 桥接 API（默认 `http://127.0.0.1:60828`）与所有已有翻译、截图、划词、同传及离线 LibreTranslate / RapidOCR 功能。
- 仅维护和发布 Windows x64 简体中文版。

## 安装与验证

- 从本页下载 `Pot.Translate.Next_3.4.4_x64_zh-CN.msi`，可直接升级现有安装；个人服务和配置保留在本地。
- 前端 95 项 Node 单元测试、Rust 单元测试与生产构建通过。
- MSI 产品版本、简体中文语言、x64 架构、固定升级标识和内置程序哈希均通过校验。
- `SHA256SUMS-3.4.4.txt` 和 `verification-3.4.4.json` 随安装包提供。
