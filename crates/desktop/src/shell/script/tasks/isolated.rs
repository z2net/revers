use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use revers_environments::{BackendKind, GuestKind, LaunchKind, LaunchRequest, Profile, Target};

use super::catalog::Definition;
use super::resolve::working_dir;

pub(super) struct IsolatedTask {
    pub profile: Arc<Profile>,
    pub bash: String,
    pub target: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<String>,
}

impl IsolatedTask {
    pub(super) fn resolve(root: &Path, task: &Definition, profile: Arc<Profile>) -> Result<Self> {
        let summary = profile.summary();
        ensure!(summary.backend == BackendKind::Docker && summary.guest == GuestKind::Linux,
            "{} does not support project tasks with GNU Bash", summary.name);
        let bash = summary.docker.as_ref().and_then(|docker| docker.guest_bash.as_ref())
            .filter(|path| path.starts_with('/')).context("This Docker profile has no configured guest Bash")?.clone();
        ensure!(task.env.is_empty(), "Isolated project tasks cannot send environment overrides to the guest");
        ensure!(task.args.iter().chain(task.cwd.iter())
            .all(|text| !text.contains("$ZED_") && !text.contains("${ZED_") && !text.contains('\0')),
            "Isolated project tasks require literal arguments and working directory");
        let command = task.command.strip_prefix("./").context("Use a single relative .sh or .bash path for an isolated task")?;
        ensure!(command.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/._-".contains(&byte)),
            "Isolated project tasks require a literal script path without shell syntax");
        let script = Path::new(command);
        ensure!(script.components().all(|part| matches!(part, Component::Normal(_)))
            && script.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| matches!(ext, "sh" | "bash")),
            "Use a single relative .sh or .bash path for an isolated task");
        let cwd = working_dir(root, task.cwd.as_deref())?.strip_prefix(root)?.to_owned();
        let target = cwd.join(script);
        Ok(Self { profile, bash, target, cwd, args: task.args.clone() })
    }

    pub(super) fn request(&self, root: PathBuf, mut files: Vec<PathBuf>) -> LaunchRequest {
        files.push(self.target.clone());
        LaunchRequest { kind: LaunchKind::Run, gui: false, root, files,
            target: Target::BashScript { path: self.target.clone() }, cwd: self.cwd.clone(), args: self.args.clone() }
    }

    pub(super) fn same_launch(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.profile, &other.profile) && self.bash == other.bash && self.target == other.target
            && self.cwd == other.cwd && self.args == other.args
    }
}
