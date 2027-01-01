use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, ensure};
use gpui_kit::component::input::{Rope, RopeExt};
use lsp_types::{Position, PositionEncodingKind, Range as LspRange};
use url::Url;

pub(super) type Documents = BTreeMap<String, Document>;

#[derive(Clone)]
pub(super) struct Document {
    pub(super) identity: u64,
    pub(super) version: i32,
    pub(super) text: Rope,
    pub(super) save: Option<(u64, Arc<str>)>,
}

pub(super) fn uri(path: &Path) -> Result<String> {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        ensure!(matches!(path.components().next(), Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))), "Use a local drive path");
    }
    let result = Url::from_file_path(path).map(String::from).map_err(|_| anyhow!("Cannot create a local file URI"))?;
    #[cfg(windows)]
    let result = {
        let mut uri = result;
        // std::path uppercases drive prefixes, so normalize the encoded URI.
        let drive = "file:///".len();
        uri[drive..drive + 1].make_ascii_lowercase();
        uri
    };
    Ok(result)
}

pub(super) fn path(uri: &str) -> Result<PathBuf> {
    let uri = Url::parse(uri).context("Invalid file URI")?;
    ensure!(uri.scheme() == "file" && uri.host_str().is_none() && uri.query().is_none()
        && uri.fragment().is_none(), "Only local file URIs are supported");
    uri.to_file_path().map_err(|_| anyhow!("Cannot use this file URI"))
}

pub(super) fn project_file(root: &Path, uri: &str) -> Result<PathBuf> {
    let path = path(uri)?.canonicalize().context("Source file is no longer available")?;
    ensure!(path.starts_with(root) && path.is_file(), "Source file is outside the language server folder");
    Ok(path)
}

#[derive(Clone, Copy)]
pub(super) enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}

impl Encoding {
    pub(super) fn negotiated(value: Option<PositionEncodingKind>) -> Result<Self> {
        let value = value.unwrap_or(PositionEncodingKind::UTF16);
        match value.as_str() {
            "utf-8" => Ok(Self::Utf8),
            "utf-16" => Ok(Self::Utf16),
            "utf-32" => Ok(Self::Utf32),
            _ => Err(anyhow!("Unsupported language server position encoding")),
        }
    }

    pub(super) fn position(self, text: &Rope, offset: usize) -> Result<Position> {
        ensure!(offset <= text.len() && text.is_char_boundary(offset), "Invalid source byte position");
        let point = text.offset_to_point(offset);
        let line = text.slice_line(point.row);
        let end = if point.row + 1 < text.lines_len() && line.chars().last() == Some('\r') {
            line.len() - 1
        } else {
            line.len()
        };
        ensure!(point.column <= end, "Position falls inside a line ending");
        let column = match self {
            Self::Utf8 => point.column,
            Self::Utf16 => line.byte_to_utf16_idx(point.column),
            Self::Utf32 => line.byte_to_char_idx(point.column),
        };
        Ok(Position::new(u32::try_from(point.row)?, u32::try_from(column)?))
    }

    pub(super) fn offset(self, text: &Rope, position: Position) -> Result<usize> {
        let row = position.line as usize;
        ensure!(row < text.lines_len(), "Language server position is outside the source");
        let line = text.slice_line(row);
        let line = if row + 1 < text.lines_len() && line.chars().last() == Some('\r') {
            line.slice(..line.len() - 1)
        } else {
            line
        };
        let column = position.character as usize;
        let byte = match self {
            Self::Utf8 if column <= line.len() && line.is_char_boundary(column) => column,
            Self::Utf16 if column <= line.len_utf16() => {
                let byte = line.utf16_to_byte_idx(column);
                ensure!(line.byte_to_utf16_idx(byte) == column, "Language server position splits a character");
                byte
            }
            Self::Utf32 if column <= line.len_chars() => line.char_to_byte_idx(column),
            _ => return Err(anyhow!("Language server position is outside the source")),
        };
        Ok(text.line_start_offset(row) + byte)
    }

    pub(super) fn range(self, text: &Rope, range: LspRange) -> Result<Range<usize>> {
        let start = self.offset(text, range.start)?;
        let end = self.offset(text, range.end)?;
        ensure!(start <= end, "Language server range is reversed");
        Ok(start..end)
    }
}
