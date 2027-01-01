use anyhow::{Context, Result};
use contracts::{Analyzer, Flow};
use project::Project;

use crate::{Address, Query, Report, Row, RowFact, TextOrigin, catalog::hex_bytes};

pub fn analyze(project: &Project, q: &Query) -> Result<Report> {
    let mut decoder = project.decoder()?;
    match q.kind.as_str() {
        "decompile" => {
            let result = decoder.decompile_mapped(q.va()?)?;
            let text_origins = result.origins.into_iter().map(|origin| TextOrigin {
                start: origin.start, end: origin.end, addresses: origin.addresses.into_iter().map(Address::va).collect(),
            }).collect();
            Ok(Report { text: result.text, text_origins, ..Report::default() })
        }
        "effects" => {
            let text = serde_json::to_string_pretty(&decoder.effects(q.va()?)?)?;
            Ok(Report { text, ..Report::default() })
        }
        "functions" | "symbols" | "discover" => {
            if q.kind == "discover" {
                decoder.discover()?;
            }
            let symbols = decoder.symbols()?.into_iter()
                .filter(|s| (s.is_function || q.kind == "symbols") && q.matches(&s.name))
                .map(|s| Row::new(Some(Address::va(s.address)), s.name, s.origin));
            Ok(Report::page(q, symbols))
        }
        "listing" | "pcode" => {
            let snapshot = project.snapshot();
            let notes = &snapshot.value().edits.notes;
            let mut report = Report::default();
            let mut address = q.va()?;
            for index in 0..=q.skip + q.count {
                let instruction = match decoder.instruction(address) {
                    Ok(instruction) => instruction,
                    Err(error) if !report.rows.is_empty() => {
                        report.diagnostic = Some(error.to_string());
                        break;
                    }
                    Err(error) => return Err(error.into()),
                };
                if index == q.skip + q.count {
                    report.next = Some(index);
                    break;
                }
                let length = instruction.bytes.len() as u64;
                if index >= q.skip {
                    let target = match instruction.flow {
                        Flow::Call(at) | Flow::Branch { target: at, .. } => at.map(Address::va),
                        _ => None,
                    };
                    let label = format!("{} {}", instruction.mnemonic, instruction.operands);
                    let mut detail = if q.kind == "pcode" {
                        instruction.operations.join(" · ")
                    } else {
                        hex_bytes(&instruction.bytes)
                    };
                    if let Some(note) = notes.get(&address) {
                        detail.push_str(&format!("  {} {} {}", note.type_name, note.name, note.comment));
                    }
                    report.rows.push(Row::new(Some(Address::va(address)), label, detail).to(target)
                        .fact(RowFact::Instruction { mnemonic: instruction.mnemonic,
                            operands: instruction.operands, bytes: instruction.bytes,
                            operations: instruction.operations }));
                }
                address = address.checked_add(length).context("Instruction range overflow")?;
            }
            Ok(report)
        }
        _ => anyhow::bail!("Unknown analysis report"),
    }
}
