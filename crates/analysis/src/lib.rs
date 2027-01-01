mod flow;
mod ir;
mod languages;
mod references;
mod source;

pub use ir::{Effect, Varnode};
pub use languages::{RawCompiler, RawLanguage, embedded_languages};
pub use references::{Reference, ReferenceKind, ReferenceOrigin, References};
pub use ghidra_decompiler::program::Decompiled;

use std::sync::Arc;

use contracts::{Address, Analyzer, Call, Error, Instruction, Memory, Result, Source, Space, Symbol};
use ghidra_decompiler::program::{Instruction as DecodedInstruction, InstructionPcode, Program};
use memory::FileBytes;
use object::ReadRef;

pub struct Decoder {
    program: Program,
    memory: Arc<dyn Memory>,
    entry: Option<u64>,
    code_space: String,
    data_space: Option<(String, u32)>,
}

fn failure(error: ghidra_decompiler::error::Error) -> Error {
    Error::Analysis(error.to_string())
}

impl Decoder {
    pub fn open(name: &str, bytes: &[u8], source: &Source, memory: Arc<dyn Memory>) -> Result<Self> {
        Self::open_metadata(name, bytes, source, memory)
    }

    pub fn open_working(name: &str, bytes: &FileBytes, source: &Source, memory: Arc<dyn Memory>) -> Result<Self> {
        Self::open_metadata(name, &bytes.reader(), source, memory)
    }

    pub fn open_object_working<'data, R: ReadRef<'data>>(name: &str, bytes: R, memory: Arc<dyn Memory>) -> Result<Self> {
        Self::open_metadata(name, bytes, &Source::Container, memory)
    }

    fn open_metadata<'data, R: ReadRef<'data>>(
        name: &str, bytes: R, source: &Source, memory: Arc<dyn Memory>,
    ) -> Result<Self> {
        let (metadata, language, entry) = match source {
            Source::Container => (Some(bytes), None, None),
            Source::Raw { language, base } => (None, Some(languages::raw_pair(language)?), Some(*base)),
        };
        let mut code = Vec::new();
        for r in memory.regions().iter().filter(|r| r.start.space == Space::Virtual && r.execute && r.file_size > 0) {
            let end = r.start.advance(r.file_size).map_err(|_| {
                Error::Analysis("Processor cannot represent an exclusive end beyond u64::MAX".into())
            })?;
            code.push(r.start.offset..end.offset);
        }
        let image = Arc::new(source::SnapshotSource(memory.clone()));
        let mut program = Program::from_mapped_read(name, metadata, language.as_deref(), image, code, entry)
            .map_err(failure)?;
        let entry = program.entry_address();
        let manager = &program.architecture().manager;
        let code_space = manager.get_default_code_space()
            .ok_or_else(|| Error::Analysis("Missing code space".into()))?.get_name().to_owned();
        let data_space = manager.get_default_data_space().map(|space| (space.get_name().to_owned(), space.get_word_size()));
        Ok(Self { program, memory, entry, code_space, data_space })
    }

    pub fn effects(&self, address: u64) -> Result<Vec<Effect>> {
        let (_, pcode) = self.verified_instruction(address)?;
        Ok(pcode.operations.into_iter().map(Into::into).collect())
    }

    pub fn decompile_mapped(&mut self, address: u64) -> Result<Decompiled> {
        self.require_code(address)?;
        let mut result = self.program.decompile_with_origins(address).map_err(failure)?;
        let mut verified = std::collections::BTreeMap::new();
        result.origins.retain_mut(|origin| {
            origin.addresses.retain(|&address| {
                *verified.entry(address).or_insert_with(|| self.verified_instruction(address).is_ok())
            });
            !origin.addresses.is_empty() && origin.start < origin.end && result.text.get(origin.start..origin.end).is_some()
        });
        Ok(result)
    }

    fn require_code(&self, address: u64) -> Result<()> {
        let at = Address::va(address);
        self.memory.file_offset(at)?;
        let regions = self.memory.regions();
        let index = regions.partition_point(|r| r.start <= at);
        if !regions[..index].last().is_some_and(|r| r.execute && r.offset(at).is_some()) {
            return Err(Error::Analysis(format!("Not an executable region at {address:#x}")));
        }
        Ok(())
    }

    fn verified_instruction(&self, address: u64) -> Result<(DecodedInstruction, InstructionPcode)> {
        self.require_code(address)?;
        let instruction = self.program.disassemble(address, 1).map_err(failure)?.pop()
            .ok_or_else(|| Error::Analysis("Missing instruction".into()))?;
        let mut bytes = vec![0; instruction.length];
        self.memory.read(Address::va(address), &mut bytes)?;
        if bytes.is_empty() || instruction.bytes != bytes || instruction.address != address {
            return Err(Error::Analysis(format!("Image and decoder disagree at {address:#x}")));
        }
        let pcode = self.program.pcode(address, 1).map_err(failure)?.pop()
            .ok_or_else(|| Error::Analysis("Missing P-code".into()))?;
        if pcode.address != address || pcode.length < bytes.len() {
            return Err(Error::Analysis(format!("Inconsistent P-code at {address:#x}")));
        }
        if pcode.length > bytes.len() {
            // SLEIGH includes the delay-slot bytes in the P-code span, but not in assembly length.
            let shape = self.program.instruction_shape(address).map_err(failure)?;
            if shape.length as usize != bytes.len() || shape.delay_slot <= 0 ||
                pcode.length - bytes.len() < shape.delay_slot as usize
            {
                return Err(Error::Analysis(format!("Inconsistent delay slot at {address:#x}")));
            }
            self.require_code(Address::va(address).advance((pcode.length - 1) as u64)?.offset)?;
        }
        Ok((instruction, pcode))
    }
}

impl Analyzer for Decoder {
    fn language(&self) -> &str {
        self.program.language_id()
    }

    fn discover(&mut self) -> Result<()> {
        self.program.discover_functions().map_err(failure)
    }

    fn symbols(&self) -> Result<Vec<Symbol>> {
        let mut result = Vec::new();
        for function in self.program.functions().map_err(failure)? {
            result.push(Symbol {
                address: function.address, name: function.name,
                origin: format!("{:?}", function.source), is_function: true,
            });
        }
        for data in self.program.data_symbols().map_err(failure)? {
            result.push(Symbol { address: data.address, name: data.name, origin: "Data".into(), is_function: false });
        }
        result.sort_unstable_by_key(|symbol| symbol.address);
        Ok(result)
    }

    fn rename(&mut self, address: u64, name: &str) -> Result<()> {
        if !self.program.is_code_address(address) {
            return self.program.set_data_name(address, name).map_err(failure);
        }
        self.program.set_function_name(address, name).map_err(failure)?;

        // Program 2.1 updates the symbol table but leaves cached Funcdata names unchanged.
        let architecture = self.program.architecture();
        let table = architecture.symboltab_ref().map_err(failure)?;
        let space = architecture.manager.get_default_code_space()
            .ok_or_else(|| Error::Analysis("Missing code space".into()))?;
        let at = ghidra_decompiler::address::Address::new(space, address);
        let symbol = table.get_global_scope().and_then(|scope| table.scope_query_function(scope, &at))
            .ok_or_else(|| Error::Analysis(format!("Missing function at {address:#x}")))?;
        let resolved = table.symbol(symbol).get_name().to_owned();
        architecture.with_function(symbol, |function, _| {
            function.name.clone_from(&resolved);
            function.display_name = resolved;
            Ok(())
        }).map_err(failure)
    }

    fn instruction(&self, address: u64) -> Result<Instruction> {
        let (instruction, pcode) = self.verified_instruction(address)?;
        Ok(Instruction {
            address, bytes: instruction.bytes, mnemonic: instruction.mnemonic, operands: instruction.operands,
            operations: pcode.operations.iter().map(ToString::to_string).collect(),
            flow: flow::control_flow(&pcode.operations, &self.code_space),
        })
    }

    fn calls(&mut self) -> Result<Vec<Call>> {
        let calls = self.program.call_graph().map_err(failure)?;
        Ok(calls.into_iter().map(|e| Call { caller: e.caller, site: e.call_site, callee: e.callee }).collect())
    }

    fn decompile(&mut self, address: u64) -> Result<String> {
        self.require_code(address)?;
        self.program.decompile(address).map_err(failure)
    }
}
