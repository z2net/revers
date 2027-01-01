use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use gpui_kit::KeyBindingContextPredicate;
use jsonc_parser::ast::Value;
use jsonc_parser::common::{Range, Ranged};

use super::catalog::{ASSETS, ActionSpec, BindingCandidate, BindingIntent, BindingOrigin, ProfileChoice, SourceId,
    TargetOs};
use super::source::SourceBundle;

pub(crate) struct Inventory {
    pub sources: Vec<SourceSummary>,
    pub rows: Vec<InventoryRow>,
}

pub(crate) struct SourceSummary {
    pub id: SourceId,
    pub active: bool,
    pub entries: usize,
    pub usable: usize,
    pub issue: Option<String>,
}

pub(crate) struct InventoryRow {
    pub origin: BindingOrigin,
    pub line: usize,
    pub column: usize,
    pub keys: String,
    pub context: Option<Arc<str>>,
    pub candidate: Option<BindingCandidate>,
    pub disposition: RowDisposition,
    pub layer: Option<usize>,
}

pub(crate) enum RowDisposition {
    Ready,
    Inactive(&'static str),
    Invalid(Arc<str>),
}

impl Inventory {
    pub(crate) fn build(bundle: &SourceBundle, choice: ProfileChoice) -> Self {
        let mut inventory = Self { sources: Vec::new(), rows: Vec::new() };
        for asset in ASSETS {
            inventory.add_source(SourceId::Asset(asset.path), asset.layer(choice), asset.rank(),
                bundle.assets.get(asset.path).map(String::as_str), bundle.issues.get(asset.path).cloned(), choice);
        }
        if let Some(text) = &bundle.user_keymap {
            inventory.add_source(SourceId::UserKeymap, Some(4), Some(0), Some(text), None, choice);
        }
        if bundle.settings.is_some() {
            inventory.sources.push(SourceSummary { id: SourceId::UserSettings, active: true, entries: 0, usable: 0, issue: None });
        }
        inventory
    }

    fn add_source(&mut self, id: SourceId, layer: Option<usize>, rank: Option<u32>, text: Option<&str>,
        issue: Option<String>, choice: ProfileChoice,
    ) {
        let start = self.rows.len();
        let issue = match text {
            Some(text) => parse_file(id, layer, rank, text, choice, &mut self.rows).err().map(|error| format!("{error:#}")),
            None => issue.or_else(|| Some("Source file was not imported".into())),
        };
        let usable = self.rows[start..].iter().filter(|row| row.candidate.is_some()
            && !matches!(row.disposition, RowDisposition::Invalid(_))).count();
        self.sources.push(SourceSummary { id, active: layer.is_some(), entries: self.rows.len() - start, usable, issue });
    }

    pub(crate) fn candidates(&self) -> Vec<BindingCandidate> {
        let mut rows: Vec<_> = self.rows.iter().filter(|row| matches!(row.disposition, RowDisposition::Ready))
            .filter_map(|row| row.layer.zip(row.candidate.as_ref())).collect();
        rows.sort_by_key(|(layer, candidate)| (*layer, candidate.origin.section, candidate.origin.order));
        rows.into_iter().map(|(_, candidate)| candidate.clone()).collect()
    }

    pub(crate) fn is_incomplete(&self) -> bool {
        self.sources.iter().any(|source| source.active && source.issue.is_some())
            || self.rows.iter().any(|row| row.layer.is_some() && matches!(row.disposition, RowDisposition::Invalid(_)))
    }

    pub(crate) fn blocking_source(&self) -> Option<&SourceSummary> {
        self.sources.iter().find(|source| source.active
            && (source.issue.is_some() || matches!(source.id, SourceId::Asset(_)) && source.usable == 0))
    }
}

struct Document<'a> {
    id: SourceId,
    text: &'a str,
    layer: Option<usize>,
    rank: Option<u32>,
    choice: ProfileChoice,
}

impl Document<'_> {
    fn row(&self, section: usize, order: usize, range: Range, keys: &str, context: Option<&Arc<str>>) -> InventoryRow {
        let bom = self.text.len() - self.text.strip_prefix('\u{feff}').unwrap_or(self.text).len();
        let (start, end) = (range.start + bom, range.end + bom);
        InventoryRow { origin: BindingOrigin { source: self.id, section, order, span: start..end },
            line: 1, column: 1, keys: keys.into(),
            context: context.cloned(), candidate: None, layer: self.layer, disposition: RowDisposition::Ready }
    }

    fn parse_intent(&self, value: &Value<'_>, origin: &BindingOrigin, unbind: bool) -> Result<BindingIntent> {
        if !unbind && value.as_null_keyword().is_some() { return Ok(BindingIntent::Null) }
        let (name, argument) = match value {
            Value::StringLit(name) => (name.value.to_string(), None),
            Value::Array(array) if array.elements.len() == 2 => {
                let name = array.elements[0].as_string_lit().context("Action name must be a string")?.value.to_string();
                let range = array.elements[1].range();
                let text = self.text.strip_prefix('\u{feff}').unwrap_or(self.text);
                (name, Some(crate::zed_jsonc::parse(&text[range.start..range.end])?))
            }
            _ => anyhow::bail!("Expected an action name or [name, argument]"),
        };
        ensure!(!name.trim().is_empty(), "Action name is empty");
        if name == "zed::Unbind" {
            ensure!(!unbind, "A targeted unbind cannot target another unbind");
            let target = argument.as_ref().and_then(serde_json::Value::as_str)
                .context("zed::Unbind requires a single action name string")?;
            ensure!(!target.trim().is_empty(), "Unbind target action name is empty");
            ensure!(target != "zed::Unbind", "A targeted unbind cannot target another unbind");
            return Ok(BindingIntent::Unbind(ActionSpec {
                name: target.to_owned(), argument: None, origin: origin.clone(),
            }));
        }
        let action = ActionSpec { name, argument, origin: origin.clone() };
        Ok(if unbind { BindingIntent::Unbind(action) } else { BindingIntent::Bind(action) })
    }
}

fn parse_file(id: SourceId, layer: Option<usize>, rank: Option<u32>, text: &str, choice: ProfileChoice,
    rows: &mut Vec<InventoryRow>,
) -> Result<()> {
    let Some(value) = crate::zed_jsonc::parse_ordered(text)? else { return Ok(()) };
    let array = value.as_array().context("Keymap must be an array of sections")?;
    let document = Document { id, text, layer, rank, choice };
    let first = rows.len();
    for (section, value) in array.elements.iter().enumerate() {
        let Some(object) = value.as_object() else {
            let mut row = document.row(section, 0, value.range(), "", None);
            row.disposition = RowDisposition::Invalid("A keymap section must be an object".into());
            rows.push(row);
            continue;
        };
        let mut properties = BTreeSet::new();
        let has_duplicates = object.properties.iter().any(|property| !properties.insert(property.name.as_str()));
        let context_value = object.properties.iter().find(|property| property.name.as_str() == "context");
        let context = context_value.and_then(|property| property.value.as_string_lit())
            .map(|value| Arc::<str>::from(value.value.as_ref()));
        let equivalents = object.properties.iter().find(|property| property.name.as_str() == "use_key_equivalents");
        let use_key_equivalents = equivalents.and_then(|property| property.value.as_boolean_lit()).is_some_and(|value| value.value);
        let predicate = context.as_deref().filter(|context| !context.trim().is_empty())
            .map(|context| parse_context(context).map(Arc::new)).transpose();
        let issue = if has_duplicates { Some("Duplicate keymap section field".into()) }
            else if context_value.is_some() && context.is_none() { Some("Context must be a string".into()) }
            else if equivalents.is_some_and(|property| property.value.as_boolean_lit().is_none()) {
                Some("use_key_equivalents must be a boolean".into())
            } else { predicate.as_ref().err().map(|error| format!("Invalid context: {error:#}").into()) };
        let issue: Option<Arc<str>> = issue;
        let predicate = predicate.ok().flatten();
        let platform_mismatch = predicate.as_deref().is_some_and(|predicate| excludes_os(predicate, choice.os));
        let mut order = 0;
        for field in ["unbind", "bindings"] {
            for property in object.properties.iter().filter(|property| property.name.as_str() == field) {
                let Some(bindings) = property.value.as_object() else {
                    let mut row = document.row(section, order, property.range, field, context.as_ref());
                    row.disposition = RowDisposition::Invalid(format!("{field} must be an object").into());
                    rows.push(row);
                    order += 1;
                    continue;
                };
                let mut duplicates = BTreeMap::new();
                for binding in &bindings.properties {
                    *duplicates.entry(binding.name.as_str()).or_insert(0_u32) += 1;
                }
                for binding in &bindings.properties {
                    let keys = binding.name.as_str();
                    let mut row = document.row(section, order, binding.range, keys, context.as_ref());
                    order += 1;
                    let intent = document.parse_intent(&binding.value, &row.origin, field == "unbind");
                    row.disposition = match (&issue, duplicates.get(keys), &intent) {
                        (Some(issue), _, _) => RowDisposition::Invalid(issue.clone()),
                        (_, Some(count), _) if *count > 1 => RowDisposition::Invalid("Ambiguous duplicate keystrokes".into()),
                        (_, _, _) if keys.trim().is_empty() => RowDisposition::Invalid("Keystrokes are empty".into()),
                        (_, _, Err(error)) => RowDisposition::Invalid(format!("{error:#}").into()),
                        (_, _, Ok(_)) if layer.is_none() => RowDisposition::Inactive("Layer is outside the selected profile"),
                        (_, _, Ok(_)) if platform_mismatch => RowDisposition::Inactive("Context excludes this platform"),
                        (_, _, Ok(BindingIntent::Bind(action))) if filtered_ai(&document, &action.name) => {
                            RowDisposition::Inactive("Disabled by the imported keyboard profile")
                        }
                        _ => RowDisposition::Ready,
                    };
                    row.candidate = intent.ok().map(|intent| BindingCandidate { origin: row.origin.clone(), keys: keys.into(),
                        context: row.context.clone().filter(|context| !context.trim().is_empty()),
                        predicate: predicate.clone(), use_key_equivalents,
                        source_rank: document.rank, intent });
                    rows.push(row);
                }
            }
        }
        for property in &object.properties {
            if matches!(property.name.as_str(), "unbind" | "bindings" | "context" | "use_key_equivalents") { continue }
            let mut row = document.row(section, order, property.range, property.name.as_str(), context.as_ref());
            row.disposition = RowDisposition::Invalid("Unknown keymap section field".into());
            rows.push(row);
            order += 1;
        }
        if let Some(issue) = issue && order == 0 {
            let mut row = document.row(section, order, object.range, "", context.as_ref());
            row.disposition = RowDisposition::Invalid(issue);
            rows.push(row);
        }
    }
    locate_rows(text, &mut rows[first..]);
    Ok(())
}

fn locate_rows(text: &str, rows: &mut [InventoryRow]) {
    let mut order: Vec<_> = (0..rows.len()).collect();
    order.sort_unstable_by_key(|index| rows[*index].origin.span.start);
    let mut characters = text.char_indices().peekable();
    if text.starts_with('\u{feff}') { characters.next(); }
    let (mut line, mut column) = (1, 1);
    for index in order {
        let row = &mut rows[index];
        while characters.peek().is_some_and(|(byte, _)| *byte < row.origin.span.start) {
            if characters.next().is_some_and(|(_, ch)| ch == '\n') {
                line += 1;
                column = 1;
            } else {
                column += 1;
            }
        }
        row.line = line;
        row.column = column;
    }
}

fn parse_context(text: &str) -> Result<KeyBindingContextPredicate> {
    // The JSONC parser bounds nesting at 512, but the context language is parsed separately.
    ensure!(text.bytes().filter(|byte| matches!(byte, b'(' | b'!' | b'>' | b'&' | b'|')).take(513).count() <= 512,
        "Context predicate exceeds the import depth budget");
    let predicate = KeyBindingContextPredicate::parse(text)?;
    // Each negation scans the whole GPUI focus stack; allow double negation without an unbounded product.
    ensure!(negations_are_bounded(&predicate, 2), "Context contains more than two nested negations");
    Ok(predicate)
}

fn negations_are_bounded(predicate: &KeyBindingContextPredicate, remaining: u8) -> bool {
    use KeyBindingContextPredicate::{And, Descendant, Not, Or};
    match predicate {
        Not(inner) => remaining > 0 && negations_are_bounded(inner, remaining - 1),
        And(left, right) | Descendant(left, right) | Or(left, right) => {
            negations_are_bounded(left, remaining) && negations_are_bounded(right, remaining)
        }
        _ => true,
    }
}

fn excludes_os(predicate: &KeyBindingContextPredicate, os: TargetOs) -> bool {
    use KeyBindingContextPredicate::{And, Descendant, Equal, Or};
    let actual = match os { TargetOs::Windows => "windows", TargetOs::Linux => "linux", TargetOs::MacOs => "macos" };
    match predicate {
        Equal(key, value) if key.as_str() == "os" => value.as_str() != actual,
        And(left, right) | Descendant(left, right) => excludes_os(left, os) || excludes_os(right, os),
        Or(left, right) => excludes_os(left, os) && excludes_os(right, os),
        _ => false,
    }
}

fn filtered_ai(document: &Document<'_>, name: &str) -> bool {
    document.choice.disable_ai && document.layer != Some(3)
        && ["acp::", "agent::", "assistant::", "edit_prediction::", "inline_assistant::", "zeta::"]
            .into_iter().any(|prefix| name.starts_with(prefix))
}
