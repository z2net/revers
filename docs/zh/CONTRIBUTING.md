# 参与贡献 Revers

[English](../../CONTRIBUTING.md) · [Русский](../ru/CONTRIBUTING.md)

请在 [GitHub Issues](https://github.com/z2net/revers/issues/new/choose) 中选择 **Bug report** 报告缺陷。
请提供 Revers 修订版本、操作系统、复现步骤和实际结果。选择 **Feature request** 提出新功能并说明使用场景。
漏洞请按 [SECURITY.md](SECURITY.md) 的说明私下报告。

## 拉取请求

一般贡献请在你的 fork 中从 `dev/main` 创建主题分支，并向 `dev/main` 打开拉取请求。有写权限的维护者也可以在本仓库
创建主题分支。要将集成的更改合入默认分支，请从 `dev/main` 向 `main` 打开拉取请求。正常贡献流程下，这两个目标分支
都通过拉取请求更新，请勿直接推送或强制推送。合并前，项目要求人工审阅并确认 CI 已通过。CI 覆盖推送到 `dev/main`
和 `main` 的更改以及以任一分支为目标的拉取请求。只有 `main` 上的工作区版本发生变化且该修订通过 CI，
才符合创建 GitHub Release 的条件。

[构建说明](README.md#构建与运行)位于 README 中。请在拉取请求里说明问题、更改后的行为以及已验证的内容。
若有对应的 issue，请添加链接。使用可公开共享的最小示例，并去除日志中的个人数据和秘密信息。
快捷键导入示例应使用只包含相关绑定的简短 JSONC。应用内可以导入 Zed 官方键位映射。
如果更改依赖外部工具，请注明版本以及选择的[运行环境](environments.md)。

提交前，请确认你有权按 [Revers 许可证](../../LICENSE)贡献内容。若加入单独许可的材料，请注明来源并保留适用的声明。
你可以在自己的项目中将 Revers 与 Claude 一起使用。请勿将许可证涵盖的 Revers 源码提交给 Claude 进行分析、修改或训练。
训练和微调条款见许可证第 10 节。
