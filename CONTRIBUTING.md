# Contributing to Revers

[Русский](docs/ru/CONTRIBUTING.md) · [简体中文](docs/zh/CONTRIBUTING.md)

Choose **Bug report** in [GitHub Issues](https://github.com/z2net/revers/issues/new/choose) to report a defect.
Include the Revers revision, operating system, steps to reproduce, and what happened. Choose **Feature request**
to propose a change and describe your use case. Report vulnerabilities privately as described in [SECURITY.md](SECURITY.md).

## Pull requests

Start an ordinary contribution on a topic branch from `dev/main` in your fork and open a pull request to
`dev/main`. Maintainers with write access can use a topic branch in the repository. Open a promotion pull request
from `dev/main` to `main` to bring integrated changes to the default branch. In the normal contribution flow,
use pull requests for both bases and do not push directly or force-push to either base. The project requires
human review and evidence of passing CI before merging. CI covers pushes to `dev/main` and `main` and pull
requests targeting either branch. A changed workspace version is eligible for a GitHub Release only on
`main` after CI passes for that revision.

The [build instructions](README.md#build-and-run) are in the README. In your pull request, describe the issue,
the new behavior, and what you verified. Link an existing issue when applicable. Use a small example you can
share publicly and remove personal data and secrets from logs. For a keymap example, write a short JSONC file
with the relevant binding. The official Zed keymaps are available through import in the application. If your
change depends on an external tool, specify its version and the selected [execution environment](docs/environments.md).

Before submitting, make sure you can contribute the work under the [Revers license](LICENSE). If you add
separately licensed material, identify its source and preserve the applicable notices. You may use Revers with
Claude for your own projects. Do not submit Revers source code covered by the license to Claude for analysis,
edits, or training. See section 10 of the license for training and fine-tuning terms.
