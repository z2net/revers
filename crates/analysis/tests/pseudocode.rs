use std::sync::Arc;

use analysis::Decoder;
use contracts::{Analyzer, Loader, Source};
use memory::ImageLoader;

const BASE: u64 = 0x1000;

fn decoder(bytes: Vec<u8>) -> Decoder {
    let bytes = Arc::new(bytes);
    let source = Source::Raw { language: "x86:LE:64:default:gcc".into(), base: BASE };
    let (_, memory) = ImageLoader.load("pseudocode", bytes.clone(), &source).unwrap();
    Decoder::open("pseudocode", &bytes, &source, memory).unwrap()
}

#[test]
fn returning_a_joined_definition_keeps_the_origins_of_both_branches() {
    // test edi, edi; je alternate; mov eax, 9; jmp join; alternate: mov eax, 42; join: ret
    let mut decoder = decoder(vec![0x85, 0xff, 0x74, 7, 0xb8, 9, 0, 0, 0, 0xeb, 5, 0xb8, 42, 0, 0, 0, 0xc3]);
    decoder.rename(BASE, "ответ_Ω").unwrap();
    let mapped = decoder.decompile_mapped(BASE).unwrap();
    let plain = decoder.decompile(BASE).unwrap();
    assert_eq!(mapped.text, plain);
    assert!(mapped.text.contains("ответ_Ω"), "{}", mapped.text);
    assert!(mapped.origins.iter().any(|origin| origin.addresses.contains(&(BASE + 4))
        && origin.addresses.contains(&(BASE + 11))), "text: {}\norigins: {:?}", mapped.text, mapped.origins);
    assert!(mapped.origins.iter().all(|origin| {
        let token = &mapped.text[origin.start..origin.end];
        !token.chars().any(char::is_whitespace) && token != "{" && token != "}"
            && origin.addresses.iter().all(|&address| decoder.instruction(address).is_ok())
    }));
    assert!(mapped.origins.windows(2).all(|pair| pair[0].end <= pair[1].start));
}

#[test]
fn identical_printed_call_names_keep_distinct_instruction_origins() {
    // Two control-flow paths call the same callee and join at a return.
    let mut bytes = vec![0x85, 0xff, 0x74, 7, 0xe8, 11, 0, 0, 0, 0xeb, 5, 0xe8, 4, 0, 0, 0, 0xc3];
    bytes.resize(20, 0x90);
    bytes.push(0xc3);
    let mut decoder = decoder(bytes);
    decoder.rename(BASE + 20, "repeated_call").unwrap();
    let mapped = decoder.decompile_mapped(BASE).unwrap();
    let occurrences: Vec<_> = mapped.text.match_indices("repeated_call").collect();
    assert_eq!(occurrences.len(), 2, "{}", mapped.text);
    let mut call_sites = Vec::new();
    for (start, name) in occurrences {
        let origin = mapped.origins.iter().find(|origin| origin.start == start && origin.end == start + name.len())
            .expect("Each printed occurrence has its own marked byte interval");
        assert_eq!(origin.addresses.len(), 1);
        call_sites.push(origin.addresses[0]);
    }
    call_sites.sort_unstable();
    assert_eq!(call_sites, [BASE + 4, BASE + 11]);
}

#[test]
fn bundled_delay_slot_output_remains_readable_without_a_guessed_origin() {
    // jr ra; addiu v0, zero, 42
    let bytes = Arc::new(vec![0x03, 0xe0, 0, 8, 0x24, 2, 0, 42]);
    let source = Source::Raw { language: "MIPS:BE:32:default:default".into(), base: BASE };
    let (_, memory) = ImageLoader.load("delay", bytes.clone(), &source).unwrap();
    let mut decoder = Decoder::open("delay", &bytes, &source, memory).unwrap();
    let report = decoder.decompile_mapped(BASE).unwrap();
    assert!(report.text.contains("return"), "{}", report.text);
    assert!(report.origins.is_empty(), "{:?}", report.origins);
}
