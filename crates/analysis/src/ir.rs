use ghidra_decompiler::{opcodes::get_opname, program::{PcodeOperation, PcodeVarnode}};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize)]
pub struct Varnode {
    pub space: String,
    pub offset: u64,
    pub size: u32,
}

impl From<PcodeVarnode> for Varnode {
    fn from(node: PcodeVarnode) -> Self {
        Self { space: node.space, offset: node.offset, size: node.size }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Effect {
    pub opcode: String,
    pub space: Option<String>,
    pub output: Option<Varnode>,
    pub inputs: Vec<Varnode>,
}

impl From<PcodeOperation> for Effect {
    fn from(op: PcodeOperation) -> Self {
        Self {
            opcode: get_opname(op.opcode).into(), space: op.space,
            output: op.output.map(Into::into), inputs: op.inputs.into_iter().map(Into::into).collect(),
        }
    }
}
