use std::sync::Arc;

use analysis::{Decoder, ReferenceKind};
use contracts::{Analyzer, Flow, Loader, Source};
use ghidra_decompiler::program::Program;
use memory::ImageLoader;

fn open(language: &str) -> contracts::Result<Box<dyn Analyzer>> {
    // f() { return answer(); } answer() { return 42; }
    let bytes = Arc::new(vec![0xe8, 1, 0, 0, 0, 0xc3, 0xb8, 42, 0, 0, 0, 0xc3]);
    let source = Source::Raw { language: language.into(), base: 0x1000 };
    let (_, map) = ImageLoader.load("answer", bytes.clone(), &source)?;
    Ok(Box::new(Decoder::open("answer", &bytes, &source, map)?))
}

#[test]
fn unknown_processor_is_an_error() {
    assert!(open("unknown:LE:64:default:gcc").is_err());
}

#[test]
fn follow_call_rename_and_decompile() {
    let mut analyzer = open("x86:LE:64:default:gcc").unwrap();
    assert_eq!(analyzer.instruction(0x1000).unwrap().flow, Flow::Call(Some(0x1006)));
    assert_eq!(analyzer.instruction(0x1005).unwrap().flow, Flow::Return);
    assert!(analyzer.instruction(0x100c).is_err());
    analyzer.discover().unwrap();
    assert!(analyzer.symbols().unwrap().iter().any(|s| s.address == 0x1006 && s.is_function));
    assert!(analyzer.calls().unwrap().iter().any(|c| c.site == 0x1000 && c.callee == 0x1006));
    analyzer.rename(0x1006, "answer").unwrap();
    assert_eq!(analyzer.instruction(0x1006).unwrap().bytes, [0xb8, 42, 0, 0, 0]);
    let code = analyzer.decompile(0x1006).unwrap();
    assert!(code.contains("answer") && code.contains("return"), "{code}");
}

#[test]
fn all_processor_reads_use_the_working_map() {
    let raw = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 };
    let original = [0xb8, 9, 0, 0, 0, 0xc3];
    let bytes = Arc::new(vec![0xb8, 42, 0, 0, 0, 0xc3]);
    let (_, map) = ImageLoader.load("constant", bytes, &raw).unwrap();
    let mut decoder = Decoder::open("constant", &original, &raw, map).unwrap();
    let effects = decoder.effects(0x4000).unwrap();
    assert!(effects.iter().flat_map(|op| &op.inputs).any(|n| n.space == "const" && n.offset == 42));
    assert_eq!(decoder.instruction(0x4005).unwrap().flow, Flow::Return);
    let code = decoder.decompile(0x4000).unwrap();
    assert!(code.contains("0x2a") || code.contains("return 42"), "{code}");
}

#[test]
fn a_missing_operand_is_not_a_zero() {
    let raw = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x4000 };
    let bytes = Arc::new(vec![0xb8, 42]);
    let (_, map) = ImageLoader.load("incomplete", bytes.clone(), &raw).unwrap();
    let decoder = Decoder::open("incomplete", &bytes, &raw, map).unwrap();
    assert!(decoder.effects(0x4000).is_err());
    assert!(decoder.instruction(0x4000).is_err());
}

#[test]
fn own_container_entry_reads_shared_bytes() {
    let bytes = Arc::new(std::fs::read(std::env::current_exe().unwrap()).unwrap());
    let (info, map) = ImageLoader.load("self", bytes.clone(), &Source::Container).unwrap();
    let entry = info.entry.unwrap();
    let decoder = Decoder::open("self", &bytes, &Source::Container, map.clone()).unwrap();
    let first = decoder.instruction(entry).unwrap();
    let mut expected = vec![0; first.bytes.len()];
    map.read(contracts::Address::va(entry), &mut expected).unwrap();
    assert_eq!(first.bytes, expected);
    let legacy = Program::from_image("self", bytes.as_ref().clone(), None).unwrap();
    assert_eq!(legacy.disassemble(entry, 1).unwrap()[0].bytes, expected);
}

#[test]
fn provider_call_graph_stays_aggregated_while_references_keep_operation_addresses() {
    let mut bytes = vec![0xe8, 11, 0, 0, 0, 0xe8, 6, 0, 0, 0, 0xc3];
    bytes.resize(16, 0x90);
    bytes.push(0xc3);
    let bytes = Arc::new(bytes);
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x1000 };
    let (_, memory) = ImageLoader.load("calls", bytes.clone(), &source).unwrap();
    let mut decoder = Decoder::open("calls", &bytes, &source, memory).unwrap();
    decoder.discover().unwrap();
    let old = decoder.calls().unwrap();
    assert_eq!(old.iter().filter(|edge| edge.caller == 0x1000 && edge.callee == 0x1010).count(), 1);
    let calls: Vec<_> = decoder.references(None).unwrap().sites.into_iter()
        .filter(|reference| reference.kind == ReferenceKind::Call && reference.target == Some(0x1010))
        .map(|reference| reference.site).collect();
    assert_eq!(calls, [0x1000, 0x1005]);
}

#[test]
fn shared_call_site_retains_each_proven_function_owner_in_one_reference() {
    let mut bytes = vec![0x90; 33];
    bytes[..2].copy_from_slice(&[0xeb, 14]);
    bytes[8..10].copy_from_slice(&[0xeb, 6]);
    bytes[16..22].copy_from_slice(&[0xe8, 11, 0, 0, 0, 0xc3]);
    bytes[32] = 0xc3;
    let bytes = Arc::new(bytes);
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: 0x1000 };
    let (_, memory) = ImageLoader.load("shared call", bytes.clone(), &source).unwrap();
    let mut decoder = Decoder::open("shared call", &bytes, &source, memory).unwrap();
    decoder.rename(0x1008, "other_entry").unwrap();
    let calls: Vec<_> = decoder.references(None).unwrap().sites.into_iter()
        .filter(|reference| reference.kind == ReferenceKind::Call && reference.target == Some(0x1020)).collect();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].site, 0x1010);
    assert_eq!(calls[0].owners, [0x1000, 0x1008]);
}
