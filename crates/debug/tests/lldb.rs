use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use revers_debug::{
    Breakpoint, Connection, Control, DumpFile, DumpId, Incoming, Launch, LiveComparison, LiveEvent, LiveFormat, LiveMatches,
    LiveOutput, LiveRange, LiveWork, Phase, Session,
};

fn fixture_launch(program_variable: &str) -> Result<Launch> {
    let adapter = std::env::var_os("REVERS_TEST_LLDB").context("Set REVERS_TEST_LLDB")?;
    let program = std::env::var_os(program_variable).with_context(|| format!("Set {program_variable}"))?;
    Launch {
        adapter: PathBuf::from(adapter), program: PathBuf::from(program),
        runtime: std::env::var_os("REVERS_DAP_RUNTIME").map(PathBuf::from),
        cwd: std::env::current_dir()?, args: Vec::new(),
    }.validate()
}

#[test]
#[ignore = "requires REVERS_TEST_LLDB and a locally built REVERS_TEST_PROGRAM"]
fn lldb_launches_owned_fixture_reads_a_frame_and_exits() -> Result<()> {
    let launch = fixture_launch("REVERS_TEST_PROGRAM")?;
    let mut connection = Connection::spawn(&launch)?;
    let incoming = connection.events();
    let source = dunce::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/debug_target.c"))?;
    let point = BTreeMap::from([(6, Breakpoint::default())]);
    let mut session = Session::new(launch, BTreeMap::from([(source.clone(), point)]));
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut last_stop = 0;
    let mut bound = false;
    let mut requested_registers = false;
    let mut register_group = None;
    let mut requested_memory = false;
    loop {
        for request in session.take_outgoing() {
            connection.send(request)?;
        }
        match incoming.try_recv() {
            Ok(Incoming::Message(message)) => session.ingest(message)?,
            Ok(Incoming::Broken(error)) => bail!("{error}: {:?} {}", connection.exit_status(), connection.stderr()),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        if let Phase::Lost(error) = &session.phase {
            bail!("{error}: {}", connection.stderr());
        }
        if let Some(stop) = session.active_stop().filter(|stop| stop.id > last_stop)
            && let Some(data) = stop.active_data().filter(|data| !data.scopes.is_empty())
        {
            let frame = stop.active_frame().unwrap();
            let at_fixture = frame.source.as_ref().and_then(|source| source.path.as_ref())
                .is_some_and(|path| dunce::canonicalize(path).ok().as_ref() == Some(&source));
            if at_fixture {
                let registers = data.scopes.iter().find(|scope| scope.name.contains("Register"))
                    .context("Adapter did not provide registers")?.variables_reference;
                let group = data.values.get(&registers).and_then(|groups| {
                    groups.iter().find(|group| group.variables_reference > 0).map(|group| group.variables_reference)
                });
                if !requested_registers {
                    session.read_scope(registers);
                    requested_registers = true;
                    continue;
                }
                if let Some(group) = group && register_group.is_none() {
                    session.read_scope(group);
                    register_group = Some(group);
                    continue;
                }
                if register_group.is_none_or(|group| data.values.get(&group).is_none_or(Vec::is_empty)) {
                    continue;
                }
                if session.capabilities.supports_read_memory_request && data.memory.is_none() {
                    if !requested_memory {
                        session.read_memory(8)?;
                        requested_memory = true;
                    }
                    continue;
                }
                if session.capabilities.supports_read_memory_request {
                    let memory = data.memory.as_ref().unwrap();
                    assert_eq!(memory.data.len(), 8);
                    assert_eq!(memory.unreadable, 0);
                    assert_eq!(memory.unreported, 0);
                }
                let binding = session.binding()?;
                assert!(binding.va > 0);
                assert_eq!(binding.digest.len(), 64);
                bound = true;
                eprintln!("{}:{} → VA {:#x} · registers and runtime address verified", source.display(), frame.line, binding.va);
            } else {
                assert!(session.binding().is_err());
                eprintln!("Entry stopped outside the fixture in {}", frame.name);
            }
            last_stop = stop.id;
            session.control(Control::Continue);
        }
        if session.phase == Phase::Terminated(Some(0)) {
            assert!(bound, "the fixture breakpoint did not produce a verified address");
            eprintln!("supportsReadMemoryRequest = {}", session.capabilities.supports_read_memory_request);
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("Timed out in {:?}: {} {}", session.phase, session.notice, connection.stderr());
        }
    }
}

#[test]
#[ignore = "requires REVERS_TEST_LLDB and the locally built REVERS_TEST_DUMP_PROGRAM"]
fn lldb_saves_the_selected_bytes_from_its_own_stopped_fixture() -> Result<()> {
    let launch = fixture_launch("REVERS_TEST_DUMP_PROGRAM")?;
    let connection = Connection::spawn(&launch)?;
    let incoming = connection.events();
    let source = dunce::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dump_target.c"))?;
    let points = BTreeMap::from([(source.clone(), BTreeMap::from([(4, Breakpoint::default())]))]);
    let mut session = Session::new(launch, points);
    let dir = tempfile::tempdir()?;
    let destination = dir.path().join("memory.bin");
    let deadline = Instant::now() + Duration::from_secs(30);
    let expected = [0x14, 0x00, 0x72, 0xff, 0x31];
    let mut writing: Option<(DumpId, DumpFile)> = None;
    let mut saved = false;
    while Instant::now() < deadline {
        for request in session.take_outgoing() {
            connection.send(request)?;
        }
        match incoming.try_recv() {
            Ok(Incoming::Message(message)) => session.ingest(message)?,
            Ok(Incoming::Broken(error)) => bail!("{error}: {}", connection.stderr()),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
        if let Phase::Lost(error) = &session.phase {
            bail!("{error}: {}", connection.stderr());
        }
        if session.phase == Phase::Terminated(Some(0)) {
            assert!(saved, "the fixture exited without its dump");
            return Ok(());
        }
        let Some(stop) = session.active_stop() else { continue };
        let Some(frame) = stop.active_frame() else { continue };
        let fixture_frame = frame.source.as_ref().and_then(|item| item.path.as_ref())
            .is_some_and(|path| dunce::canonicalize(path).ok().as_ref() == Some(&source));
        if !fixture_frame {
            session.control(Control::Continue);
            continue;
        }
        if let Some((id, file)) = writing.as_mut() {
            let Some(chunk) = session.take_dump_chunk(*id)? else { continue };
            file.write(chunk)?;
            let (id, file) = writing.take().unwrap();
            let progress = session.dump_chunk_written(id)?;
            let (progress, path) = session.publish_memory_dump(id, file.prepare(progress.length)?)?;
            assert_eq!(progress.offset, 1);
            assert_eq!(std::fs::read(path)?, expected);
            eprintln!("Saved {} verified bytes at {:#x}", progress.length, progress.address);
            saved = true;
            session.control(Control::Continue);
        } else if !saved {
            let Some(variable) = stop.active_data().and_then(|data| data.values.values().flatten()
                .find(|var| var.name == "bytes")) else { continue };
            let pointer = variable.value.split_whitespace().next().and_then(|value| value.strip_prefix("0x"))
                .with_context(|| format!("Expected the fixture pointer, got {}", variable.value))?;
            let reference = u64::from_str_radix(pointer, 16)?;
            let id = session.begin_memory_dump(reference, 1, expected.len() as u64)?;
            writing = Some((id, DumpFile::create(id, destination.clone())?));
            session.request_dump_chunk(id)?;
        }
    }
    bail!("Timed out in {:?}: {} {}", session.phase, session.notice, connection.stderr());
}

#[test]
#[ignore = "requires REVERS_TEST_LLDB and the locally built REVERS_TEST_LIVE_PROGRAM"]
fn lldb_live_memory_compares_all_modes_at_a_later_stop() -> Result<()> {
    let launch = fixture_launch("REVERS_TEST_LIVE_PROGRAM")?;
    let connection = Connection::spawn(&launch)?;
    let source = dunce::canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/live_memory_target.c"))?;
    let points = BTreeMap::from([(source.clone(), BTreeMap::from([(4, Breakpoint::default()), (6, Breakpoint::default())]))]);
    let mut session = Session::new(launch, points);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut baseline: Option<Arc<LiveMatches>> = None;
    let mut verified = false;
    while Instant::now() < deadline {
        service_live_session(&mut session, &connection)?;
        if session.phase == Phase::Terminated(Some(0)) {
            assert!(verified, "the live memory fixture exited before all refinements were verified");
            return Ok(());
        }
        let Some(stop) = session.active_stop() else { continue };
        let Some(frame) = stop.active_frame() else { continue };
        let fixture_frame = frame.source.as_ref().and_then(|item| item.path.as_ref())
            .is_some_and(|path| dunce::canonicalize(path).ok().as_ref() == Some(&source));
        if !fixture_frame {
            session.control(Control::Continue);
            continue;
        }
        if frame.line == 4 && baseline.is_none() {
            let Some(variable) = stop.active_data().and_then(|data| data.values.values().flatten()
                .find(|var| var.name == "values")) else { continue };
            let digits = variable.value.split_whitespace().next().and_then(|value| value.strip_prefix("0x"))
                .with_context(|| format!("Expected the counter address, got {}", variable.value))?;
            let address = u64::from_str_radix(digits, 16)?;
            let range = LiveRange::new(address, 8)?;
            let found = work_live(&mut session, &connection, range, LiveWork::Find {
                range, probe: 16, pattern: LiveFormat::U32.parse("42")?,
            })?;
            let results = found.page(0, 2)?;
            assert_eq!(found.progress.matches, 2);
            assert_eq!((results[0].address, results[1].address), (address, address + 4));
            baseline = Some(found);
            session.control(Control::Continue);
        } else if frame.line == 6 && !verified {
            let previous = baseline.as_ref().context("The baseline was never captured")?;
            let address = previous.range.start();
            for (comparison, expected_address, expected_value) in [
                (LiveComparison::Changed, address, 43u32),
                (LiveComparison::Unchanged, address + 4, 42u32),
                (LiveComparison::Equal(LiveFormat::U32.parse("43")?), address, 43u32),
            ] {
                let result = work_live(&mut session, &connection, previous.range, LiveWork::Refine {
                    previous: previous.clone(), probe: 16, comparison,
                })?;
                assert_eq!(result.progress.matches, 1);
                assert_eq!(result.progress.unavailable, 0);
                let row = result.page(0, 1)?.pop().context("No refined candidate")?;
                assert_eq!(row.address, expected_address);
                assert_eq!(row.previous.unwrap(), 42u32.to_le_bytes());
                assert_eq!(row.current, expected_value.to_le_bytes());
            }
            verified = true;
            session.control(Control::Continue);
        }
    }
    bail!("Timed out in {:?}: {} {}", session.phase, session.notice, connection.stderr());
}

fn service_live_session(session: &mut Session, connection: &Connection) -> Result<()> {
    for request in session.take_outgoing() {
        connection.send(request)?;
    }
    match connection.events().try_recv() {
        Ok(Incoming::Message(message)) => session.ingest(message)?,
        Ok(Incoming::Broken(error)) => bail!("{error}: {}", connection.stderr()),
        Err(_) => std::thread::sleep(Duration::from_millis(5)),
    }
    if let Phase::Lost(error) = &session.phase {
        bail!("{error}: {}", connection.stderr());
    }
    Ok(())
}

fn work_live(session: &mut Session, connection: &Connection, range: LiveRange, work: LiveWork) -> Result<Arc<LiveMatches>> {
    let (id, stop) = session.start_live_memory(range)?;
    let (run, events) = work.worker(stop, Arc::new(AtomicBool::new(false)));
    let _worker = std::thread::spawn(run);
    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(LiveEvent::Read(range, reply)) => session.request_live_memory(id, range, reply)?,
            Ok(LiveEvent::Finished(result)) => {
                session.finish_live_memory(id)?;
                let LiveOutput::Matches(results) = result? else { bail!("Expected memory search results") };
                return Ok(results);
            }
            Ok(LiveEvent::Progress(_)) | Err(_) => {}
        }
        service_live_session(session, connection)?;
    }
    session.cancel_live_memory(id);
    bail!("Timed out reading live memory from the fixture")
}
