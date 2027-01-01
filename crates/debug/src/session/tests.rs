use super::*;

fn launch() -> Launch {
    let exe = std::env::current_exe().unwrap();
    Launch { adapter: exe.clone(), runtime: None, program: exe.clone(), cwd: exe.parent().unwrap().into(), args: Vec::new() }
}

fn reply(session: &mut Session, sent: &Value, body: Value) -> Result<()> {
    session.ingest(json!({
        "type":"response","command":sent["command"],"request_seq":sent["seq"],"success":true,"body":body
    }))
}

fn event(session: &mut Session, name: &str, body: Value) -> Result<()> {
    session.ingest(json!({"type":"event","event":name,"body":body}))
}

fn command(session: &mut Session, name: &str) -> Value {
    session.take_outgoing().into_iter().find(|msg| msg["command"] == name).unwrap_or_else(|| panic!("{name} missing"))
}

fn stopped_session() -> Result<Session> {
    let mut session = Session::new(launch(), BTreeMap::new());
    let initialize = command(&mut session, "initialize");
    reply(&mut session, &initialize, json!({"supportsReadMemoryRequest":true}))?;
    let launch = command(&mut session, "launch");
    event(&mut session, "initialized", json!({}))?;
    reply(&mut session, &launch, json!({}))?;
    event(&mut session, "stopped", json!({"threadId":1,"reason":"entry","allThreadsStopped":true}))?;
    let threads = command(&mut session, "threads");
    reply(&mut session, &threads, json!({"threads":[{"id":1,"name":"main"}]}))?;
    let stack = command(&mut session, "stackTrace");
    reply(&mut session, &stack, json!({"stackFrames":[{
        "id":1,"name":"main","line":0,"instructionPointerReference":"0x1000"
    }]}))?;
    let scopes = command(&mut session, "scopes");
    reply(&mut session, &scopes, json!({"scopes":[]}))?;
    Ok(session)
}

#[test]
fn closing_transitions_ignore_late_control_and_stopped_events() -> Result<()> {
    for ending in [Phase::Exited(23), Phase::Terminated(None), Phase::Disconnecting] {
        let mut session = stopped_session()?;
        session.control(Control::Continue);
        let continue_ = command(&mut session, "continue");
        let disconnect = match ending {
            Phase::Exited(code) => { event(&mut session, "exited", json!({"exitCode":code}))?; None }
            Phase::Terminated(_) => { event(&mut session, "terminated", json!({}))?; None }
            Phase::Disconnecting => { session.disconnect(); Some(command(&mut session, "disconnect")) }
            _ => unreachable!(),
        };
        reply(&mut session, &continue_, json!({}))?;
        event(&mut session, "continued", json!({"threadId":1}))?;
        event(&mut session, "stopped", json!({"threadId":1,"reason":"step"}))?;
        assert_eq!(session.phase, ending);
        assert_eq!(session.stops.len(), 1);
        assert!(session.take_outgoing().is_empty());
        if let Some(disconnect) = disconnect {
            event(&mut session, "exited", json!({"exitCode":23}))?;
            event(&mut session, "terminated", json!({}))?;
            assert_eq!(session.phase, Phase::Disconnecting);
            reply(&mut session, &disconnect, json!({}))?;
            assert_eq!(session.phase, Phase::Disconnected);
            assert!(session.notice.contains("23"));
        } else if ending == Phase::Exited(23) {
            event(&mut session, "terminated", json!({}))?;
            assert_eq!(session.phase, Phase::Terminated(Some(23)));
        }
    }
    Ok(())
}

#[test]
fn a_short_memory_read_keeps_missing_bytes_out_of_the_payload() -> Result<()> {
    let mut session = stopped_session()?;
    session.read_memory(8)?;
    let request = command(&mut session, "readMemory");
    reply(&mut session, &request, json!({"address":"0x1000","data":"kMM="}))?;
    let memory = session.active_stop().unwrap().active_data().unwrap().memory.as_ref().unwrap();
    assert_eq!(memory.data, [0x90, 0xc3]);
    assert_eq!(memory.unreadable, 0);
    assert_eq!(memory.unreported, 6);

    session.read_memory(8)?;
    let request = command(&mut session, "readMemory");
    reply(&mut session, &request, json!({"address":"0x1001","data":"ww==","unreadableBytes":4}))?;
    let memory = session.active_stop().unwrap().active_data().unwrap().memory.as_ref().unwrap();
    assert_eq!(memory.address, "0x1001");
    assert_eq!(memory.data, [0xc3]);
    assert_eq!(memory.unreadable, 4);
    assert_eq!(memory.unreported, 3);
    Ok(())
}

#[test]
fn memory_dump_rejects_bad_ranges_and_unavailable_stops() -> Result<()> {
    let mut session = stopped_session()?;
    for (reference, offset, length) in [
        (0, 0, 0), (0, -1, 1), (u64::MAX, 1, 1), (u64::MAX, 0, 2), (0, 9_007_199_254_740_992, 1),
        (0, 9_007_199_254_740_991, (MAX_FRAME_BYTES / 2 + 1) as u64),
    ] {
        assert!(session.begin_memory_dump(reference, offset, length).is_err());
    }
    session.capabilities.supports_read_memory_request = false;
    assert!(session.begin_memory_dump(0x1000, 0, 1).is_err());
    session.capabilities.supports_read_memory_request = true;
    event(&mut session, "continued", json!({"threadId":2,"allThreadsContinued":false}))?;
    assert_eq!(session.phase, Phase::Stopped);
    assert!(session.begin_memory_dump(0x1000, 0, 1).is_err());
    event(&mut session, "continued", json!({"threadId":1}))?;
    assert_eq!(session.phase, Phase::Running);
    assert!(session.begin_memory_dump(0x1000, 0, 1).is_err());
    assert!(session.take_outgoing().is_empty());
    Ok(())
}

#[test]
fn memory_dump_checks_offsets_and_writes_two_blocks_sequentially() -> Result<()> {
    let mut session = stopped_session()?;
    let directory = tempfile::tempdir()?;
    let destination = directory.path().join("dump.bin");
    let size = MAX_FRAME_BYTES / 2;
    let length = size as u64 + 2;
    let id = session.begin_memory_dump(0x1000, -2, length)?;
    assert!(session.take_outgoing().is_empty());
    let mut file = crate::DumpFile::create(id, destination.clone())?;
    session.request_dump_chunk(id)?;
    assert!(session.request_dump_chunk(id).is_err());
    let first = command(&mut session, "readMemory");
    assert_eq!(first["arguments"], json!({"memoryReference":"0x1000","offset":-2,"count":size}));
    let first_bytes = vec![0x4d; size];
    let encoded = base64::engine::general_purpose::STANDARD.encode(&first_bytes);
    reply(&mut session, &first, json!({"address":"4094","data":encoded}))?;
    assert_eq!(session.memory_dump_progress(id)?.written, 0);
    file.write(session.take_dump_chunk(id)?.unwrap())?;
    assert!(session.request_dump_chunk(id).is_err());
    assert_eq!(session.dump_chunk_written(id)?.written, size as u64);

    session.request_dump_chunk(id)?;
    let second = command(&mut session, "readMemory");
    assert_eq!(second["arguments"], json!({"memoryReference":"0x1000","offset":size - 2,"count":2}));
    let address = format!("{:#x}", 0xffe + size);
    reply(&mut session, &second, json!({"address":address,"data":"AP8=","unreadableBytes":0}))?;
    file.write(session.take_dump_chunk(id)?.unwrap())?;
    assert_eq!(session.dump_chunk_written(id)?.written, length);
    assert!(!destination.exists());
    let (progress, path) = session.publish_memory_dump(id, file.prepare(length)?)?;
    assert_eq!(progress.address, 0xffe);
    assert_eq!(progress.offset, -2);
    let actual = std::fs::read(path)?;
    assert_eq!(actual[..size], first_bytes);
    assert_eq!(actual[size..], [0, 0xff]);
    Ok(())
}

#[test]
fn malformed_dump_data_stops_that_dump_without_breaking_memory_preview() -> Result<()> {
    let mut session = stopped_session()?;
    for body in [
        json!({"address":"0x1001","data":"AAE="}),
        json!({"address":"0x1000","data":"AA=="}),
        json!({"address":"0x1000","data":"AAEC"}),
        json!({"address":"0x1000","data":"AA==","unreadableBytes":1}),
        json!({"address":"0x1000","data":"AAE=","unreadableBytes":"0"}),
        json!({"address":"0x1000","data":"%%%"}),
    ] {
        let id = session.begin_memory_dump(0x1000, 0, 2)?;
        session.request_dump_chunk(id)?;
        let request = command(&mut session, "readMemory");
        reply(&mut session, &request, body)?;
        assert!(session.take_dump_chunk(id).is_err());
        assert!(session.take_outgoing().is_empty());
    }
    let id = session.begin_memory_dump(0x1000, 0, 2)?;
    session.request_dump_chunk(id)?;
    let request = command(&mut session, "readMemory");
    session.ingest(json!({
        "type":"response","command":"readMemory","request_seq":request["seq"],"success":false,"message":"Denied"
    }))?;
    assert!(session.take_dump_chunk(id).is_err());
    assert_eq!(session.phase, Phase::Stopped);
    session.read_memory(2)?;
    let preview = command(&mut session, "readMemory");
    reply(&mut session, &preview, json!({"address":"0x1000","data":"AAE="}))?;
    assert_eq!(session.active_stop().unwrap().active_data().unwrap().memory.as_ref().unwrap().data, [0, 1]);
    Ok(())
}

#[test]
fn canceled_and_stale_dump_responses_cannot_advance_a_new_dump() -> Result<()> {
    let mut session = stopped_session()?;
    let old = session.begin_memory_dump(0x1000, 0, 2)?;
    session.request_dump_chunk(old)?;
    let stale = command(&mut session, "readMemory");
    session.cancel_memory_dump(old);
    let next = session.begin_memory_dump(0x1000, 0, 2)?;
    reply(&mut session, &stale, json!({"address":"0x1000","data":"AAE="}))?;
    assert!(session.take_dump_chunk(next)?.is_none());
    assert_eq!(session.memory_dump_progress(next)?.written, 0);

    session.request_dump_chunk(next)?;
    let stale = command(&mut session, "readMemory");
    session.select_frame(1);
    reply(&mut session, &stale, json!({"address":"0x1000","data":"AAE="}))?;
    assert!(session.take_dump_chunk(next).is_err());
    let fresh = session.begin_memory_dump(0x1000, 0, 2)?;
    session.request_dump_chunk(fresh)?;
    let stale = command(&mut session, "readMemory");
    session.control(Control::Next);
    reply(&mut session, &stale, json!({"address":"0x1000","data":"AAE="}))?;
    assert!(session.take_dump_chunk(fresh).is_err());
    assert!(session.active_stop().unwrap().active_data().unwrap().memory.is_none());
    Ok(())
}

#[test]
fn memory_dump_refuses_incomplete_stale_and_conflicting_publication() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let destination = directory.path().join("dump.bin");
    let mut session = stopped_session()?;
    let id = session.begin_memory_dump(0x1000, 0, 2)?;
    assert!(crate::DumpFile::create(id, destination.clone())?.prepare(2).is_err());
    assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    session.cancel_memory_dump(id);

    for conflict in [true, false] {
        let id = session.begin_memory_dump(0x1000, 0, 2)?;
        let mut file = crate::DumpFile::create(id, destination.clone())?;
        session.request_dump_chunk(id)?;
        let request = command(&mut session, "readMemory");
        reply(&mut session, &request, json!({"address":"0x1000","data":"AAE="}))?;
        file.write(session.take_dump_chunk(id)?.unwrap())?;
        session.dump_chunk_written(id)?;
        let prepared = file.prepare(2)?;
        if conflict {
            std::fs::write(&destination, b"existing")?;
        } else {
            session.lost("Adapter closed".into());
        }
        assert!(session.publish_memory_dump(id, prepared).is_err());
        if conflict {
            assert_eq!(std::fs::read(&destination)?, b"existing");
            std::fs::remove_file(&destination)?;
        }
        assert_eq!(std::fs::read_dir(directory.path())?.count(), 0);
    }
    Ok(())
}

#[test]
fn live_memory_reads_numerical_addresses_without_a_frame_and_drops_old_replies() -> Result<()> {
    let mut session = stopped_session()?;
    session.active_stop_mut().unwrap().selected_frame = None;
    let range = crate::LiveRange::new(0x8000, 9)?;
    let (id, stop) = session.start_live_memory(range)?;
    let (reply_tx, reply_rx) = async_channel::bounded(1);
    assert!(session.request_live_memory(id, crate::LiveRange::new(0x7fff, 2)?, reply_tx.clone()).is_err());
    session.request_live_memory(id, crate::LiveRange::new(0x8001, 4)?, reply_tx)?;
    let request = command(&mut session, "readMemory");
    assert_eq!(request["arguments"], json!({"memoryReference":"0x8001","offset":0,"count":4}));
    session.control(Control::Continue);
    let continued = command(&mut session, "continue");
    assert!(reply_rx.try_recv()?.is_err());
    assert!(session.finish_live_memory(id).is_err());
    event(&mut session, "stopped", json!({"threadId":1,"reason":"breakpoint","allThreadsStopped":true}))?;
    reply(&mut session, &continued, json!({}))?;
    reply(&mut session, &request, json!({"address":"0x8001","data":"AAECAw=="}))?;
    let new = session.live_stop()?;
    assert!(new.can_refine(stop));
    assert_eq!(session.phase, Phase::Stopped);
    assert!(session.start_live_memory(range).is_ok());
    assert!(!stopped_session()?.live_stop()?.can_refine(stop));
    Ok(())
}

#[test]
fn live_find_resumes_inside_a_page_after_a_reported_hole() -> Result<()> {
    let session = stopped_session()?;
    let range = crate::LiveRange::new(0x1000, 12)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut starts = Vec::new();
    let matches = crate::find_live(range, session.live_stop()?, 8, crate::LiveFormat::Hex.parse("42")?, &cancel, |read| {
        starts.push(read.start());
        let (bytes, unreadable) = match read.start() {
            0x1000 => (vec![0x42, 0x33], 1),
            0x1003 => (vec![0x42], 0),
            0x1008 => (vec![0x42, 0x44, 0x45, 0x46], 0),
            unexpected => anyhow::bail!("unexpected read {unexpected:#x}"),
        };
        Ok(crate::LiveBlock { range: read, bytes, unreadable })
    }, |_| {})?;
    assert_eq!(starts, [0x1000, 0x1003, 0x1008]);
    assert_eq!(matches.progress.read, 7);
    assert_eq!(matches.progress.unreadable, 1);
    assert_eq!(matches.progress.omitted, 4);
    assert_eq!(matches.progress.examined, 12);
    assert_eq!(matches.page(0, 8)?.iter().map(|row| row.address).collect::<Vec<_>>(), [0x1000, 0x1003, 0x1008]);
    assert_eq!(matches.page(1, 1)?[0].address, 0x1003);
    Ok(())
}

#[test]
fn live_refinement_compares_known_values_after_a_gap_in_the_same_page() -> Result<()> {
    use crate::{LiveBlock, LiveComparison, LiveFormat, LiveRange, find_live, refine_live};

    let mut session = stopped_session()?;
    let range = LiveRange::new(0x1000, 12)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let first = find_live(range, session.live_stop()?, 16, LiveFormat::U32.parse("42")?, &cancel, |range| {
        Ok(LiveBlock { range, bytes: 42u32.to_le_bytes().repeat(3), unreadable: 0 })
    }, |_| {})?;
    assert_eq!(first.progress.matches, 3);
    session.control(Control::Continue);
    let continued = command(&mut session, "continue");
    reply(&mut session, &continued, json!({}))?;
    event(&mut session, "stopped", json!({"threadId":1,"reason":"breakpoint","allThreadsStopped":true}))?;
    for (mode, address, current) in [
        (LiveComparison::Changed, 0x1000, 43),
        (LiveComparison::Unchanged, 0x1008, 42),
        (LiveComparison::Equal(LiveFormat::U32.parse("43")?), 0x1000, 43),
    ] {
        let mut starts = Vec::new();
        let result = refine_live(&first, session.live_stop()?, 16, mode, &cancel, |range| {
            starts.push(range.start());
            let (value, unreadable) = match range.start() {
                0x1000 => (43u32, 4),
                0x1008 => (42u32, 0),
                unexpected => anyhow::bail!("unexpected read {unexpected:#x}"),
            };
            Ok(LiveBlock { range, bytes: value.to_le_bytes().to_vec(), unreadable })
        }, |_| {})?;
        assert_eq!(starts, [0x1000, 0x1008]);
        assert_eq!(result.progress.unavailable, 1);
        assert_eq!(result.progress.matches, 1);
        let row = result.page(0, 1)?.pop().unwrap();
        assert_eq!(row.address, address);
        assert_eq!(row.previous.unwrap(), 42u32.to_le_bytes());
        assert_eq!(row.current, (current as u32).to_le_bytes());
    }
    Ok(())
}

#[test]
fn live_find_rechecks_after_lldb_reports_the_entire_remaining_block() -> Result<()> {
    let session = stopped_session()?;
    let scope = crate::LiveRange::new(0x1000, 9)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut starts = Vec::new();
    let results = crate::find_live(scope, session.live_stop()?, 4, crate::LiveFormat::Hex.parse("42")?, &cancel, |range| {
        starts.push((range.start(), range.length()));
        let (bytes, unreadable) = match range.start() {
            0x1000 => (vec![0, 0x42], 7),
            0x1004 => (vec![0x42, 0, 0, 0], 0),
            0x1008 => (vec![0x42], 0),
            unexpected => anyhow::bail!("unexpected read {unexpected:#x}"),
        };
        Ok(crate::LiveBlock { range, bytes, unreadable })
    }, |_| {})?;
    assert_eq!(starts, [(0x1000, 9), (0x1004, 4), (0x1008, 1)]);
    assert_eq!((results.progress.examined, results.progress.read, results.progress.unreadable), (9, 7, 2));
    assert_eq!(results.page(0, 3)?.iter().map(|row| row.address).collect::<Vec<_>>(), [0x1001, 0x1004, 0x1008]);
    Ok(())
}

#[test]
fn live_result_value_pages_preserve_the_tail_of_overlapping_values() -> Result<()> {
    use crate::{LiveBlock, LiveComparison, LiveFormat, LiveRange, find_live, refine_live};

    let mut session = stopped_session()?;
    let range = LiveRange::new(0x1000, 21)?;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let before = find_live(range, session.live_stop()?, 16, LiveFormat::Hex.parse(&"42".repeat(20))?, &cancel, |range| {
        Ok(LiveBlock { range, bytes: vec![0x42; 21], unreadable: 0 })
    }, |_| {})?;
    assert_eq!(before.progress.matches, 2);
    session.control(Control::Continue);
    let continued = command(&mut session, "continue");
    reply(&mut session, &continued, json!({}))?;
    event(&mut session, "stopped", json!({"threadId":1,"reason":"breakpoint","allThreadsStopped":true}))?;
    let after = refine_live(&before, session.live_stop()?, 16, LiveComparison::Changed, &cancel, |range| {
        Ok(LiveBlock { range, bytes: vec![0x43; 21], unreadable: 0 })
    }, |_| {})?;
    assert_eq!(after.progress.matches, 2);
    let tail = after.value_page(1, 16)?;
    assert_eq!(tail.value.address, 0x1001);
    assert_eq!(tail.value.previous.unwrap(), [0x42; 4]);
    assert_eq!(tail.value.current, [0x43; 4]);
    assert!(after.value_page(1, 20).is_err());
    Ok(())
}

#[test]
fn live_memory_cancel_only_discards_its_own_pending_reply() -> Result<()> {
    let mut session = stopped_session()?;
    let range = crate::LiveRange::new(0x8000, 1)?;
    let (old_id, _) = session.start_live_memory(range)?;
    let (old_reply, old_result) = async_channel::bounded(1);
    session.request_live_memory(old_id, range, old_reply)?;
    let old_request = command(&mut session, "readMemory");

    session.cancel_live_memory(old_id);
    let error = old_result.try_recv()?.err().context("Cancellation must invalidate its waiting reader")?;
    assert_eq!(error.to_string(), "Live memory operation canceled");
    assert!(session.finish_live_memory(old_id).is_err());

    let (new_id, _) = session.start_live_memory(range)?;
    let (new_reply, new_result) = async_channel::bounded(1);
    session.request_live_memory(new_id, range, new_reply)?;
    let new_request = command(&mut session, "readMemory");
    reply(&mut session, &old_request, json!({"address":"0x8000","data":"AA=="}))?;
    assert!(matches!(new_result.try_recv(), Err(async_channel::TryRecvError::Empty)));
    reply(&mut session, &new_request, json!({"address":"0x8000","data":"mQ=="}))?;
    assert_eq!(new_result.try_recv()??.bytes, [0x99]);
    session.finish_live_memory(new_id)?;
    Ok(())
}

#[test]
fn interrupted_live_find_and_refine_leave_the_previous_values_readable() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    use crate::{LiveBlock, LiveComparison, LiveFormat, LiveRange, find_live, refine_live};

    let mut session = stopped_session()?;
    let range = LiveRange::new(0x1000, 3)?;
    let previous = find_live(range, session.live_stop()?, 16, LiveFormat::U8.parse("42")?, &AtomicBool::new(false), |range| {
        Ok(LiveBlock { range, bytes: vec![42, 0, 42], unreadable: 0 })
    }, |_| {})?;
    session.control(Control::Continue);
    let continued = command(&mut session, "continue");
    reply(&mut session, &continued, json!({}))?;
    event(&mut session, "stopped", json!({"threadId":1,"reason":"breakpoint","allThreadsStopped":true}))?;
    let stop = session.live_stop()?;

    for (refining, fail_read) in [(false, false), (true, false), (false, true), (true, true)] {
        let cancel = AtomicBool::new(false);
        let mut requests = Vec::new();
        let fetch = |range: LiveRange| {
            requests.push(range.start());
            if range.start() == 0x1000 {
                let (value, unreadable) = if refining { (43, 0) } else { (42, 1) };
                return Ok(LiveBlock { range, bytes: vec![value], unreadable });
            }
            if fail_read {
                anyhow::bail!("Mock live memory read failed");
            }
            cancel.store(true, Ordering::Relaxed);
            Ok(LiveBlock { range, bytes: vec![43], unreadable: 0 })
        };
        let attempt = if refining {
            refine_live(&previous, stop, 16, LiveComparison::Changed, &cancel, fetch, |_| {})
        } else {
            find_live(range, stop, 16, LiveFormat::U8.parse("42")?, &cancel, fetch, |_| {})
        };
        assert_eq!(requests, [0x1000, 0x1002]);
        let error = attempt.err().context("An interrupted operation must not return a publishable result")?;
        if fail_read {
            assert_eq!(error.to_string(), "Mock live memory read failed");
        } else if refining {
            assert_eq!(error.to_string(), "Live memory operation canceled");
        } else {
            assert!(matches!(error.downcast_ref::<revers_scan::ScanError>(), Some(revers_scan::ScanError::Cancelled)));
        }
        assert_eq!(previous.progress.matches, 2);
        let values = previous.page(0, 2)?;
        assert_eq!(values.iter().map(|value| (value.address, value.current[0])).collect::<Vec<_>>(),
            [(0x1000, 42), (0x1002, 42)]);
    }
    Ok(())
}

#[test]
fn configuration_can_precede_launch_ack_and_late_breakpoints_are_discarded() -> Result<()> {
    let mut session = Session::new(launch(), BTreeMap::new());
    let path = PathBuf::from("src.rs");
    session.set_breakpoint(path.clone(), 42, true);
    let initialize = command(&mut session, "initialize");
    reply(&mut session, &initialize, json!({"supportsConfigurationDoneRequest":true}))?;
    let launch = command(&mut session, "launch");
    event(&mut session, "initialized", json!({}))?;
    let old = command(&mut session, "setBreakpoints");
    session.set_breakpoint(path.clone(), 42, false);
    let current = command(&mut session, "setBreakpoints");
    assert_eq!(current["arguments"]["breakpoints"], json!([]));
    reply(&mut session, &current, json!({"breakpoints":[]}))?;
    reply(&mut session, &old, json!({"breakpoints":[{"verified":true,"line":42}]}))?;
    let configured = command(&mut session, "configurationDone");
    reply(&mut session, &configured, json!({}))?;
    assert_eq!(session.phase, Phase::Starting);
    reply(&mut session, &launch, json!({}))?;
    assert_eq!(session.phase, Phase::Running);
    assert!(session.breakpoints[&path].is_empty());
    Ok(())
}

#[test]
fn reused_frame_ids_cannot_receive_an_older_stops_scopes() -> Result<()> {
    let mut session = Session::new(launch(), BTreeMap::new());
    let initialize = command(&mut session, "initialize");
    reply(&mut session, &initialize, json!({}))?;
    let launch = command(&mut session, "launch");
    reply(&mut session, &launch, json!({}))?;
    event(&mut session, "initialized", json!({}))?;
    event(&mut session, "stopped", json!({"threadId":1,"reason":"entry"}))?;
    let threads = command(&mut session, "threads");
    reply(&mut session, &threads, json!({"threads":[{"id":1,"name":"main"}]}))?;
    let stack = command(&mut session, "stackTrace");
    reply(&mut session, &stack, json!({"stackFrames":[{"id":1,"name":"entry","line":0}]}))?;
    let old = command(&mut session, "scopes");
    session.control(Control::Next);
    let step = command(&mut session, "next");
    event(&mut session, "stopped", json!({"threadId":1,"reason":"step"}))?;
    reply(&mut session, &step, json!({}))?;
    let threads = command(&mut session, "threads");
    reply(&mut session, &threads, json!({"threads":[{"id":1,"name":"main"}]}))?;
    let stack = command(&mut session, "stackTrace");
    reply(&mut session, &stack, json!({"stackFrames":[{"id":1,"name":"next","line":0}]}))?;
    let latest = command(&mut session, "scopes");
    reply(&mut session, &latest, json!({"scopes":[{"name":"Registers","variablesReference":3,"expensive":true}]}))?;
    reply(&mut session, &old, json!({"scopes":[{"name":"Wrong","variablesReference":2}]}))?;
    let stop = session.active_stop().unwrap();
    assert_eq!(stop.active_frame().unwrap().name, "next");
    assert_eq!(stop.active_data().unwrap().scopes[0].name, "Registers");
    assert_eq!(session.stops.len(), 2);
    Ok(())
}
