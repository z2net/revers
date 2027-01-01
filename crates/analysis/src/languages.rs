use std::sync::OnceLock;

use contracts::{Error, Result};
use ghidra_decompiler::sleigh_arch::LanguageRegistry;

#[derive(Debug)]
pub struct RawLanguage {
    pub id: String,
    pub processor: String,
    pub bits: i32,
    pub variant: String,
    pub description: String,
    pub deprecated: bool,
    pub data_big_endian: bool,
    pub mixed_endian: bool,
    pub sla: String,
    pub has_sla: bool,
    pub processor_spec: String,
    pub has_processor_spec: bool,
    pub compilers: Vec<RawCompiler>,
}

#[derive(Debug)]
pub struct RawCompiler {
    pub id: String,
    pub name: String,
    pub spec: String,
    pub has_spec: bool,
}

fn registry() -> &'static LanguageRegistry {
    static REGISTRY: OnceLock<LanguageRegistry> = OnceLock::new();
    REGISTRY.get_or_init(LanguageRegistry::embedded)
}

pub fn embedded_languages() -> &'static [RawLanguage] {
    static LANGUAGES: OnceLock<Vec<RawLanguage>> = OnceLock::new();
    LANGUAGES.get_or_init(|| {
        let registry = registry();
        let mut languages: Vec<_> = registry.get_descriptions().iter().map(|language| RawLanguage {
            id: language.get_id().to_owned(),
            processor: language.get_processor().to_owned(),
            bits: language.get_size(),
            variant: language.get_variant().to_owned(),
            description: language.get_description().to_owned(),
            deprecated: language.is_deprecated(),
            data_big_endian: language.is_big_endian(),
            mixed_endian: language.get_id().split(':').nth(1) == Some("LEBE"),
            sla: language.get_sla_file().to_owned(),
            has_sla: registry.has_file(language.get_sla_file()),
            processor_spec: language.get_processor_spec().to_owned(),
            has_processor_spec: registry.has_file(language.get_processor_spec()),
            compilers: language.get_compilers().iter().map(|compiler| RawCompiler {
                id: compiler.get_id().to_owned(),
                name: compiler.get_name().to_owned(),
                spec: compiler.get_spec().to_owned(),
                has_spec: registry.has_file(compiler.get_spec()),
            }).collect(),
        }).collect();
        languages.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        languages
    })
}

pub(super) fn raw_pair(request: &str) -> Result<String> {
    let (id, compiler_id) = if request.splitn(5, ':').count() == 5 {
        let (id, compiler) = request.rsplit_once(':').expect("has compiler separator");
        (id, Some(compiler))
    } else {
        (request, None)
    };
    let registry = registry();
    let language = registry.get_descriptions().iter().find(|language| language.get_id() == id)
        .ok_or_else(|| Error::Analysis(format!("Unknown SLEIGH language {id:?}")))?;
    let compiler = match compiler_id {
        Some(compiler) => language.get_compiler_exact(compiler)
            .ok_or_else(|| Error::Analysis(format!("Unknown compiler {compiler:?} for {id}")))?,
        // Old projects store four segments. Keep the port's original automatic choice.
        None => language.get_compiler("default").map_err(super::failure)?,
    };
    for (kind, file) in [("SLA", language.get_sla_file()), ("processor", language.get_processor_spec()),
        ("compiler", compiler.get_spec())]
    {
        if !registry.has_file(file) {
            return Err(Error::Analysis(format!("Missing {kind} specification {file} for {request}")));
        }
    }
    if id.split(':').nth(1) == Some("LEBE") {
        return Err(Error::Analysis(format!("Mixed-endian instruction and data decoding is unavailable for {request}")));
    }
    Ok(format!("{id}:{}", compiler.get_id()))
}
