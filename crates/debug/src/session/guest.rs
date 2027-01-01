use super::*;

impl Session {
    pub fn from_guest(paths: DebugPaths, breakpoints: BTreeMap<PathBuf, BTreeMap<u32, Breakpoint>>) -> Self {
        let launch = paths.launch();
        let image = (|| {
            let original = paths.guest_to_host(&launch.program).context("The staged program has no approved path")?;
            let bytes = std::fs::read(paths.binary_snapshot()).context("Cannot open the staged program")?;
            Image::from_bytes(dunce::simplified(&original.original).to_path_buf(), &bytes)
        })();
        let launch = DapLaunch { program: launch.program.clone(), cwd: launch.cwd.clone(), args: launch.args.clone() };
        Self::start(launch, image, Some(paths), breakpoints)
    }

    pub fn permits_source(&self, path: &std::path::Path) -> bool {
        let Some(paths) = &self.guest_paths else { return true };
        let Some(source) = paths.host_to_guest(path).and_then(|guest| paths.guest_to_host(guest)) else {
            return false;
        };
        let approved = dunce::simplified(&source.original);
        path == approved && dunce::canonicalize(path).is_ok_and(|current| current == approved)
    }
}

pub(super) fn map_stack_sources(paths: &DebugPaths, body: &mut Value) {
    let Some(frames) = body.get_mut("stackFrames").and_then(Value::as_array_mut) else { return };
    for source in frames.iter_mut().filter_map(|frame| frame.get_mut("source").and_then(Value::as_object_mut)) {
        let approved = source.get("sourceReference").is_none_or(|reference| reference.as_i64() == Some(0))
            .then(|| source.get("path").and_then(Value::as_str).and_then(|path| paths.guest_to_host(path)))
            .flatten();
        if let Some(path) = approved.and_then(|source| dunce::simplified(&source.original).to_str()) {
            source.insert("path".into(), Value::String(path.to_owned()));
        } else {
            source.remove("path");
        }
    }
}

pub(super) fn source_map(paths: &DebugPaths) -> Vec<[String; 2]> {
    let mut pairs = Vec::new();
    for (guest, source) in paths.sources() {
        if source.snapshot == paths.binary_snapshot() || !safe_source_map_path(guest) {
            continue;
        }
        let ordinary = dunce::simplified(&source.original);
        for original in [ordinary, source.original.as_path()] {
            if let Some(original) = original.to_str().filter(|path| safe_source_map_path(path)) {
                pairs.push([original.replace('\\', "\\\\"), guest.replace('\\', "\\\\")]);
            }
            if ordinary == source.original {
                break;
            }
        }
    }
    // LLDB scans prefixes in order. A longer selected filename must precede its shorter prefix.
    pairs.sort_unstable_by(|a, b| b[0].len().cmp(&a[0].len()).then_with(|| a.cmp(b)));
    pairs.dedup();
    pairs
}

fn safe_source_map_path(path: &str) -> bool {
    // LLVM 22.1.8 inserts these values inside its own double quotes in a settings command.
    !path.chars().any(|ch| ch.is_control() || matches!(ch, '"' | '`'))
}
