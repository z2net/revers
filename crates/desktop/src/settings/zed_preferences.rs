use std::path::Path;

use anyhow::{Result, bail};
use jsonc_parser::ast::{Object, Value};

use super::{EDITOR_FONT_SIZE_RANGE, storage};
use crate::zed_jsonc;

const MAX_IMPORT_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Default)]
pub(super) enum ImportField<T> {
    #[default]
    Missing,
    Value(T),
    Unsupported(&'static str),
}

#[derive(Default)]
pub(super) struct ZedPreferences {
    pub(super) font_size: ImportField<f32>,
    pub(super) tab_size: ImportField<usize>,
    pub(super) wrap: ImportField<bool>,
    pub(super) line_numbers: ImportField<bool>,
    pub(super) legacy_wrap: bool,
}

impl ZedPreferences {
    pub(super) fn read(path: &Path) -> Result<Self> {
        let text = storage::read_text_with_limit(path, Some(MAX_IMPORT_BYTES))?;
        let root = match zed_jsonc::parse_ast(&text)? {
            Some(Value::Object(root)) => root,
            Some(_) => bail!("Expected a Zed settings object"),
            None => return Ok(Self::default()),
        };
        let font_size = field(&root, "buffer_font_size", "Expected a font size from 6 to 100 px.", |value| {
            let Value::NumberLit(number) = value else { return None };
            let value: f64 = number.value.parse().ok()?;
            let range = f64::from(*EDITOR_FONT_SIZE_RANGE.start())..=f64::from(*EDITOR_FONT_SIZE_RANGE.end());
            range.contains(&value).then_some(value as f32)
        });
        let tab_size = field(&root, "tab_size", "Revers supports tab sizes 2 and 4.", |value| {
            let Value::NumberLit(number) = value else { return None };
            number.value.parse().ok().filter(|tab| matches!(tab, 2 | 4))
        });
        let (wrap, legacy_wrap) = match root.get("soft_wrap").map(|property| &property.value) {
            Some(Value::StringLit(literal)) => match literal.value.as_ref() {
                "none" => (ImportField::Value(false), false),
                "prefer_line" => (ImportField::Value(false), true),
                "editor_width" => (ImportField::Value(true), false),
                "bounded" | "preferred_line_length" => {
                    (ImportField::Unsupported("Revers cannot import column-based wrapping."), false)
                }
                _ => (ImportField::Unsupported("Unsupported wrapping mode."), false),
            },
            Some(_) => (ImportField::Unsupported("Expected a wrapping mode."), false),
            None => (ImportField::Missing, false),
        };
        let line_number_error = "Expected a boolean line number setting.";
        let line_numbers = match root.get("gutter").map(|property| &property.value) {
            Some(Value::Object(gutter)) => field(gutter, "line_numbers", line_number_error, |value| match value {
                Value::BooleanLit(flag) => Some(flag.value),
                _ => None,
            }),
            Some(_) => ImportField::Unsupported(line_number_error),
            None => ImportField::Missing,
        };
        Ok(Self { font_size, tab_size, wrap, line_numbers, legacy_wrap })
    }
}

fn field<T>(
    object: &Object<'_>, name: &str, reason: &'static str, convert: impl FnOnce(&Value<'_>) -> Option<T>,
) -> ImportField<T> {
    match object.get(name) {
        Some(property) => convert(&property.value).map_or(ImportField::Unsupported(reason), ImportField::Value),
        None => ImportField::Missing,
    }
}
