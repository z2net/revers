use std::collections::HashSet;

use anyhow::{Result, bail};
use jsonc_parser::ast::Value;
use jsonc_parser::{CollectOptions, ParseOptions, parse_to_ast, parse_to_serde_value};
use serde::de::DeserializeOwned;

const OPTIONS: ParseOptions = ParseOptions {
    allow_comments: true,
    allow_loose_object_property_names: false,
    allow_trailing_commas: true,
    allow_missing_commas: false,
    allow_single_quoted_strings: false,
    allow_hexadecimal_numbers: false,
    allow_unary_plus_numbers: false,
    allow_bare_decimal_point_numbers: false,
    allow_non_finite_numbers: false,
    allow_extended_string_escapes: false,
};

/// Keeps source positions and property order, including repeated properties for layered keymaps.
pub(crate) fn parse_ordered(text: &str) -> Result<Option<Value<'_>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Ok(parse_to_ast(text, &CollectOptions::default(), &OPTIONS)?.value)
}

pub(crate) fn parse_ast(text: &str) -> Result<Option<Value<'_>>> {
    let root = parse_ordered(text)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut pending = Vec::new();
    pending.extend(root.as_ref());
    while let Some(node) = pending.pop() {
        match node {
            Value::Object(object) => {
                let mut names = HashSet::new();
                for property in &object.properties {
                    if !names.insert(property.name.as_str()) {
                        let prefix = &text[..property.range.start];
                        let line = prefix.bytes().filter(|&byte| byte == b'\n').count() + 1;
                        let column = prefix.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
                        bail!("Duplicate JSONC property at line {line}, column {column}");
                    }
                    pending.push(&property.value);
                }
            }
            Value::Array(array) => pending.extend(&array.elements),
            _ => {}
        }
    }
    Ok(root)
}

pub(crate) fn parse<T: DeserializeOwned>(text: &str) -> Result<T> {
    parse_ast(text)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    Ok(parse_to_serde_value(text, &OPTIONS)?)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, RngSeed};

    use super::{parse, parse_ast, parse_ordered};

    proptest! {
        #![proptest_config(Config {
            failure_persistence: None,
            rng_seed: RngSeed::Fixed(u64::from_le_bytes(*b"reversjc")),
            ..Config::default()
        })]

        #[test]
        fn zed_jsonc_round_trips_generated_unicode_and_preserves_layer_duplicates(
            chars in prop::collection::vec(any::<char>(), 0..=64),
            other in prop::collection::vec(any::<char>(), 0..=64),
        ) {
            let input = format!("{} \" \\ // /* 🎯", chars.into_iter().collect::<String>());
            let literal = serde_json::to_string(&input).unwrap();
            let text = format!("{{/* real comment */ \"value\": {literal}, // trailing comment\n}}");
            let checked = parse_ast(&text).unwrap().unwrap();
            let value = checked.as_object().unwrap().get_string("value").unwrap();
            prop_assert_eq!(value.value.as_ref(), input.as_str());
            let decoded = parse::<serde_json::Value>(&text).unwrap();
            prop_assert_eq!(decoded["value"].as_str(), Some(input.as_str()));

            let keymap = format!(
                r#"[{{"bindings":{{"k":{literal},"\u006b":"second",}},}},{{"bindings":{{"k":"independent",}},}},]"#,
            );
            let checked_error = parse_ast(&keymap).unwrap_err();
            prop_assert!(checked_error.to_string().contains("Duplicate JSONC property"));
            prop_assert!(parse::<serde_json::Value>(&keymap).is_err());
            let ordered = parse_ordered(&keymap).unwrap().unwrap();
            let layers = &ordered.as_array().unwrap().elements;
            let bindings = &layers[0].as_object().unwrap().get_object("bindings").unwrap().properties;
            prop_assert_eq!(bindings.len(), 2);
            prop_assert_eq!(bindings[0].name.as_str(), "k");
            prop_assert_eq!(bindings[1].name.as_str(), "k");
            prop_assert_eq!(bindings[0].value.as_string_lit().unwrap().value.as_ref(), input.as_str());
            prop_assert_eq!(bindings[1].value.as_string_lit().unwrap().value.as_ref(), "second");
            prop_assert!(bindings[0].range.start < bindings[1].range.start);
            let separate = r#"[{"bindings":{"k":"first"}},{"bindings":{"k":"second"}}]"#;
            prop_assert!(parse_ast(separate).is_ok());

            let arbitrary = other.into_iter().collect::<String>();
            let _ = parse_ast(&arbitrary);
        }
    }
}
