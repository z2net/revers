// Revers: resolve final text marks while the optimized Funcdata is still alive.
use std::collections::{BTreeMap, BTreeSet};

use crate::funcdata::Funcdata;
use crate::op::OpId;
use crate::opcodes::OpCode;
use crate::prettyprint::{OpMark, PrintedToken, VarnodeMark};

#[derive(Debug)]
pub struct Decompiled {
    pub text: String,
    pub origins: Vec<PseudocodeOrigin>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PseudocodeOrigin {
    pub start: usize,
    pub end: usize,
    pub addresses: Vec<u64>,
}

pub(super) fn resolve_origins(function: &Funcdata, text: &str, tokens: Vec<PrintedToken>) -> Vec<PseudocodeOrigin> {
    let Some(space) = function.get_address().get_space() else {
        return Vec::new();
    };
    let mut definitions = BTreeMap::<OpId, BTreeSet<u64>>::new();
    let mut origins = Vec::new();
    for token in tokens {
        let Some(fragment) = text.get(token.start..token.end) else { continue };
        let mut sources = BTreeSet::new();
        if let Some(address) = token.op.and_then(|mark| marked_instruction(function, mark, space.get_index())) {
            sources.insert(address);
        }
        if let Some(definition) = token.varnode.and_then(|mark| marked_definition(function, mark)) {
            sources.extend(definitions.entry(definition).or_insert_with(|| {
                definition_origins(function, definition, space.get_index())
            }).iter().copied());
        }
        if sources.is_empty() {
            continue;
        }
        let addresses: Vec<_> = sources.into_iter().collect();
        let mut from = 0;
        for (index, ch) in fragment.char_indices().filter(|(_, ch)| ch.is_whitespace()) {
            if from < index {
                origins.push(PseudocodeOrigin {
                    start: token.start + from, end: token.start + index, addresses: addresses.clone(),
                });
            }
            from = index + ch.len_utf8();
        }
        if from < fragment.len() {
            origins.push(PseudocodeOrigin { start: token.start + from, end: token.end, addresses });
        }
    }
    origins
}

fn marked_instruction(function: &Funcdata, mark: OpMark, space: i32) -> Option<u64> {
    let op = function.obank.ops.try_get(mark.id)?;
    if op.get_time() != mark.time || op.is_dead() {
        return None;
    }
    let address = op.instruction_origin.as_ref()?;
    (address.get_space()?.get_index() == space).then(|| address.get_offset())
}

fn marked_definition(function: &Funcdata, mark: VarnodeMark) -> Option<OpId> {
    let varnode = function.vbank.varnodes.try_get(mark.id)?;
    if varnode.get_create_index() != mark.create_index {
        return None;
    }
    varnode.get_def()
}

fn definition_origins(function: &Funcdata, root: OpId, space: i32) -> BTreeSet<u64> {
    let mut pending = vec![root];
    let mut visited = BTreeSet::new();
    let mut addresses = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let Some(op) = function.obank.ops.try_get(id).filter(|op| !op.is_dead()) else { continue };
        if let Some(origin) = op.instruction_origin.as_ref() {
            if origin.get_space().is_some_and(|origin_space| origin_space.get_index() == space) {
                addresses.insert(origin.get_offset());
            }
            continue;
        }
        if matches!(op.code(), OpCode::Indirect | OpCode::Load | OpCode::Call | OpCode::Callind | OpCode::Callother) {
            continue;
        }
        pending.extend((0..op.num_input()).filter_map(|slot| {
            let input = op.get_in_option(slot)?;
            function.vbank.varnodes.try_get(input)?.get_def()
        }));
    }
    addresses
}
