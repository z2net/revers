use std::fmt::Write as _;
use std::io;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use revers_api::{Address, Answer, Document, HEX_ROW_BYTES, Query, Registry, Space, Version, parse_bytes};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, MetaObject, RequestId, Tool, ToolAnnotations};
use rmcp::transport::async_rw::DEFAULT_MAX_LINE_LENGTH;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(super) const SNAPSHOT: &str = "analysis_snapshot";
pub(super) const REPORT: &str = "analysis_report";
pub(super) const BYTES: &str = "analysis_bytes";
pub(super) const MAX_FRAME: usize = DEFAULT_MAX_LINE_LENGTH;
const MIN_ROW_LENGTH: usize = r#"{"at":null,"target":null,"label":"","detail":""}"#.len();
const MAX_ROWS: usize = MAX_FRAME / MIN_ROW_LENGTH;
const MAX_BYTES: usize = MAX_FRAME / 3;
const PUBLISHED_REPORTS: &[&str] = &[
    "blocks", "calls", "changes", "decompile", "discover", "effects", "exports", "find", "find_hex", "functions",
    "hex", "imports", "listing", "notes", "original", "overview", "pcode", "regions", "relocations", "sections",
    "strings", "symbols", "xrefs",
];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct WireAddress {
    space: String,
    offset: String,
}

impl From<Address> for WireAddress {
    fn from(address: Address) -> Self {
        let space = match address.space {
            Space::File => "file".into(),
            Space::Virtual => "virtual".into(),
            Space::Other(id) => format!("space:{id}"),
        };
        Self { space, offset: format!("{:#x}", address.offset) }
    }
}

impl TryFrom<WireAddress> for Address {
    type Error = anyhow::Error;

    fn try_from(address: WireAddress) -> Result<Self> {
        let space = match address.space.as_str() {
            "file" => Space::File,
            "virtual" => Space::Virtual,
            other => {
                let id = other.strip_prefix("space:").context("Unknown address space")?;
                ensure!(!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()), "Invalid address space ID");
                Space::Other(id.parse()?)
            }
        };
        let offset = address.offset.as_str();
        let digits = offset.strip_prefix("0x").or_else(|| offset.strip_prefix("0X")).unwrap_or(offset);
        ensure!((1..=16).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Expected one to sixteen hexadecimal address digits");
        Ok(Address { space, offset: u64::from_str_radix(digits, 16)? })
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ReportInput {
    Start(ReportArgs),
    Continue(Continuation),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReportArgs {
    kind: String,
    rows: usize,
    address: Option<WireAddress>,
    #[serde(default)]
    filter: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Continuation {
    cursor: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: Version,
    query: Query,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ByteArgs {
    address: WireAddress,
    byte_count: usize,
    source: ByteSource,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ByteSource {
    Original,
    Working,
}

pub(super) struct Operation {
    pub query: Query,
    bytes: Option<usize>,
}

pub(super) fn definitions() -> Vec<Tool> {
    let address = json!({
        "type":"object", "additionalProperties": false, "required":["space", "offset"],
        "properties":{
            "space":{"type":"string", "pattern":"^(file|virtual|space:[0-9]+)$"},
            "offset":{"type":"string", "pattern":"^(0[xX])?[0-9A-Fa-f]{1,16}$"}
        }
    });
    let kinds: Vec<_> = Registry::standard().names().filter(|name| PUBLISHED_REPORTS.contains(name)).collect();
    [
        (SNAPSHOT, "Identify the saved binary snapshot and return its overview.",
            json!({"type":"object", "additionalProperties":false})),
        (REPORT, "Read one static analysis report page, or continue with the previous cursor.",
            json!({
                "type":"object",
                "oneOf":[
                    {"required":["kind", "rows"], "additionalProperties":false,
                     "properties":{
                         "kind":{"type":"string", "enum": kinds},
                         "address":address,
                         "filter":{"type":"string"},
                         "rows":{"type":"integer", "minimum":1, "maximum":MAX_ROWS}
                     }},
                    {"required":["cursor"], "additionalProperties":false,
                     "properties":{"cursor":{"type":"string"}}}
                ]
            })),
        (BYTES, "Read an exact byte range from the original or working snapshot with typed addresses.",
            json!({"type":"object", "additionalProperties":false, "required":["address","byteCount","source"],
                "properties":{
                    "address":address,
                    "byteCount":{"type":"integer", "minimum":1, "maximum":MAX_BYTES},
                    "source":{"type":"string", "enum":["original","working"]}
                }
            })),
    ].into_iter().map(|(name, description, schema)| {
        Tool::new(name, description, schema.as_object().expect("tool object schema").clone())
            .with_annotations(ToolAnnotations::new().read_only(true).destructive(false).idempotent(true).open_world(false))
    }).collect()
}

pub(super) fn request(name: &str, arguments: Option<JsonObject>, document: &Document) -> Result<Operation> {
    let arguments = Value::Object(arguments.unwrap_or_default());
    let (query, bytes) = match name {
        SNAPSHOT => {
            ensure!(arguments.as_object().is_some_and(JsonObject::is_empty), "analysis_snapshot takes no arguments");
            let query = Query {
                kind: "overview".into(), at: document.entry(), filter: String::new(), count: MAX_ROWS, skip: 0,
            };
            (query, None)
        }
        REPORT => {
            let query = match serde_json::from_value::<ReportInput>(arguments).context("Invalid report arguments")? {
                ReportInput::Start(args) => Query {
                    kind: args.kind,
                    at: args.address.map(Address::try_from).transpose()?.unwrap_or_else(|| document.entry()),
                    filter: args.filter, count: args.rows, skip: 0,
                },
                ReportInput::Continue(args) => {
                    let cursor: Cursor = serde_json::from_str(&args.cursor).context("Invalid report cursor")?;
                    ensure!(cursor.version == document.version(), "Cursor belongs to a different snapshot");
                    cursor.query
                }
            };
            ensure!((1..=MAX_ROWS).contains(&query.count), "Page size must be from 1 to {MAX_ROWS} rows");
            ensure!(PUBLISHED_REPORTS.contains(&query.kind.as_str()) &&
                Registry::standard().names().any(|name| name == query.kind), "Unknown or unpublished analysis report");
            if matches!(query.kind.as_str(), "listing" | "pcode" | "effects" | "decompile" | "xrefs" | "blocks") {
                query.va()?;
            }
            if matches!(query.kind.as_str(), "find" | "find_hex") {
                ensure!(!query.filter.is_empty(), "Enter a search value");
                if query.kind == "find_hex" {
                    parse_bytes(&query.filter)?;
                }
            }
            (query, None)
        }
        BYTES => {
            let args: ByteArgs = serde_json::from_value(arguments).context("Invalid byte range arguments")?;
            ensure!((1..=MAX_BYTES).contains(&args.byte_count), "Byte count must be from 1 to {MAX_BYTES}");
            let at = Address::try_from(args.address)?;
            at.advance((args.byte_count - 1) as u64)?;
            let kind = match args.source { ByteSource::Original => "original", ByteSource::Working => "hex" };
            let query = Query { kind: kind.into(), at, filter: String::new(), count: args.byte_count.div_ceil(HEX_ROW_BYTES),
                skip: 0 };
            (query, Some(args.byte_count))
        }
        _ => anyhow::bail!("Unknown analysis tool"),
    };
    query.skip.checked_add(query.count).context("Page range overflow")?;
    Ok(Operation { query, bytes })
}

impl Operation {
    pub fn output(&self, mut answer: Answer, document: &Document, fingerprint: &str) -> Result<Value> {
        if let Some(mut remaining) = self.bytes {
            for row in &mut answer.report.rows {
                let mut bytes = parse_bytes(&row.label)?;
                bytes.truncate(remaining);
                remaining -= bytes.len();
                if bytes.len() < HEX_ROW_BYTES {
                    row.label.clear();
                    row.detail.clear();
                    for (index, byte) in bytes.into_iter().enumerate() {
                        if index != 0 { row.label.push(' '); }
                        write!(row.label, "{byte:02X}")?;
                        row.detail.push(if byte.is_ascii_graphic() { byte as char } else { '.' });
                    }
                }
            }
            ensure!(remaining == 0, "The entire byte range is unavailable in this address space and source");
            answer.report.next = None;
        }
        let query = answer.query;
        let next = answer.report.next.map(|skip| serde_json::to_string(&Cursor {
            version: answer.version, query: Query { skip, ..query.clone() },
        })).transpose()?;
        let path = document.path();
        let rows: Vec<_> = answer.report.rows.into_iter().map(|row| json!({
            "at":row.at.map(WireAddress::from), "target":row.target.map(WireAddress::from),
            "label":redact(&row.label, path), "detail":redact(&row.detail, path)
        })).collect();
        Ok(json!({
            "snapshot":{"instance":answer.version.instance, "revision":answer.version.revision.to_string(),
                "originalDigest":document.original_digest(), "fingerprint":fingerprint, "hasPatches":document.has_patches()},
            "kind":query.kind, "address":WireAddress::from(query.at), "byteCount":self.bytes,
            "source":self.bytes.map(|_| if query.kind == "original" { "original" } else { "working" }),
            "rows":rows, "text":redact(&answer.report.text, path),
            "diagnostic":answer.report.diagnostic.map(|text| redact(&text, path)), "nextCursor":next
        }))
    }
}

pub(super) fn redact(text: &str, path: &Path) -> String {
    let path = path.to_string_lossy();
    if path.is_empty() {
        return text.to_owned();
    }
    let mut redacted = text.replace(path.as_ref(), "<selected binary>");
    if let Some(short) = path.strip_prefix(r"\\?\") {
        redacted = redacted.replace(short, "<selected binary>");
        if let Some(unc) = short.strip_prefix(r"UNC\") {
            redacted = redacted.replace(&format!(r"\\{unc}"), "<selected binary>");
        }
    }
    redacted
}

struct Budget(usize);

impl io::Write for Budget {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 = self.0.checked_sub(bytes.len()).ok_or_else(|| io::Error::other("MCP response too large"))?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn limit(mut result: CallToolResult, id: &RequestId, meta: Option<MetaObject>) -> CallToolResult {
    #[derive(Serialize)]
    struct Response<'a> {
        jsonrpc: &'static str,
        id: &'a RequestId,
        result: &'a CallToolResult,
    }
    result.meta = meta;
    let response = Response { jsonrpc: "2.0", id, result: &result };
    if serde_json::to_writer(Budget(MAX_FRAME - 1), &response).is_err() {
        let message = "MCP response exceeds the frame budget. Request a smaller page.";
        let mut too_large = CallToolResult::error(vec![ContentBlock::text(message)]);
        too_large.meta = result.meta;
        return too_large;
    }
    result
}
