mod protocol;
mod tools;

use std::path::Path;

use anyhow::{Context, Result};
use revers_api::Document;
use rmcp::{ServiceExt, service::ServerInitializeError};

/// Serve the saved analysis snapshot over the current process's standard streams.
pub fn serve(path: &Path) -> Result<()> {
    let document = Document::open(path, None).map_err(|error| {
        let canonical = path.canonicalize().ok();
        let message = tools::redact(&format!("{error:#}"), canonical.as_deref().unwrap_or(path));
        anyhow::anyhow!("{message}")
    }).context("Cannot open the binary and saved analysis snapshot")?;
    let server = protocol::Server::new(document)?;
    tokio::runtime::Builder::new_current_thread().enable_all().build()?.block_on(async {
        match server.serve(rmcp::transport::stdio()).await {
            Ok(service) => {
                service.waiting().await?;
                Ok(())
            }
            Err(ServerInitializeError::ConnectionClosed(_)) => Ok(()),
            Err(error) => Err(anyhow::anyhow!("MCP session initialization failed ({})", error_kind(&error))),
        }
    })
}

fn error_kind(error: &ServerInitializeError) -> &str {
    match error {
        ServerInitializeError::ExpectedInitializeRequest(_) => "expected an initialization or discovery request",
        ServerInitializeError::InitializeFailed(_) => "server initialization was rejected",
        ServerInitializeError::TransportError { .. } => "transport error",
        _ => "connection ended",
    }
}
