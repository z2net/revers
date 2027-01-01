use anyhow::{Context, Result, ensure};
use project::Project;
use serde::{Deserialize, Serialize};

use crate::{Address, Query, Report, Row, RowFact, Space};

pub use memory::{BitOrder, Mapping, ProjectionRegion, ViewContents, ViewSource};

pub const PROJECTION_REPORT: &str = "projection";

/// Description of a request-local projection. No settings are written into the project.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectionRequest {
    pub source: ViewSource,
    pub regions: Vec<ProjectionRegion>,
}

impl ProjectionRequest {
    pub fn query(&self, at: Address, count: usize) -> Result<Query> {
        Ok(Query {
            kind: PROJECTION_REPORT.into(), at, filter: serde_json::to_string(self)?, count, skip: 0,
        })
    }

    pub fn from_query(query: &Query) -> Result<Self> {
        ensure!(query.kind == PROJECTION_REPORT, "Not a projection report");
        serde_json::from_str(&query.filter).context("Invalid memory projection parameters")
    }
}

fn format_address(address: Address) -> String {
    let space = match address.space {
        Space::File => "File".into(),
        Space::Virtual => "VA".into(),
        Space::Other(id) => format!("Space({id})"),
    };
    format!("{space}:{:#x}", address.offset)
}

pub(crate) fn report(project: &Project, query: &Query) -> Result<Report> {
    let ProjectionRequest { source, regions } = ProjectionRequest::from_query(query)?;
    let snapshot = project.snapshot();
    let image = snapshot.value();
    let view = memory::ProjectedMemory::new(image.memory.as_ref(), image.file(), source, regions)?;
    ensure!(view.description_at(query.at).is_some(), "The address is outside the configured projection");
    let mut at = query.at.advance(query.skip as u64).ok();
    let mut report = Report::default();
    for _ in 0..query.count {
        let Some(address) = at else { break };
        let Some(region) = view.description_at(address) else {
            at = None;
            break;
        };
        let origin = match source { ViewSource::Original => "Original", ViewSource::Working => "Working" };
        let row = match view.inspect(address) {
            Ok(value) => {
                let bit = value.bit.map_or_else(String::new, |bit| format!(" bit {bit} (LSB = 0)"));
                let backing = value.file_offset.map_or_else(|| "No file backing".into(), |offset| {
                    format_address(Address::file(offset))
                });
                let note = if value.zero_from_projection { " · Zero from bit projection" } else { "" };
                let detail = format!("{origin} · {} · {}{bit} · {backing}{note}", region.name,
                    format_address(value.address));
                let label = if value.bit.is_some() { value.value.to_string() } else { format!("{:02X}", value.value) };
                Row::new(Some(address), label, detail).to(Some(value.address))
                    .fact(RowFact::Projection { value: value.value, file_offset: value.file_offset,
                        bit: value.bit, zero_from_projection: value.zero_from_projection })
            }
            Err(error) => {
                let state = if matches!(error, memory::ProjectionError::Uninitialized(_)) {
                    "Uninitialized"
                } else {
                    "Unavailable"
                };
                Row::new(Some(address), state, format!("{origin} · {} · {error}", region.name))
            }
        };
        report.rows.push(row);
        at = address.advance(1).ok();
    }
    if at.is_some_and(|address| view.description_at(address).is_some()) {
        report.next = Some(query.skip + query.count);
    }
    Ok(report)
}
