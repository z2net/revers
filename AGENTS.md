# Revers project instructions

Revers is a desktop workbench for source editing and binary analysis. Start with the [README](README.md)
for setup, [CONTRIBUTING](CONTRIBUTING.md) for pull requests, and the [documentation index](docs/README.md)
for runtime guides and translations.

Use the Rust toolchain pinned in `rust-toolchain.toml` and preserve the workspace dependency lockfile.
Use the existing project and crate boundaries. Keep changes focused and document user-visible behavior
in the English source and its Russian and Simplified Chinese editions. Preserve third-party license
and attribution files. Report vulnerabilities through [SECURITY.md](SECURITY.md).

Open contribution pull requests against `dev/main`. Promote integration to `main` through a pull request.
The workflow expects green CI for changes to either branch. The release workflow applies only to a workspace
version change on `main` after CI passes for that revision. Follow the [contribution guide](CONTRIBUTING.md)
for the repository workflow.

[Русский](docs/ru/AGENTS.md) · [简体中文](docs/zh/AGENTS.md)
