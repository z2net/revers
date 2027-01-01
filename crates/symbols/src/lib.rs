mod dwarf;
mod object_facts;
mod pdb_data;
mod pdb_types;

pub use object_facts::{Native, RelocationFact, SectionFact};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DebugQuery {
    Symbols,
    Types,
    Lines,
}

#[derive(Default)]
pub struct DebugFacts {
    pub symbols: Vec<SymbolFact>,
    pub types: Vec<TypeFact>,
    pub lines: Vec<SourceLine>,
}

#[derive(Clone, Debug)]
pub struct SymbolFact {
    pub original: String,
    pub display: String,
    pub kind: String,
    pub scope: String,
    pub origin: String,
    pub address: Option<u64>,
    pub section: Option<usize>,
    pub size: Option<u64>,
    pub type_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct TypeFact {
    pub id: String,
    pub name: String,
    pub original: Option<String>,
    pub kind: String,
    pub scope: String,
    pub size: Option<u64>,
    pub references: Vec<TypeReference>,
}

#[derive(Clone, Debug)]
pub struct TypeReference {
    pub name: String,
    pub target: String,
}

#[derive(Clone, Debug)]
pub struct SourceLine {
    pub start: u64,
    pub end: u64,
    pub path: std::sync::Arc<str>,
    pub line: u32,
    pub origin: &'static str,
}

pub fn display_name(original: &str) -> String {
    if original.starts_with('?')
        && let Ok(display) = msvc_demangler::demangle(original, msvc_demangler::DemangleFlags::llvm())
    {
        return display;
    }
    let rust_legacy = original.strip_suffix('E').and_then(|n| n.rsplit_once("17h"))
        .is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
    if (original.starts_with("_R") || original.starts_with("__R") || rust_legacy)
        && let Ok(symbol) = rustc_demangle::try_demangle(original)
    {
        return format!("{symbol:#}");
    }
    if let Ok(symbol) = cpp_demangle::Symbol::new(original.as_bytes()) && let Ok(display) = symbol.demangle() {
        return display;
    }
    original.into()
}
