use contracts::Flow;
use ghidra_decompiler::{opcodes::OpCode, program::{PcodeOperation, PcodeVarnode}};

pub fn code_target(first: Option<&PcodeVarnode>, code_space: &str) -> Option<u64> {
    first.filter(|input| input.space == code_space).map(|input| input.offset)
}

pub fn control_flow(operations: &[PcodeOperation], code_space: &str) -> Flow {
    for operation in operations.iter().rev() {
        let first = operation.inputs.first();
        let target = code_target(first, code_space);
        match operation.opcode {
            OpCode::Branch | OpCode::Cbranch => {
                // Constant destinations branch within this instruction's own P-code.
                if first.is_some_and(|input| input.space == "const") {
                    continue;
                }
                return Flow::Branch { target, conditional: operation.opcode == OpCode::Cbranch };
            }
            OpCode::Branchind => return Flow::Branch { target: None, conditional: false },
            OpCode::Call => return Flow::Call(target),
            OpCode::Callind => return Flow::Call(None),
            OpCode::Return => return Flow::Return,
            _ => {}
        }
    }
    Flow::Next
}
