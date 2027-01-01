# Revers 项目说明

[English](../../AGENTS.md) · [Русский](../ru/AGENTS.md)

Revers 是用于源码编辑和二进制分析的桌面工作台。[README](README.md)提供设置方法，
[贡献指南](CONTRIBUTING.md)介绍拉取请求流程，[文档索引](index.md)提供运行环境指南和各语言版本。

使用 `rust-toolchain.toml` 中固定的 Rust 工具链，并保留工作区的依赖锁文件。
遵循现有项目和包的边界。将修改限制在相关范围内，在英文原文及俄语和简体中文版本中记录用户可见的行为。
保留第三方许可证和署名文件。通过 [SECURITY.md](SECURITY.md) 中的流程报告漏洞。

向 `dev/main` 提交贡献的拉取请求。通过拉取请求将集成后的更改合入 `main`。
更改这两个分支时应等待 CI 通过。只有 `main` 上的工作区版本发生变化，并且该修订通过 CI，
才适用发布流程。详细流程见[贡献指南](CONTRIBUTING.md)。
