//! Helpers shared by the built-in emitters: union names, union tags, error class order, redacted fields, test data.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};

use crate::ir::{Api, Field, Response, Role, TypeRef};

/// The runtime-checkable shape of an input type, for emitters that validate arguments from a table:
/// `["string"]`, `["integer"]`, `["number"]`, `["boolean"]`, `["any"]`, `["literal", v]`, `["array", T]`,
/// `["map", T]`, `["model", name]` (input models only), `["enum", [values]]`, `["union", [T, ...]]`.
pub fn input_spec(api: &Api, ty: &TypeRef) -> Value {
    match ty {
        TypeRef::String { .. } => json!(["string"]),
        TypeRef::Integer => json!(["integer"]),
        TypeRef::Number => json!(["number"]),
        TypeRef::Boolean => json!(["boolean"]),
        TypeRef::Any => json!(["any"]),
        TypeRef::Literal { value } => json!(["literal", value]),
        TypeRef::Array { items } => json!(["array", input_spec(api, items)]),
        TypeRef::Map { values } => json!(["map", input_spec(api, values)]),
        TypeRef::Model { name } => match api.models.get(name) {
            Some(model) if model.role == Role::Input => json!(["model", name]),
            _ => json!(["any"]),
        },
        TypeRef::Enum { name } => json!(["enum", api.enums.get(name).map(|e| e.values.clone()).unwrap_or_default()]),
        TypeRef::Shared { name } => match name.as_str() {
            "Instant" | "Id" => json!(["string"]),
            "MinorAmount" => json!(["integer"]),
            "Metadata" => json!(["map", ["any"]]),
            _ => json!(["any"]),
        },
        TypeRef::Union { variants, .. } => {
            json!(["union", variants.iter().map(|v| input_spec(api, v)).collect::<Vec<_>>()])
        }
    }
}

/// Input models with a rule to check, in one of their own fields (`rule`) or in a model they hold.
pub fn models_with_rules(api: &Api, rule: impl Fn(&Field) -> bool) -> HashSet<String> {
    let mut out: HashSet<String> = HashSet::new();
    loop {
        let found: Vec<String> = api
            .models
            .values()
            .filter(|m| m.role == Role::Input && !out.contains(&m.name))
            .filter(|m| m.fields.iter().any(|f| rule(f) || f.ty.named().iter().any(|n| out.contains(*n))))
            .map(|m| m.name.clone())
            .collect();
        if found.is_empty() {
            return out;
        }
        out.extend(found);
    }
}

/// The checks of one input field: `{"type": spec, "required"?, "nullable"?, ...constraints}`. A `pattern` comes with
/// `regex`, its translation for the target (`patterns`, from [`crate::pattern::request_patterns`]).
pub fn field_spec(api: &Api, field: &Field, patterns: &BTreeMap<String, String>) -> Value {
    let mut spec = serde_json::Map::new();
    spec.insert("type".into(), input_spec(api, &field.ty));
    if field.required {
        spec.insert("required".into(), json!(true));
    }
    if field.nullable {
        spec.insert("nullable".into(), json!(true));
    }
    if let Value::Object(constraints) = serde_json::to_value(&field.constraints).expect("constraints serialize") {
        spec.extend(constraints);
    }
    if let Some(pattern) = &field.constraints.pattern {
        spec.insert("regex".into(), json!(patterns[pattern]));
    }
    Value::Object(spec)
}

/// A PHP literal for a JSON value: single-quoted strings, short arrays (`[...]` lists, `['k' => v]` maps).
pub fn php_literal(value: &Value) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")),
        Value::Array(items) => format!("[{}]", items.iter().map(php_literal).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => format!(
            "[{}]",
            map.iter()
                .map(|(k, v)| format!("{} => {}", php_literal(&Value::String(k.clone())), php_literal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Name of a union of models from their common prefix: `CreatePetParamsCat` + `CreatePetParamsDog` →
/// `CreatePetParams`. `None` when a variant is not a model or the prefix is shorter than three characters.
pub fn union_name(ty: &TypeRef) -> Option<String> {
    let TypeRef::Union { variants, .. } = ty else { return None };
    let names: Vec<&str> = variants
        .iter()
        .map(|v| match v {
            TypeRef::Model { name } => Some(name.as_str()),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let first = *names.first()?;
    let mut end = first.len();
    for name in &names[1..] {
        end = end.min(first.bytes().zip(name.bytes()).take_while(|(a, b)| a == b).count());
    }
    // Cut back to a word boundary: the next character of every name starts a new word.
    while end > 0 && !names.iter().all(|n| n[end..].starts_with(|c: char| c.is_ascii_uppercase())) {
        end -= 1;
    }
    (end >= 3).then(|| first[..end].to_owned())
}

/// Every `(model, field)` that is the tag of a discriminated union: the field holds the variant's literal tag value.
pub fn union_tags(api: &Api) -> HashSet<(String, String)> {
    fn walk(ty: &TypeRef, out: &mut HashSet<(String, String)>) {
        match ty {
            TypeRef::Union { variants, discriminator } => {
                for variant in variants {
                    if let (Some(d), TypeRef::Model { name }) = (discriminator, variant) {
                        out.insert((name.clone(), d.clone()));
                    }
                    walk(variant, out);
                }
            }
            TypeRef::Array { items } => walk(items, out),
            TypeRef::Map { values } => walk(values, out),
            _ => {}
        }
    }
    let mut out = HashSet::new();
    for model in api.models.values() {
        for field in &model.fields {
            walk(&field.ty, &mut out);
        }
    }
    for resource in api.all_resources() {
        for method in &resource.methods {
            if let Response::Data(ty) | Response::Page(ty) = &method.response {
                walk(ty, &mut out);
            }
            if let Some(ty) = &method.body_type {
                walk(ty, &mut out);
            }
        }
    }
    out
}

/// The literal tag value of a union variant model (`card` for `{ type: "card", ... }`).
pub fn variant_tag(api: &Api, model: &str, discriminator: &str) -> Option<String> {
    api.models.get(model)?.fields.iter().find(|f| f.name == discriminator).and_then(|f| match &f.ty {
        TypeRef::Literal { value } => value.as_str().map(str::to_owned),
        _ => None,
    })
}

/// One configured error class: statuses `min..=max` map to `name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorClass {
    /// Class name without the project prefix (`NotFoundError`).
    pub name: String,
    /// Lowest status.
    pub min: u16,
    /// Highest status.
    pub max: u16,
    /// One-line description.
    pub doc: String,
}

/// The configured error classes, exact statuses before ranges (`404` before `4xx`).
pub fn error_classes(api: &Api) -> Vec<ErrorClass> {
    let mut out: Vec<(u8, ErrorClass)> = Vec::new();
    for (status, name) in &api.errors.classes {
        let (rank, min, max, doc) = match status.as_str() {
            "4xx" => (1, 400, 499, "Any other 4xx answer.".to_owned()),
            "5xx" => (1, 500, 599, "The API failed (5xx).".to_owned()),
            code => match code.parse::<u16>() {
                Ok(n) => (0, n, n, format!("The API answered {n}.")),
                Err(_) => continue,
            },
        };
        out.push((rank, ErrorClass { name: name.clone(), min, max, doc }));
    }
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, class)| class).collect()
}

/// Field names whose values are secrets: left out of debug output.
pub const SENSITIVE_FIELDS: &[&str] = &[
    "password",
    "secret",
    "api_key",
    "card_number",
    "number",
    "cvc",
    "cvv",
    "pin",
    "token",
    "private_key",
    "client_secret",
    "access_token",
    "refresh_token",
];

/// Whether a field holds a secret (see [`SENSITIVE_FIELDS`]).
pub fn is_sensitive(field: &str) -> bool {
    SENSITIVE_FIELDS.contains(&field.to_ascii_lowercase().as_str())
}

/// Collapses runs of blank lines to one.
pub fn collapse_blank_lines(text: &str) -> String {
    limit_blank_lines(text, 1)
}

/// Collapses runs of blank lines to at most `max`.
pub fn limit_blank_lines(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() {
            blank += 1;
            if blank > max {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
    }
    out
}

/// Reads `key = "value"` (TOML) or `"key": "value"` (JSON) from manifest text: the version already in the output.
pub fn manifest_value(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim().trim_end_matches(',');
        let Some(rest) = line.strip_prefix(key).or_else(|| line.strip_prefix(&format!("\"{key}\""))) else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix(['=', ':']) else { continue };
        let value = value.trim().trim_matches('"');
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

/// Milliseconds as a literal in seconds with a decimal point: `30000` → `30.0`, `500` → `0.5`.
pub fn seconds(ms: u64) -> String {
    let s = ms as f64 / 1000.0;
    if s.fract() == 0.0 { format!("{s:.1}") } else { s.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn union_names_come_from_the_common_prefix() {
        let model = |name: &str| TypeRef::Model { name: name.into() };
        let union =
            |names: &[&str]| TypeRef::Union { variants: names.iter().map(|n| model(n)).collect(), discriminator: None };
        assert_eq!(
            union_name(&union(&["CreatePetParamsCat", "CreatePetParamsDog"])).as_deref(),
            Some("CreatePetParams")
        );
        assert_eq!(union_name(&union(&["Ab", "Cd"])), None);
    }

    #[test]
    fn helpers() {
        assert_eq!(collapse_blank_lines("a\n\n\n\nb\n"), "a\n\nb\n");
        assert!(is_sensitive("CVC"));
        assert!(!is_sensitive("amount"));
        assert_eq!(
            manifest_value("[project]\nname = \"x\"\nversion = \"1.2.3\"\n", "version").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(manifest_value("{\n  \"version\": \"2.0.0\",\n}", "version").as_deref(), Some("2.0.0"));
        assert_eq!(manifest_value("name = \"x\"\n", "version"), None);
    }
}
