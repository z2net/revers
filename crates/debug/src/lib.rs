mod binding;
mod dump;
mod live;
mod live_results;
mod live_search;
mod live_worker;
mod session;
mod transport;

use std::path::PathBuf;

use anyhow::{Context, Result, ensure};

pub use binding::Binding;
pub use dump::{DumpFile, PreparedDump};
pub use live::{LiveBlock, LiveRange, LIVE_BLOCK_BYTES, LIVE_ROW_BYTES};
pub use live_results::{LiveMatch, LiveMatches, LiveValuePage};
pub use live_search::{LiveComparison, LiveFormat, LivePattern, LiveProgress, find_live, refine_live};
pub use live_worker::{LiveEvent, LiveOutput, LiveWork};
pub use session::{Breakpoint, Capabilities, Control, DumpChunk, DumpId, DumpProgress, Frame, Memory, Phase, Session, Source, Stop};
pub use session::{LiveReadId, LiveStop};
pub use transport::{Connection, Incoming};

#[derive(Clone, Debug)]
pub struct Launch {
    pub adapter: PathBuf,
    pub runtime: Option<PathBuf>,
    pub program: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<String>,
}

impl Launch {
    pub fn validate(mut self) -> Result<Self> {
        for (name, path) in [("adapter", &mut self.adapter), ("program", &mut self.program), ("working directory", &mut self.cwd)] {
            ensure!(path.is_absolute(), "The {name} path must be absolute");
            *path = dunce::canonicalize(&*path).with_context(|| format!("Cannot open {name}: {}", path.display()))?;
            ensure!(path.to_str().is_some(), "The {name} path must be UTF-8");
        }
        ensure!(self.adapter.is_file(), "The debug adapter must be a file");
        ensure!(self.program.is_file(), "The program must be a file");
        ensure!(self.cwd.is_dir(), "The working directory must be a directory");
        if let Some(runtime) = &mut self.runtime {
            ensure!(runtime.is_absolute(), "The adapter runtime path must be absolute");
            *runtime = dunce::canonicalize(&*runtime).context("Cannot open the adapter runtime directory")?;
            ensure!(runtime.is_dir(), "The adapter runtime must be a directory");
        }
        ensure!(!self.args.iter().any(|arg| arg.contains('\0')), "Program arguments cannot contain NUL");
        Ok(self)
    }
}
