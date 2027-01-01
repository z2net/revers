use std::collections::{BTreeMap, BTreeSet};

use contracts::Result;
use ghidra_decompiler::{opcodes::OpCode, program::{FunctionSource, PcodeOperation}};

use crate::{Decoder, failure, flow::code_target};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum ReferenceKind {
    Call,
    Jump,
    Read,
    Write,
}

impl ReferenceKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Call => "Call",
            Self::Jump => "Jump",
            Self::Read => "Read",
            Self::Write => "Write",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReferenceOrigin {
    FunctionFlow,
    Instruction,
}

impl ReferenceOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::FunctionFlow => "Function flow",
            Self::Instruction => "Instruction P-code",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Reference {
    pub owners: Vec<u64>,
    pub site: u64,
    pub target: Option<u64>,
    pub kind: ReferenceKind,
    pub origin: ReferenceOrigin,
}

#[derive(Debug, Default)]
pub struct References {
    pub sites: Vec<Reference>,
    pub diagnostics: Vec<String>,
    pub unresolved_data: usize,
    pub separate_data_space: bool,
}

type OperandRefs = BTreeSet<(ReferenceKind, Option<u64>)>;

struct Location {
    end: u64,
    references: OperandRefs,
}

impl Decoder {
    /// Analyse one snapshot from known entry points. An explicit seed may extend that set.
    pub fn references(&mut self, seed: Option<u64>) -> Result<References> {
        let mut pending = BTreeSet::new();
        pending.extend(self.entry);
        pending.extend(seed);
        for function in self.program.functions().map_err(failure)? {
            if !matches!(function.source, FunctionSource::Discovered) {
                pending.insert(function.address);
            }
        }
        let mut report = References {
            separate_data_space: self.data_space.as_ref().is_some_and(|(name, _)| *name != self.code_space),
            ..References::default()
        };
        if pending.is_empty() {
            report.diagnostics.push("No confirmed function entry points".into());
            return Ok(report);
        }
        let mut visited = BTreeSet::new();
        let mut locations = BTreeMap::<u64, Location>::new();
        let mut corrupt = BTreeMap::<u64, String>::new();
        let mut diagnostics = BTreeSet::new();
        let mut unresolved = BTreeSet::new();
        let mut observations = BTreeMap::new();
        while let Some(owner) = pending.pop_first() {
            if !visited.insert(owner) {
                continue;
            }
            if let Err(error) = self.require_code(owner) {
                diagnostics.insert(format!("Function {owner:#x}: {error}"));
                continue;
            }
            let mut observed = match self.program.observe_function(owner) {
                Ok(observed) => observed,
                Err(error) => {
                    diagnostics.insert(format!("Function {owner:#x}: {error}"));
                    continue;
                }
            };
            if let Some(error) = observed.diagnostic {
                diagnostics.insert(format!("Function {owner:#x}: {error}"));
            }
            let calls: BTreeSet<_> = observed.calls.iter().map(|edge| (edge.call_site, edge.callee)).collect();
            observed.instructions.insert(owner);
            for site in observed.instructions {
                if !locations.contains_key(&site) {
                    if let Some(error) = corrupt.get(&site) {
                        diagnostics.insert(format!("Function {owner:#x}, instruction {site:#x}: {error}"));
                        continue;
                    }
                    let result = if locations.range(..site).next_back().is_some_and(|(_, item)| item.end > site) {
                        Err("Target inside an instruction".into())
                    } else {
                        self.observe_location(site, &locations)
                    };
                    match result {
                        Ok(location) => { locations.insert(site, location); }
                        Err(error) => {
                            diagnostics.insert(format!("Function {owner:#x}, instruction {site:#x}: {error}"));
                            corrupt.insert(site, error);
                            continue;
                        }
                    }
                }
                let location = &locations[&site];
                for &(kind, target) in &location.references {
                    if target.is_none() && matches!(kind, ReferenceKind::Read | ReferenceKind::Write) {
                        unresolved.insert((site, kind));
                        continue;
                    }
                    let origin = if kind == ReferenceKind::Call && target.is_some_and(|target| calls.contains(&(site, target))) {
                        ReferenceOrigin::FunctionFlow
                    } else {
                        ReferenceOrigin::Instruction
                    };
                    observations.insert((site, kind, target, owner), origin);
                    if kind == ReferenceKind::Call
                        && let Some(target) = target
                        && !visited.contains(&target)
                        && self.require_code(target).is_ok()
                    {
                        pending.insert(target);
                    }
                }
            }
        }
        for ((site, kind, target, owner), origin) in observations {
            if let Some(last) = report.sites.last_mut()
                && (last.site, last.kind, last.target) == (site, kind, target)
            {
                last.owners.push(owner);
                if origin == ReferenceOrigin::FunctionFlow {
                    last.origin = origin;
                }
            } else {
                report.sites.push(Reference { owners: vec![owner], site, target, kind, origin });
            }
        }
        report.diagnostics = diagnostics.into_iter().collect();
        report.unresolved_data = unresolved.len();
        Ok(report)
    }

    fn observe_location(&self, site: u64, locations: &BTreeMap<u64, Location>) -> std::result::Result<Location, String> {
        let (_, instruction) = self.verified_instruction(site).map_err(|error| error.to_string())?;
        let end = site.checked_add(instruction.length as u64).ok_or("Address overflow")?;
        if locations.range(site..end).next().is_some() {
            return Err("Overlapping instruction".into());
        }
        let mut references = BTreeSet::new();
        let data_space = self.data_space.as_ref().map(|(name, word_size)| (name.as_str(), *word_size));
        for operation in &instruction.operations {
            collect_operands(operation, &self.code_space, data_space, &mut references);
        }
        Ok(Location { end, references })
    }
}

fn collect_operands(
    operation: &PcodeOperation, code_space: &str, data_space: Option<(&str, u32)>, references: &mut OperandRefs,
) {
    let first = operation.inputs.first();
    let direct = || code_target(first, code_space);
    let skip_first = match operation.opcode {
        OpCode::Call => {
            references.insert((ReferenceKind::Call, direct()));
            true
        }
        OpCode::Callind => {
            references.insert((ReferenceKind::Call, None));
            false
        }
        OpCode::Branch | OpCode::Cbranch => {
            if !first.is_some_and(|input| input.space == "const") {
                references.insert((ReferenceKind::Jump, direct()));
            }
            true
        }
        OpCode::Branchind => {
            references.insert((ReferenceKind::Jump, None));
            false
        }
        OpCode::Load | OpCode::Store => {
            let kind = if operation.opcode == OpCode::Load { ReferenceKind::Read } else { ReferenceKind::Write };
            let target = data_space.and_then(|(name, word_size)| {
                let address = operation.inputs.get(1)?;
                if name == code_space && operation.space.as_deref() == Some(name) && address.space == "const" &&
                    word_size != 0
                {
                    // This operand is a pointer in addressable units, not a byte offset.
                    address.offset.checked_mul(u64::from(word_size))
                } else {
                    None
                }
            });
            references.insert((kind, target));
            true
        }
        _ => false,
    };
    if let Some((name, _)) = data_space {
        let to_va = |offset| (name == code_space).then_some(offset);
        for input in operation.inputs.iter().skip(usize::from(skip_first)).filter(|input| input.space == name) {
            references.insert((ReferenceKind::Read, to_va(input.offset)));
        }
        if let Some(output) = operation.output.as_ref().filter(|output| output.space == name) {
            references.insert((ReferenceKind::Write, to_va(output.offset)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ghidra_decompiler::program::PcodeVarnode;

    fn node(space: &str, offset: u64) -> PcodeVarnode {
        PcodeVarnode { space: space.into(), offset, size: 2 }
    }

    #[test]
    fn address_units_are_converted_once_and_separate_spaces_never_create_va_targets() {
        let load = PcodeOperation {
            opcode: OpCode::Load, inputs: vec![node("const", 1), node("const", 4)],
            output: Some(node("register", 0)), space: Some("ram".into()),
        };
        let direct = PcodeOperation {
            opcode: OpCode::Copy, inputs: vec![node("ram", 4)],
            output: Some(node("register", 0)), space: None,
        };
        let mut references = BTreeSet::new();
        collect_operands(&load, "ram", Some(("ram", 2)), &mut references);
        assert_eq!(references, [(ReferenceKind::Read, Some(8))].into());
        references.clear();
        collect_operands(&direct, "ram", Some(("ram", 2)), &mut references);
        assert_eq!(references, [(ReferenceKind::Read, Some(4))].into());
        references.clear();
        collect_operands(&load, "rom", Some(("ram", 2)), &mut references);
        collect_operands(&direct, "rom", Some(("ram", 2)), &mut references);
        assert_eq!(references, [(ReferenceKind::Read, None)].into());
    }
}
