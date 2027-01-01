use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Symbol {
    pub address: u64,
    pub name: String,
    pub origin: String,
    pub is_function: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub caller: u64,
    pub site: u64,
    pub callee: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Flow {
    Next,
    Branch { target: Option<u64>, conditional: bool },
    Call(Option<u64>),
    Return,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Instruction {
    pub address: u64,
    pub bytes: Vec<u8>,
    pub mnemonic: String,
    pub operands: String,
    pub operations: Vec<String>,
    pub flow: Flow,
}

/// A session belongs to the analysis worker that created it.
pub trait Analyzer {
    fn language(&self) -> &str;
    fn discover(&mut self) -> Result<()>;
    fn symbols(&self) -> Result<Vec<Symbol>>;
    fn rename(&mut self, address: u64, name: &str) -> Result<()>;
    fn instruction(&self, address: u64) -> Result<Instruction>;
    fn calls(&mut self) -> Result<Vec<Call>>;
    fn decompile(&mut self, address: u64) -> Result<String>;
}
