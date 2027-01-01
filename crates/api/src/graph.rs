use std::collections::{BTreeMap, BTreeSet, VecDeque};

use analysis::ReferenceKind;
use anyhow::{Result, ensure};
use contracts::{Analyzer, Flow};
use project::Project;

use crate::{Address, Query, Report, Row, RowFact};

pub fn calls(project: &Project, q: &Query) -> Result<Report> {
    let mut decoder = project.decoder()?;
    let selected = if q.kind == "xrefs" { Some(q.va()?) } else { None };
    let references = decoder.references(None)?;
    let names: BTreeMap<_, _> = decoder.symbols()?.into_iter().map(|s| (s.address, s.name)).collect();
    let label = |at| names.get(&at).cloned().unwrap_or_else(|| format!("{at:#x}"));
    let rows = references.sites.into_iter()
        .filter(|reference| match selected {
            Some(at) => reference.target == Some(at) || reference.owners.contains(&at) || reference.site == at,
            None => reference.kind == ReferenceKind::Call,
        })
        .map(|reference| {
            let owners = reference.owners.iter().map(|&owner| label(owner)).collect::<Vec<_>>().join(", ");
            let kind = reference.kind.label();
            let target = reference.target.map(&label).unwrap_or_else(|| "Unresolved target".into());
            let text = format!("{kind} · {owners} → {target}");
            let function_addresses = reference.owners.iter().map(|owner| format!("{owner:#x}")).collect::<Vec<_>>().join(", ");
            let target_address = reference.target.map_or("unresolved".into(), |target| format!("{target:#x}"));
            let detail = format!("{kind} at {:#x} → {target_address} · {owners} ({function_addresses}) · {}",
                reference.site, reference.origin.label());
            Row::new(Some(Address::va(reference.site)), text, detail).to(reference.target.map(Address::va))
                .fact(RowFact::Edge { kind: kind.into(), site: Address::va(reference.site),
                    owners: reference.owners.iter().copied().map(Address::va).collect(), block_end: None,
                    origin: Some(reference.origin.label().into()) })
        })
        .filter(|row| q.matches(&row.label) || q.matches(&row.detail));
    let mut report = Report::page(q, rows);
    let mut diagnostics = references.diagnostics;
    if selected.is_some() && references.unresolved_data > 0 {
        diagnostics.push(format!("{} data access locations have unresolved addresses", references.unresolved_data));
    }
    if selected.is_some() && references.separate_data_space {
        diagnostics.push("Separate code and data spaces have no shared virtual address mapping".into());
    }
    if !diagnostics.is_empty() {
        report.diagnostic = Some(diagnostics.join("\n"));
    }
    Ok(report)
}

struct Node {
    end: u64,
    flow: Flow,
}

pub fn blocks(project: &Project, q: &Query) -> Result<Report> {
    let start = q.va()?;
    let decoder = project.decoder()?;
    ensure!(decoder.language().starts_with("x86:"), "This block view currently supports x86 and x86-64");
    let mut nodes: BTreeMap<u64, Node> = BTreeMap::new();
    let mut leaders = BTreeSet::from([start]);
    let mut pending = VecDeque::from([start]);
    let mut seen = BTreeSet::new();
    let mut errors = Vec::new();
    while let Some(at) = pending.pop_front() {
        if !seen.insert(at) {
            continue;
        }
        if nodes.range(..at).next_back().is_some_and(|(_, n)| n.end > at) {
            errors.push(format!("Target inside an instruction at {at:#x}"));
            continue;
        }
        let instruction = match decoder.instruction(at) {
            Ok(instruction) => instruction,
            Err(error) => {
                errors.push(format!("{at:#x} {error}"));
                continue;
            }
        };
        let Some(end) = at.checked_add(instruction.bytes.len() as u64) else {
            errors.push(format!("Address overflow at {at:#x}"));
            continue;
        };
        if nodes.range(at..end).next().is_some() {
            errors.push(format!("Overlapping instruction at {at:#x}"));
            continue;
        }
        match instruction.flow {
            Flow::Branch { target, conditional } => {
                if let Some(target) = target {
                    leaders.insert(target);
                    pending.push_back(target);
                }
                if conditional {
                    leaders.insert(end);
                    pending.push_back(end);
                }
            }
            Flow::Call(_) | Flow::Next => pending.push_back(end),
            Flow::Return => {}
        }
        nodes.insert(at, Node { end, flow: instruction.flow });
    }

    let mut rows = Vec::new();
    let mut block = None;
    for (&at, node) in &nodes {
        let first = *block.get_or_insert(at);
        let span = format!("{first:#x}..{:#x}", node.end);
        let mut edge = |kind: &str, target: Option<u64>| {
            let label = match target {
                Some(dest) => format!("{kind} → {dest:#x}"),
                None => kind.to_owned(),
            };
            rows.push(Row::new(Some(Address::va(first)), label, span.clone()).to(target.map(Address::va))
                .fact(RowFact::Edge { kind: kind.into(), site: Address::va(at), owners: Vec::new(),
                    block_end: Some(Address::va(node.end)), origin: None }));
        };
        match node.flow {
            Flow::Branch { target, conditional } => {
                edge(if target.is_none() { "Indirect jump" } else { "Jump" }, target);
                if conditional {
                    edge("Fall through", Some(node.end));
                }
            }
            Flow::Return => edge("Return", None),
            Flow::Call(_) | Flow::Next => {
                if let Flow::Call(target) = node.flow {
                    edge(if target.is_some() { "Call" } else { "Indirect call" }, target);
                }
                if nodes.contains_key(&node.end) && !leaders.contains(&node.end) {
                    continue;
                }
                edge("Next", Some(node.end));
            }
        }
        block = None;
    }
    let mut report = Report::page(q, rows);
    if !errors.is_empty() {
        report.diagnostic = Some(errors.join("\n"));
    }
    Ok(report)
}
