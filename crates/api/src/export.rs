use std::borrow::Cow;
use std::fs::{File, canonicalize};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result, ensure};
use project::{Image, Record};
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use tempfile::NamedTempFile;
use uuid::Uuid;

use crate::{Address, Answer, Document, PROJECTION_REPORT, ProjectionRequest, Query, Report, Row, Space, Version,
    ViewSource};

pub const SARIF_SCHEMA: &str =
    "https://docs.oasis-open.org/sarif/sarif/v2.1.0/errata01/os/schemas/sarif-schema-2.1.0.json";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportStamp {
    pub version: Version,
    pub debug_generation: Option<Uuid>,
}

impl ExportStamp {
    pub fn capture(document: &Document) -> Self {
        Self { version: document.version(), debug_generation: document.debug_generation() }
    }

    pub fn verify(&self, document: &Document) -> Result<()> {
        ensure!(self == &Self::capture(document), "The analysis snapshot changed. Start export again.");
        Ok(())
    }
}

pub struct ExportSnapshot {
    stamp: ExportStamp,
    path: PathBuf,
    digest: String,
    image: Image,
    debug_path: Option<PathBuf>,
    record: Record,
    debug_digest: Option<String>,
}

pub enum ExportContent {
    Binary(ViewSource),
    Page(Answer),
    Observations,
}

pub struct PreparedExport {
    stamp: ExportStamp,
    binary: PathBuf,
    destination: PathBuf,
    temporary: NamedTempFile,
    source_state: (u64, SystemTime),
    directory: same_file::Handle,
}

impl ExportSnapshot {
    pub(crate) fn new(document: &Document, image: Image, record: Record, debug_path: Option<PathBuf>,
        debug_digest: Option<String>,
    ) -> Self {
        Self { stamp: ExportStamp::capture(document), path: document.path().into(),
            digest: document.original_digest().into(), image, record, debug_path, debug_digest }
    }

    fn verify_binary(&self) -> Result<(u64, SystemTime)> {
        let mut hash = blake3::Hasher::new();
        let mut file = File::open(&self.path).context("Cannot read the selected binary")?;
        let metadata = file.metadata()?;
        let before = (metadata.len(), metadata.modified()?);
        hash.update_reader(&mut file)?;
        ensure!(hash.finalize().to_hex().as_str() == self.digest, "Source binary changed on disk");
        ensure!(source_state(&self.path)? == before, "Source binary changed while exporting");
        Ok(before)
    }

    pub fn prepare(self, destination: &Path, content: ExportContent) -> Result<PreparedExport> {
        if let ExportContent::Page(answer) = &content {
            ensure!(answer.version == self.stamp.version && answer.debug_generation == self.stamp.debug_generation,
                "The report belongs to a different analysis snapshot");
        }
        let destination = export_path(&self.path, destination)?;
        let parent = destination.parent().context("Missing export directory")?;
        let directory = same_file::Handle::from_path(parent)?;
        self.verify_binary()?;
        let mut temporary = NamedTempFile::new_in(parent)?;
        {
            let mut writer = BufWriter::new(temporary.as_file_mut());
            match content {
                ExportContent::Binary(source) => {
                    let original;
                    let working = self.image.file();
                    let bytes = if source == ViewSource::Original {
                        original = working.original();
                        &original
                    } else { working };
                    for chunk in bytes.chunks() {
                        writer.write_all(chunk)?;
                    }
                }
                ExportContent::Page(answer) => self.write_page(&mut writer, &answer.query, &answer.report)?,
                ExportContent::Observations => self.write_sarif(&mut writer)?,
            }
            writer.flush()?;
        }
        temporary.as_file().sync_all()?;
        let source_state = self.verify_binary()?;
        Ok(PreparedExport { stamp: self.stamp, binary: self.path, destination, temporary, source_state, directory })
    }

    fn identity(&self) -> Result<Value> {
        Ok(json!({"instance":self.stamp.version.instance, "revision":self.stamp.version.revision.to_string(),
            "original_blake3":self.digest, "snapshot_fingerprint":fingerprint(&self.record, self.debug_digest.as_deref())?,
            "debug_generation":self.stamp.debug_generation,
            "selected_file_start":format!("{:#x}", self.image.file_range().start),
            "selected_file_end_exclusive":format!("{:#x}", self.image.file_range().end)}))
    }

    fn write_page(&self, writer: impl Write, query: &Query, report: &Report) -> Result<()> {
        #[derive(Serialize)]
        struct Page<'a> {
            format: &'static str,
            snapshot: Value,
            query: Value,
            units: Value,
            scope: Value,
            rows: Rows<'a>,
            text: Cow<'a, str>,
            text_origins: Origins<'a>,
            diagnostic: Option<Cow<'a, str>>,
        }
        let text = redact(&report.text, self.debug_path.as_deref());
        let text_changed = text != report.text;
        let projection = if query.kind == PROJECTION_REPORT {
            Some(export_value(serde_json::to_value(ProjectionRequest::from_query(query)?)?, self.debug_path.as_deref()))
        } else { None };
        let page = Page {
            format: "revers-report-v1", snapshot: self.identity()?,
            query: json!({"kind":query.kind,"at":address(query.at),"filter":projection.is_none().then(||
                redact(&query.filter, self.debug_path.as_deref())), "projection":projection}),
            units: json!({"address":"bytes","file_offset":"bytes","page":"rows","text_origins":"UTF-8 bytes",
                "source_line":"one-based","projection_bit":"LSB = 0"}),
            scope: json!({"first_row":(query.skip as u128 + 1).to_string(),"requested_rows":query.count.to_string(),
                "returned_rows":report.rows.len().to_string(),"next_skip":report.next.map(|next| next.to_string()),
                "has_preceding_rows":query.skip != 0,
                "incomplete":query.skip != 0 || report.next.is_some() || report.diagnostic.is_some() || text_changed,
                "redacted_text_origins":text_changed}),
            rows: Rows(&report.rows, self.debug_path.as_deref()), text,
            text_origins: Origins(if text_changed { &[] } else { &report.text_origins }),
            diagnostic: report.diagnostic.as_deref().map(|message| redact(message, self.debug_path.as_deref())),
        };
        serde_json::to_writer(writer, &page)?;
        Ok(())
    }

    fn write_sarif(&self, writer: impl Write) -> Result<()> {
        #[derive(Serialize)]
        struct Log<'a> {
            #[serde(rename = "$schema")]
            schema: &'static str,
            version: &'static str,
            runs: [Run<'a>; 1],
        }
        #[derive(Serialize)]
        struct Run<'a> {
            tool: Value,
            artifacts: [Value; 1],
            results: Observations<'a>,
            properties: Value,
        }
        let name = self.path.file_name().context("Source binary filename is missing")?.to_string_lossy();
        let mut uri = String::new();
        for byte in name.bytes() {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
                uri.push(byte as char);
            } else {
                std::fmt::Write::write_fmt(&mut uri, format_args!("%{byte:02X}"))?;
            }
        }
        let run = Run {
            tool: json!({"driver":{"name":"revers","version":env!("CARGO_PKG_VERSION")}}),
            artifacts: [json!({"location":{"uri":uri},"hashes":{"blake3":self.digest}})],
            results: Observations(self), properties: self.identity()?,
        };
        serde_json::to_writer(writer, &Log { schema: SARIF_SCHEMA, version: "2.1.0", runs: [run] })?;
        Ok(())
    }
}

pub(crate) fn fingerprint(record: &Record, debug_digest: Option<&str>) -> Result<String> {
    let mut hash = blake3::Hasher::new();
    serde_json::to_writer(&mut hash, record)?;
    let fingerprint = hash.finalize().to_hex();
    if let Some(debug_digest) = debug_digest {
        let mut hash = blake3::Hasher::new();
        hash.update(b"revers:pdb:");
        hash.update(fingerprint.as_bytes());
        hash.update(debug_digest.as_bytes());
        return Ok(hash.finalize().to_hex().to_string());
    }
    Ok(fingerprint.to_string())
}

impl PreparedExport {
    pub fn publish(self, document: &Document) -> Result<PathBuf> {
        self.stamp.verify(document)?;
        ensure!(source_state(&self.binary)? == self.source_state, "Source binary changed while exporting");
        ensure!(export_path(&self.binary, &self.destination)? == self.destination, "Export directory changed");
        let parent = self.destination.parent().context("Missing export directory")?;
        ensure!(same_file::Handle::from_path(parent)? == self.directory, "Export directory changed");
        self.temporary.persist_noclobber(&self.destination).context("Cannot publish export at the new path")?;
        Ok(self.destination)
    }
}

fn source_state(path: &Path) -> Result<(u64, SystemTime)> {
    let metadata = path.metadata().context("Cannot inspect the selected binary")?;
    Ok((metadata.len(), metadata.modified()?))
}

fn export_path(binary: &Path, requested: &Path) -> Result<PathBuf> {
    let name = requested.file_name().context("Choose a new export filename")?;
    let parent = requested.parent().context("Choose an export directory")?;
    let destination = canonicalize(if parent.as_os_str().is_empty() { Path::new(".") } else { parent })?.join(name);
    let name_text = name.to_string_lossy();
    #[cfg(windows)]
    ensure!(!name_text.ends_with(['.', ' ']) && !name_text.contains(':'), "Choose a regular export filename");
    let original_name = binary.file_name().context("Source binary filename is missing")?.to_string_lossy();
    let same_name = |left: &str, right: &str| {
        if cfg!(windows) { left.to_uppercase() == right.to_uppercase() } else { left == right }
    };
    let target_dir = destination.parent().context("Missing export directory")?;
    let source_dir = binary.parent().context("Missing source directory")?;
    if same_file::is_same_file(target_dir, source_dir)? {
        ensure!(!["", ".revers.json", ".revers.json.lock"].iter().any(|suffix| {
            same_name(&name_text, &format!("{original_name}{suffix}"))
        }), "Export destination is reserved for the source binary or its project");
    }
    match destination.symlink_metadata() {
        Ok(_) => anyhow::bail!("Export destination already exists"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(destination),
        Err(error) => Err(error).context("Cannot inspect the export destination"),
    }
}

fn address(at: Address) -> Value {
    let space = match at.space {
        Space::File => "file".to_owned(),
        Space::Virtual => "virtual".to_owned(),
        Space::Other(id) => format!("space:{id}"),
    };
    json!({"space":space,"offset":format!("{:#x}", at.offset)})
}

fn export_value(value: Value, debug_path: Option<&Path>) -> Value {
    match value {
        Value::Number(number) => Value::String(number.to_string()),
        Value::String(text) => Value::String(redact(&text, debug_path).into_owned()),
        Value::Array(values) => Value::Array(values.into_iter().map(|value| export_value(value, debug_path)).collect()),
        Value::Object(values) => Value::Object(values.into_iter()
            .map(|(key, value)| (key, export_value(value, debug_path))).collect()),
        other => other,
    }
}

fn redact<'a>(text: &'a str, path: Option<&Path>) -> Cow<'a, str> {
    let Some(path) = path else { return Cow::Borrowed(text) };
    let path = path.to_string_lossy();
    let plain = path.strip_prefix(r"\\?\").unwrap_or(&path);
    if text.contains(path.as_ref()) || text.contains(plain) {
        Cow::Owned(text.replace(path.as_ref(), "<selected PDB>").replace(plain, "<selected PDB>"))
    } else {
        Cow::Borrowed(text)
    }
}

struct Rows<'a>(&'a [Row], Option<&'a Path>);

impl Serialize for Rows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|row| json!({
            "at":row.at.map(address), "target":row.target.map(address),
            "label":redact(&row.label, self.1), "detail":redact(&row.detail, self.1),
            "source":row.source.as_ref().map(|src| json!({"path":redact(&src.path.to_string_lossy(), self.1),"line":src.line})),
            "fact":row.fact.as_ref().map(|fact| export_value(serde_json::to_value(fact)
                .expect("serializable row fact"), self.1))
        })))
    }
}

struct Origins<'a>(&'a [crate::TextOrigin]);

impl Serialize for Origins<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(|span| json!({
            "start":span.start, "end":span.end, "addresses":span.addresses.iter().copied().map(address).collect::<Vec<_>>()
        })))
    }
}

struct Observations<'a>(&'a ExportSnapshot);

impl Serialize for Observations<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let image = &self.0.image;
        serializer.collect_seq(image.edits.notes.iter().map(|(&at, note)| {
            let at = Address::va(at);
            let path = self.0.debug_path.as_deref();
            let mut result = json!({"kind":"informational","level":"none","message":{"text":if note.comment.is_empty() {
                if note.name.is_empty() { "User annotation".into() } else { redact(&note.name, path) }
            } else { redact(&note.comment, path) }},"properties":{
                "origin":"user-annotation","address":address(at),"name":redact(&note.name,path),
                "type":redact(&note.type_name,path),"bookmark":note.bookmark
            }});
            if let Ok(offset) = image.memory.file_offset(at) {
                let location = json!({"physicalLocation":{"artifactLocation":{"index":0},
                    "region":{"byteOffset":offset,"byteLength":1}}});
                result["locations"] = json!([location]);
            }
            result
        }))
    }
}
