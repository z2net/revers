use std::collections::BTreeSet;
use std::sync::Arc;

use analysis::{Decoder, embedded_languages};
use contracts::{Address, Analyzer, Flow, Loader, Region, Source};
use memory::{ImageLoader, Map};

fn raw(language: &str, bytes: &[u8]) -> contracts::Result<Decoder> {
    let source = Source::Raw { language: language.into(), base: 0x1000 };
    let (_, memory) = ImageLoader.load("sample", Arc::new(bytes.to_vec()), &source)?;
    Decoder::open("sample", bytes, &source, memory)
}

#[test]
fn embedded_catalog_matches_the_current_all_processors_inventory() {
    let catalog = embedded_languages();
    let languages: BTreeSet<_> = catalog.iter().map(|language| &language.id).collect();
    let processors: BTreeSet<_> = catalog.iter().map(|language| &language.processor).collect();
    let pairs: BTreeSet<_> = catalog.iter().flat_map(|language| {
        language.compilers.iter().map(|compiler| (&language.id, &compiler.id))
    }).collect();
    assert_eq!(catalog.len(), 202);
    assert_eq!(languages.len(), 202);
    assert_eq!(processors.len(), 60);
    assert_eq!(pairs.len(), 296);
    assert_eq!(catalog.iter().filter(|language| language.deprecated).count(), 12);
    let missing: Vec<_> = catalog.iter().filter(|language| {
        !language.has_sla || !language.has_processor_spec || language.compilers.iter().any(|compiler| !compiler.has_spec)
    }).map(|language| &language.id).collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn raw_compiler_must_be_declared_for_the_exact_language() {
    let gcc = "x86:LE:64:default:gcc";
    let windows = "x86:LE:64:default:windows";
    let catalog = embedded_languages();
    let language = catalog.iter().find(|language| language.id == "x86:LE:64:default").unwrap();
    assert_eq!(language.compilers.iter().find(|compiler| compiler.id == "gcc").unwrap().spec, "x86-64-gcc.cspec");
    assert_eq!(language.compilers.iter().find(|compiler| compiler.id == "windows").unwrap().spec, "x86-64-win.cspec");
    assert_eq!(raw(gcc, &[0xc3]).unwrap().language(), gcc);
    assert_eq!(raw(windows, &[0xc3]).unwrap().language(), windows);
    assert_eq!(raw("x86:LE:64:default", &[0xc3]).unwrap().language(), windows);
    for unknown in ["x86:LE:64:default:unknown", "x86:LE:64:default:default", "x86:LE:64:default:"] {
        assert!(raw(unknown, &[0xc3]).err().unwrap().to_string().contains("compiler"), "{unknown}");
    }
    assert!(raw("x86:LE:64:missing:gcc", &[0xc3]).err().unwrap().to_string().contains("language"));
}

#[test]
fn mixed_endian_mapping_retains_the_id_and_big_endian_data_order() {
    let language = "ARM:LEBE:32:v8LEInstruction:default";
    let source = Source::Raw { language: language.into(), base: 0x1000 };
    let bytes = [0x1e, 0xff, 0x2f, 0xe1]; // bx lr (little endian instruction)
    let (info, _) = ImageLoader.load("mixed", Arc::new(bytes.to_vec()), &source).unwrap();
    assert_eq!(info.architecture, language);
    assert!(!info.little_endian);
    assert!(raw(language, &bytes).err().unwrap().to_string().contains("Mixed-endian"));
}

#[test]
fn executable_addresses_lengths_and_truncated_tails_match_each_cpu_mode() {
    let samples: &[(&str, &[u8], usize)] = &[
        ("x86:LE:64:default:gcc", &[0xb8, 42, 0, 0, 0, 0xc3], 5), // mov eax,42; ret
        ("ARM:LE:32:v8:default", &[0x2a, 0, 0xa0, 0xe3, 0x1e, 0xff, 0x2f, 0xe1], 4), // mov r0,#42; bx lr
        ("ARM:LE:32:v8T:default", &[0x2a, 0x20, 0x70, 0x47, 0, 0xbf], 2), // movs r0,#42; bx lr; nop
        ("AARCH64:LE:64:v8A:default", &[0x40, 0x05, 0x80, 0xd2, 0xc0, 0x03, 0x5f, 0xd6], 4), // movz x0,#42; ret
    ];
    for (language, bytes, width) in samples {
        let decoder = raw(language, bytes).unwrap_or_else(|e| panic!("{language}: {e}"));
        let first = decoder.instruction(0x1000).unwrap_or_else(|e| panic!("{language} at first instruction: {e}"));
        assert_eq!(first.address, 0x1000, "{language}");
        assert_eq!(first.bytes, bytes[..*width], "{language}");
        assert!(decoder.effects(first.address).unwrap().iter().flat_map(|op| &op.inputs)
            .any(|node| node.space == "const" && node.offset == 42), "{language}");
        let last = decoder.instruction(0x1000 + *width as u64)
            .unwrap_or_else(|e| panic!("{language} at final instruction: {e}"));
        assert_eq!(last.bytes, bytes[*width..*width + last.bytes.len()], "{language}");
        assert_eq!(last.bytes.len(), if language.starts_with("x86:") { 1 } else { *width }, "{language}");
        assert_eq!(last.flow, Flow::Return, "{language}");
        assert!(decoder.instruction(0x1000 + bytes.len() as u64).is_err(), "{language}");
        let incomplete = raw(language, &bytes[..*width - 1]).unwrap();
        assert!(incomplete.instruction(0x1000).is_err(), "{language}");
    }
}

#[test]
fn thumb_tail_uses_only_required_bytes_and_rejects_a_truncated_long_instruction() {
    let decoder = raw("ARM:LE:32:v8T:default", &[0x2a, 0x20, 0x70, 0x47]).unwrap();
    assert_eq!(decoder.instruction(0x1000).unwrap().bytes.len(), 2);
    let tail = decoder.instruction(0x1002).unwrap();
    assert_eq!(tail.bytes, [0x70, 0x47]);
    assert_eq!(tail.flow, Flow::Return);
    let thumb = "ARM:LE:32:v8T:default";
    let bl = [0x00, 0xf0, 0x00, 0xf8];
    let long = raw(thumb, &bl).unwrap().instruction(0x1000).unwrap();
    assert_eq!(long.bytes, bl);
    assert_eq!(long.flow, Flow::Call(Some(0x1004)));
    assert!(raw(thumb, &bl[..2]).unwrap().instruction(0x1000).is_err());
}

#[test]
fn mips_delay_slot_has_ordered_effects_and_requires_executable_backing() {
    let language = "MIPS:BE:32:default:default";
    let bytes = [0x10, 0, 0, 2, 0x24, 2, 0, 42, 0, 0, 0, 0, 0, 0, 0, 0]; // b +2; addiu v0,zero,42; nop; nop
    let decoder = raw(language, &bytes).unwrap();
    let branch = decoder.instruction(0x1000).unwrap();
    assert_eq!(branch.bytes, bytes[..4]);
    assert_eq!(branch.flow, Flow::Branch { target: Some(0x100c), conditional: false });
    let effects = decoder.effects(0x1000).unwrap();
    let slot = effects.iter().position(|op| op.inputs.iter().any(|node| node.space == "const" && node.offset == 42));
    let branch_op = effects.iter().position(|op| op.opcode == "BRANCH");
    assert!(slot.unwrap() < branch_op.unwrap(), "{effects:?}");
    assert_eq!(decoder.instruction(0x1004).unwrap().bytes, bytes[4..8]);
    assert!(raw(language, &bytes[..7]).unwrap().effects(0x1000).is_err());
    let code = Region {
        name: "code".into(), start: Address::va(0x1000), size: 4, file_start: 0, file_size: 4,
        read: true, write: false, execute: true,
    };
    let data = Region {
        name: "data".into(), start: Address::va(0x1004), size: 12, file_start: 4, file_size: 12,
        execute: false, ..code.clone()
    };
    let map = Arc::new(Map::new(Arc::new(bytes.to_vec()), vec![code, data]).unwrap());
    let source = Source::Raw { language: language.into(), base: 0x1000 };
    let decoder = Decoder::open("split", &bytes, &source, map).unwrap();
    assert!(decoder.effects(0x1000).is_err(), "non-executable bytes cannot supply a delay slot");
    assert!(decoder.instruction(0x1004).is_err());
}

#[test]
fn avr_word_addressed_code_and_separate_data_space_keep_byte_boundaries() {
    let language = "avr8:LE:16:default:gcc";
    let bytes = [0x01, 0xc0, 0x00, 0x00, 0x0c, 0x91, 0x0c, 0x93, 0x08, 0x95]; // rjmp +1; nop; ld; st; ret
    let mut decoder = raw(language, &bytes).unwrap();
    let jump = decoder.instruction(0x1000).unwrap();
    assert_eq!(jump.bytes, bytes[..2]);
    assert_eq!(jump.flow, Flow::Branch { target: Some(0x1004), conditional: false });
    for (address, offset, opcode) in [(0x1004, 4, "LOAD"), (0x1006, 6, "STORE")] {
        let instruction = decoder.instruction(address).unwrap();
        assert_eq!(instruction.bytes, bytes[offset..offset + 2]);
        let effects = decoder.effects(address).unwrap();
        let access = effects.iter().find(|op| op.opcode == opcode).unwrap_or_else(|| panic!("{effects:?}"));
        assert_eq!(access.space.as_deref(), Some("mem"));
    }
    let refs = decoder.references(None).unwrap();
    assert!(refs.separate_data_space);
    assert!(refs.sites.iter().any(|r| r.site == 0x1000 && r.target == Some(0x1004)));
    assert!(refs.unresolved_data >= 2, "{refs:?}");
    assert!(!refs.sites.iter().any(|r| matches!(r.kind, analysis::ReferenceKind::Read | analysis::ReferenceKind::Write)),
        "{refs:?}");
    assert!(raw(language, &bytes[..7]).unwrap().effects(0x1006).is_err());
}
