use std::borrow::Cow;
use std::sync::Arc;

use anyhow::Result;
use revers_api::{Document, WorkerProcess};
use rmcp::handler::server::common::reject_cursor;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ErrorCode, ErrorData, Implementation,
    ListToolsResult, MetaObject, PaginatedRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::ServerHandler;
use tokio::sync::Semaphore;

use crate::tools::{self, BYTES, MAX_FRAME, REPORT, SNAPSHOT};

pub(super) struct Server {
    document: Arc<Document>,
    fingerprint: Arc<str>,
    available: Arc<Semaphore>,
}

impl Server {
    pub fn new(document: Document) -> Result<Self> {
        let fingerprint = document.snapshot_fingerprint()?.into();
        Ok(Self { document: Arc::new(document), fingerprint, available: Arc::new(Semaphore::new(1)) })
    }

    async fn execute(&self, operation: tools::Operation, context: &RequestContext<RoleServer>) -> Result<CallToolResult> {
        let permit = self.available.clone().try_acquire_owned()
            .map_err(|_| anyhow::anyhow!("An analysis is already running. Retry after it completes or is cancelled."))?;
        let process = Arc::new(WorkerProcess::new());
        let _cancel_on_drop = CancelWorker(process.clone());
        let document = self.document.clone();
        let fingerprint = self.fingerprint.clone();
        let id = context.id.clone();
        let meta = response_meta(context);
        let job = document.job(operation.query.clone());
        let task = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let answer = process.run_with_output_limit(job, MAX_FRAME as u64)?;
            let value = operation.output(answer, &document, &fingerprint)?;
            Ok(tools::limit(CallToolResult::structured(value), &id, meta))
        });
        tokio::select! {
            biased;
            _ = context.ct.cancelled() => anyhow::bail!("Analysis cancelled"),
            result = task => result?,
        }
    }
}

struct CancelWorker(Arc<WorkerProcess>);

impl Drop for CancelWorker {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn identity() -> Implementation {
    Implementation::new("revers", env!("CARGO_PKG_VERSION"))
}

fn response_meta(context: &RequestContext<RoleServer>) -> Option<MetaObject> {
    (context.protocol_version() == Some(ProtocolVersion::V_2026_07_28)).then(|| {
        let mut meta = MetaObject::default();
        meta.insert("io.modelcontextprotocol/serverInfo".into(),
            serde_json::to_value(identity()).expect("server identity serialization"));
        meta
    })
}

impl ServerHandler for Server {
    fn supported_protocol_versions(&self) -> Cow<'static, [ProtocolVersion]> {
        Cow::Borrowed(&[ProtocolVersion::V_2026_07_28, ProtocolVersion::V_2025_11_25])
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(identity())
            .with_instructions("Read the binary snapshot selected at server startup. Restart after saving changes.")
    }

    async fn list_tools(&self, request: Option<PaginatedRequestParams>, context: RequestContext<RoleServer>)
        -> Result<ListToolsResult, ErrorData>
    {
        reject_cursor(request.as_ref())?;
        let mut result = ListToolsResult::with_all_items(tools::definitions());
        result.meta = response_meta(&context);
        Ok(result)
    }

    async fn call_tool(&self, request: CallToolRequestParams, context: RequestContext<RoleServer>)
        -> Result<CallToolResponse, ErrorData>
    {
        if !matches!(request.name.as_ref(), SNAPSHOT | REPORT | BYTES) {
            return Err(ErrorData::new(ErrorCode::METHOD_NOT_FOUND, "Unknown analysis tool", None));
        }
        let result = if request.input_responses.is_some() || request.request_state.is_some() {
            Err(anyhow::anyhow!("This tool does not request additional client input"))
        } else {
            match tools::request(request.name.as_ref(), request.arguments, &self.document) {
                Ok(operation) => self.execute(operation, &context).await,
                Err(error) => Err(error),
            }
        };
        Ok(result.unwrap_or_else(|error| {
            let message = tools::redact(&format!("{error:#}"), self.document.path());
            tools::limit(CallToolResult::error(vec![ContentBlock::text(message)]), &context.id, response_meta(&context))
        }).into())
    }
}
