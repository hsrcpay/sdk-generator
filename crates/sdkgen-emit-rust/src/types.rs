//! Rust types for models, params, enums and unions.

use std::collections::{BTreeSet, HashSet};

use indexmap::IndexMap;
use sdkgen_core::builder::SHARED_MODULE;
use sdkgen_core::ir::{Api, EnumDef, Field, Location, Model, Response, Role, TypeRef};
use sdkgen_core::naming::{pascal, sanitize, snake};

use crate::{Generator, is_keyword};

/// Unions get a named enum in the module that first needs them.
#[derive(Default)]
pub(crate) struct Unions {
    defs: IndexMap<String, UnionDef>,
    by_key: IndexMap<String, String>,
    rendered: HashSet<String>,
}

struct UnionDef {
    module: String,
    discriminator: Option<String>,
    output: bool,
    /// (variant name, rust type, tag value)
    variants: Vec<(String, String, Option<String>)>,
    /// Names of the variants that have patterns to check.
    checked: HashSet<String>,
}

impl Unions {
    pub fn in_module(&self, module: &str) -> Vec<String> {
        self.defs.iter().filter(|(_, d)| d.module == module).map(|(n, _)| n.clone()).collect()
    }
}

/// A rustdoc block. `<` outside code is escaped, so spec text like `crypto:<asset>` is not read as an HTML tag
/// (which `cargo doc -D warnings` refuses).
pub(crate) fn doc(text: &str, indent: &str) -> String {
    let mut out = String::new();
    let mut fenced = false;
    for line in text.trim().lines() {
        if line.trim().is_empty() {
            out.push_str(&format!("{indent}///\n"));
            continue;
        }
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            out.push_str(&format!("{indent}/// {}\n", line.trim_end()));
            continue;
        }
        let line = if fenced { line.trim_end().to_owned() } else { escape_html(line.trim_end()) };
        out.push_str(&format!("{indent}/// {line}\n"));
    }
    out
}

/// Escapes `<` outside inline code spans.
fn escape_html(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_code = false;
    let mut previous = '\0';
    for c in line.chars() {
        match c {
            '`' => in_code = !in_code,
            '<' if !in_code && previous != '\\' => out.push('\\'),
            _ => {}
        }
        out.push(c);
        previous = c;
    }
    out
}

/// Field identifier of a wire name: `type` → `r#type`, `3ds` → `n_3ds`, `methodKinds` → `method_kinds`.
pub(crate) fn field_ident(wire: &str) -> String {
    let mut ident = snake(&sanitize(wire));
    if ident.is_empty() {
        ident = "field".into();
    }
    if matches!(ident.as_str(), "self" | "super" | "crate" | "Self") {
        return format!("{ident}_");
    }
    if is_keyword(&ident) { format!("r#{ident}") } else { ident }
}

fn variant_ident(value: &str) -> String {
    let name = pascal(&sanitize(value));
    match name.as_str() {
        "" => "Empty".into(),
        "Unknown" => "UnknownValue".into(),
        "Self" => "SelfValue".into(),
        _ => name,
    }
}

/// Types that implement `Default`, so a field with a default can be read when absent.
fn defaultable(rust: &str) -> bool {
    rust == "String"
        || rust == "bool"
        || rust == "i64"
        || rust == "f64"
        || rust.starts_with("Vec<")
        || rust.starts_with("std::collections::BTreeMap<")
        || rust == "serde_json::Value"
        || rust.ends_with("Metadata")
        || rust.starts_with("Option<")
}

pub(crate) struct TypeWriter<'g> {
    g: &'g Generator<'g>,
    module: String,
    /// (model, field) pairs that are the tag of an internally tagged union and are left out of the struct.
    tags: HashSet<(String, String)>,
}

impl<'g> TypeWriter<'g> {
    pub fn new(g: &'g Generator<'g>, module: &str) -> Self {
        Self { g, module: module.to_owned(), tags: discriminated_variants(g.api) }
    }

    fn api(&self) -> &Api {
        self.g.api
    }

    /// Path of a named type as seen from this module.
    fn path(&self, name: &str, module: Option<&str>) -> String {
        match module {
            Some(m) if m == self.module => name.to_owned(),
            Some(SHARED_MODULE) => format!("crate::types::{name}"),
            Some(m) => format!("crate::resources::{}::{name}", snake(m)),
            None => name.to_owned(),
        }
    }

    pub fn model_path(&self, name: &str) -> String {
        self.path(name, self.api().module_of(name))
    }

    /// The Rust type of `ty`; unions become named enums called `hint`.
    pub fn rust_type(&self, ty: &TypeRef, hint: &str, role: Role) -> String {
        match ty {
            TypeRef::String { .. } => "String".into(),
            TypeRef::Integer => "i64".into(),
            TypeRef::Number => "f64".into(),
            TypeRef::Boolean => "bool".into(),
            TypeRef::Any => "serde_json::Value".into(),
            TypeRef::Literal { value } => {
                if value.is_string() {
                    "String".into()
                } else {
                    "serde_json::Value".into()
                }
            }
            TypeRef::Array { items } => format!("Vec<{}>", self.rust_type(items, hint, role)),
            TypeRef::Map { values } => {
                format!("std::collections::BTreeMap<String, {}>", self.rust_type(values, &format!("{hint}Value"), role))
            }
            TypeRef::Model { name } | TypeRef::Enum { name } => self.model_path(name),
            TypeRef::Shared { name } => match name.as_str() {
                "Instant" | "Id" => "String".into(),
                "MinorAmount" => "i64".into(),
                "Metadata" => "crate::types::Metadata".into(),
                other => format!("crate::types::{other}"),
            },
            TypeRef::Union { variants, discriminator } => self.union(variants, discriminator.as_deref(), hint, role),
        }
    }

    fn union(&self, variants: &[TypeRef], discriminator: Option<&str>, hint: &str, role: Role) -> String {
        let key = format!("{role:?}|{discriminator:?}|{}", serde_json::to_string(variants).unwrap_or_default());
        if let Some(name) = self.g.unions.borrow().by_key.get(&key) {
            let module = self.g.unions.borrow().defs[name].module.clone();
            return self.path(name, Some(&module));
        }
        let mut name = hint.to_owned();
        let mut n = 2;
        while self.api().models.contains_key(&name)
            || self.api().enums.contains_key(&name)
            || self.g.unions.borrow().defs.contains_key(&name)
        {
            name = format!("{hint}{n}");
            n += 1;
        }
        // Reserve the name first: variants can refer back to the union.
        self.g.unions.borrow_mut().by_key.insert(key, name.clone());
        self.g.unions.borrow_mut().defs.insert(
            name.clone(),
            UnionDef {
                module: self.module.clone(),
                discriminator: discriminator.map(str::to_owned),
                output: role == Role::Output,
                variants: Vec::new(),
                checked: HashSet::new(),
            },
        );
        let mut checked = HashSet::new();
        let mut rendered = Vec::new();
        let mut taken = BTreeSet::new();
        for variant in variants {
            let tag = match (discriminator, variant) {
                (Some(d), TypeRef::Model { name: model }) => self.api().models.get(model).and_then(|m| {
                    m.fields.iter().find(|f| f.name == d).and_then(|f| match &f.ty {
                        TypeRef::Literal { value } => value.as_str().map(str::to_owned),
                        _ => None,
                    })
                }),
                _ => None,
            };
            let mut variant_name = match (&tag, variant) {
                (Some(tag), _) => variant_ident(tag),
                (None, TypeRef::String { .. }) => "String".into(),
                (None, TypeRef::Integer) => "Integer".into(),
                (None, TypeRef::Number) => "Number".into(),
                (None, TypeRef::Boolean) => "Bool".into(),
                (None, TypeRef::Any) => "Value".into(),
                (None, TypeRef::Array { .. }) => "List".into(),
                (None, TypeRef::Map { .. }) => "Map".into(),
                (None, TypeRef::Model { name } | TypeRef::Enum { name } | TypeRef::Shared { name }) => name.clone(),
                (None, _) => "Variant".into(),
            };
            while !taken.insert(variant_name.clone()) {
                variant_name.push('2');
            }
            let rust = self.rust_type(variant, &format!("{name}{variant_name}"), role);
            if matches!(variant, TypeRef::Model { name } if self.g.checked.contains(name)) {
                checked.insert(variant_name.clone());
            }
            rendered.push((variant_name, rust, tag));
        }
        let mut unions = self.g.unions.borrow_mut();
        let def = unions.defs.get_mut(&name).expect("reserved");
        def.variants = rendered;
        def.checked = checked;
        name
    }

    /// Statements that check the patterns of `value` (a reference to a value of type `ty`), or an empty string.
    /// `label` is the field path as it stands inside a format string.
    pub fn pattern_checks(&self, ty: &TypeRef, pattern: Option<&String>, label: &str) -> String {
        match ty {
            _ if ty.is_text() => pattern.map_or_else(String::new, |pattern| {
                let regex = &self.g.patterns[pattern];
                format!("check_pattern!(issues, format!(\"{label}\"), value, {regex:?}, {pattern:?});")
            }),
            TypeRef::Model { name } if self.g.checked.contains(name) => {
                format!("value.check_patterns(&format!(\"{label}.\"), issues);")
            }
            TypeRef::Union { variants, .. }
                if variants.iter().any(|v| matches!(v, TypeRef::Model { name } if self.g.checked.contains(name))) =>
            {
                format!("value.check_patterns(&format!(\"{label}.\"), issues);")
            }
            TypeRef::Array { items } => {
                // Every nested list needs an index of its own.
                let index = format!("index{}", label.matches("[{index").count());
                let inner = self.pattern_checks(items, None, &format!("{label}[{{{index}}}]"));
                if inner.is_empty() {
                    return inner;
                }
                format!("for ({index}, value) in value.iter().enumerate() {{ {inner} }}")
            }
            TypeRef::Map { values } => {
                let inner = self.pattern_checks(values, None, &format!("{label}.*"));
                if inner.is_empty() { inner } else { format!("for value in value.values() {{ {inner} }}") }
            }
            _ => String::new(),
        }
    }

    /// Renders the unions of this module that are not rendered yet.
    pub fn unions_for_module(&self) -> String {
        let mut out = String::new();
        loop {
            let pending: Vec<String> = {
                let unions = self.g.unions.borrow();
                unions
                    .defs
                    .iter()
                    .filter(|(n, d)| d.module == self.module && !unions.rendered.contains(*n))
                    .map(|(n, _)| n.clone())
                    .collect()
            };
            if pending.is_empty() {
                return out;
            }
            for name in pending {
                self.g.unions.borrow_mut().rendered.insert(name.clone());
                let unions = self.g.unions.borrow();
                let def = &unions.defs[&name];
                out.push('\n');
                out.push_str("/// One of several shapes.\n");
                let derives = if def.output { "Serialize, Deserialize" } else { "Serialize" };
                out.push_str(&format!("#[derive(Debug, Clone, PartialEq, {derives})]\n"));
                match &def.discriminator {
                    Some(d) if def.variants.iter().all(|(_, _, tag)| tag.is_some()) => {
                        out.push_str(&format!("#[serde(tag = \"{d}\")]\n#[non_exhaustive]\npub enum {name} {{\n"));
                        for (variant, rust, tag) in &def.variants {
                            out.push_str(&format!("    /// `{d}: {}`.\n", tag.as_deref().unwrap_or_default()));
                            out.push_str(&format!(
                                "    #[serde(rename = \"{}\")]\n    {variant}({rust}),\n",
                                tag.as_deref().unwrap_or_default()
                            ));
                        }
                        if def.output {
                            out.push_str("    /// A shape this version of the SDK does not know yet.\n    #[serde(other)]\n    Unknown,\n");
                        }
                    }
                    _ => {
                        out.push_str(&format!("#[serde(untagged)]\n#[non_exhaustive]\npub enum {name} {{\n"));
                        // Two variants of one Rust type: the second could never match, so it is left out.
                        let mut seen = BTreeSet::new();
                        for (variant, rust, _) in &def.variants {
                            if !seen.insert(rust.clone()) {
                                continue;
                            }
                            out.push_str(&format!("    /// A `{variant}` value.\n    {variant}({rust}),\n"));
                        }
                        if def.output && !seen.contains("serde_json::Value") {
                            out.push_str(
                                "    /// A shape this version of the SDK does not know yet.\n    Unknown(serde_json::Value),\n",
                            );
                        }
                    }
                }
                out.push_str("}\n");
                if !def.output && !def.checked.is_empty() {
                    out.push_str(&format!(
                        "\nimpl {name} {{\n    /// Adds an issue for every pattern a field breaks.\n    pub(crate) fn check_patterns(&self, path: &str, issues: &mut Vec<String>) {{\n"
                    ));
                    let variants: Vec<&String> =
                        def.variants.iter().map(|(v, _, _)| v).filter(|v| def.checked.contains(*v)).collect();
                    if let ([variant], true) = (variants.as_slice(), def.variants.len() > 1) {
                        out.push_str(&format!(
                            "        if let Self::{variant}(value) = self {{\n            value.check_patterns(path, issues);\n        }}\n"
                        ));
                    } else {
                        out.push_str("        match self {\n");
                        for variant in &variants {
                            out.push_str(&format!(
                                "            Self::{variant}(value) => value.check_patterns(path, issues),\n"
                            ));
                        }
                        if variants.len() < def.variants.len() {
                            out.push_str("            _ => {}\n");
                        }
                        out.push_str("        }\n");
                    }
                    out.push_str("    }\n}\n");
                }
            }
        }
    }

    pub fn enum_def(&self, def: &EnumDef) -> String {
        let mut out = String::from("string_enum! {\n");
        out.push_str(&doc(def.doc.as_deref().unwrap_or(&format!("Values of `{}`.", def.name)), "    "));
        out.push_str(&format!("    pub enum {} {{\n", def.name));
        let mut taken = BTreeSet::new();
        for value in &def.values {
            let mut variant = variant_ident(value);
            while !taken.insert(variant.clone()) {
                variant.push('2');
            }
            let text = def.value_docs.get(value).cloned().unwrap_or_else(|| format!("`{value}`."));
            out.push_str(&doc(&text, "        "));
            out.push_str(&format!("        {variant} = {},\n", serde_json::to_string(value).expect("string")));
        }
        out.push_str("    }\n}\n");
        out
    }

    /// Whether a params or input field is stored as an `Option`.
    pub fn is_optional(&self, field: &Field) -> bool {
        !field.required || field.nullable
    }

    pub fn model(&self, model: &Model) -> String {
        match model.role {
            Role::Output => self.output_model(model),
            Role::Input => self.input_model(model),
        }
    }

    fn fields<'m>(&self, model: &'m Model) -> Vec<(&'m Field, String, String)> {
        let mut taken = BTreeSet::new();
        model
            .fields
            .iter()
            .filter(|f| !self.tags.contains(&(model.name.clone(), f.name.clone())))
            .map(|f| {
                let mut ident = field_ident(&f.name);
                while !taken.insert(ident.clone()) {
                    ident.push('_');
                }
                let mut rust =
                    self.rust_type(&f.ty, &format!("{}{}", model.name, pascal(&sanitize(&f.name))), model.role);
                if rust == model.name {
                    rust = format!("Box<{rust}>");
                }
                (f, ident, rust)
            })
            .collect()
    }

    fn rename(field: &Field, ident: &str) -> Option<String> {
        let bare = ident.trim_start_matches("r#");
        (bare != field.name).then(|| format!("rename = {}", serde_json::to_string(&field.name).expect("string")))
    }

    fn output_model(&self, model: &Model) -> String {
        let mut out = doc(model.doc.as_deref().unwrap_or(&format!("`{}`.", model.name)), "");
        let fields = self.fields(model);
        let redacted = has_sensitive(&fields);
        let debug = if redacted { "" } else { "Debug, " };
        out.push_str(&format!("#[derive({debug}Clone, PartialEq, Serialize, Deserialize)]\n#[non_exhaustive]\n"));
        out.push_str(&format!("pub struct {} {{\n", model.name));
        for (field, ident, rust) in fields.iter().map(|(f, i, r)| (*f, i.clone(), r.clone())) {
            if let Some(text) = &field.doc {
                out.push_str(&doc(text, "    "));
            }
            let mut attrs: Vec<String> = Self::rename(field, &ident).into_iter().collect();
            let ty = if field.required && !field.nullable {
                if field.default.is_some() && defaultable(&rust) {
                    attrs.push("default".into());
                }
                rust
            } else {
                attrs.push("default".into());
                attrs.push("skip_serializing_if = \"Option::is_none\"".into());
                format!("Option<{rust}>")
            };
            if !attrs.is_empty() {
                out.push_str(&format!("    #[serde({})]\n", attrs.join(", ")));
            }
            out.push_str(&format!("    pub {ident}: {ty},\n"));
        }
        out.push_str("}\n");
        if redacted {
            out.push_str(&debug_impl(&model.name, &fields));
        }
        out
    }

    fn input_model(&self, model: &Model) -> String {
        let fields = self.fields(model);
        let mixed = model.is_params
            && model.fields.iter().any(|f| f.location == Some(Location::Body))
            && model.fields.iter().any(|f| f.location == Some(Location::Query));
        let has_required = fields.iter().any(|(f, _, _)| f.required);
        let mut out = doc(model.doc.as_deref().unwrap_or(&format!("`{}`.", model.name)), "");
        let redacted = has_sensitive(&fields);
        let debug = if redacted { "" } else { "Debug, " };
        let derives = if has_required {
            format!("{debug}Clone, PartialEq, Serialize")
        } else {
            format!("{debug}Clone, Default, PartialEq, Serialize")
        };
        out.push_str(&format!("#[derive({derives})]\n#[non_exhaustive]\npub struct {} {{\n", model.name));
        let mut new_args = Vec::new();
        let mut new_body = Vec::new();
        let mut setters = String::new();
        for (field, ident, rust) in &fields {
            if let Some(text) = &field.doc {
                out.push_str(&doc(text, "    "));
            }
            let mut attrs: Vec<String> = Self::rename(field, ident).into_iter().collect();
            let skip = mixed && field.location == Some(Location::Query);
            if skip {
                attrs.push("skip".into());
            }
            let ty = match (field.required, field.nullable) {
                (true, false) => {
                    new_args.push(format!("{ident}: impl Into<{rust}>"));
                    new_body.push(format!("{ident}: {ident}.into()"));
                    rust.clone()
                }
                (true, true) => {
                    new_args.push(format!("{ident}: Option<{rust}>"));
                    new_body.push(ident.clone());
                    format!("Option<{rust}>")
                }
                (false, nullable) => {
                    if !skip {
                        attrs.push("skip_serializing_if = \"Option::is_none\"".into());
                    }
                    new_body.push(format!("{ident}: None"));
                    let setter = setter_name(ident);
                    let field_doc = field
                        .doc
                        .as_deref()
                        .map(|d| doc(d, "    "))
                        .unwrap_or_else(|| format!("    /// Sets `{}`.\n", field.name));
                    if nullable {
                        setters.push_str(&format!(
                            "\n{field_doc}    pub fn {setter}(mut self, value: Option<{rust}>) -> Self {{\n        self.{ident} = Some(value);\n        self\n    }}\n"
                        ));
                        format!("Option<Option<{rust}>>")
                    } else {
                        setters.push_str(&format!(
                            "\n{field_doc}    pub fn {setter}(mut self, value: impl Into<{rust}>) -> Self {{\n        self.{ident} = Some(value.into());\n        self\n    }}\n"
                        ));
                        format!("Option<{rust}>")
                    }
                }
            };
            if !attrs.is_empty() {
                out.push_str(&format!("    #[serde({})]\n", attrs.join(", ")));
            }
            out.push_str(&format!("    pub {ident}: {ty},\n"));
        }
        out.push_str("}\n\n");
        if redacted {
            out.push_str(&debug_impl(&model.name, &fields));
            out.push('\n');
        }
        out.push_str(&format!("impl {} {{\n", model.name));
        let summary = if has_required {
            "Starts from the required fields, with every optional field unset."
        } else {
            "Starts with every field unset."
        };
        out.push_str(&format!("    /// {summary}\n"));
        if new_args.len() > 7 {
            out.push_str("    #[allow(clippy::too_many_arguments)]\n");
        }
        let signature = format!("    pub fn new({}) -> Self {{\n", new_args.join(", "));
        if signature.len() > 121 {
            out.push_str("    pub fn new(\n");
            for arg in &new_args {
                out.push_str(&format!("        {arg},\n"));
            }
            out.push_str("    ) -> Self {\n");
        } else {
            out.push_str(&signature);
        }
        if new_body.is_empty() {
            out.push_str("        Self {}\n");
        } else {
            out.push_str("        Self {\n");
            for entry in &new_body {
                out.push_str(&format!("            {entry},\n"));
            }
            out.push_str("        }\n");
        }
        out.push_str("    }\n");
        out.push_str(&setters);
        if self.g.checked.contains(&model.name) {
            out.push_str(&self.check_patterns(&fields));
        }
        out.push_str("}\n");
        out
    }

    /// The method that checks the patterns of an input model and of the models it holds.
    fn check_patterns(&self, fields: &[(&Field, String, String)]) -> String {
        let mut out = String::from(
            "\n    /// Adds an issue for every pattern a field breaks. `path` leads to this object: `\"\"` or `\"address.\"`.\n    pub(crate) fn check_patterns(&self, path: &str, issues: &mut Vec<String>) {\n",
        );
        for (field, ident, _) in fields {
            let label = format!("{{path}}{}", field.name.replace('{', "{{").replace('}', "}}"));
            let checks = self.pattern_checks(&field.ty, field.constraints.pattern.as_ref(), &label);
            if checks.is_empty() {
                continue;
            }
            let binding = match (field.required, field.nullable) {
                (true, false) => {
                    out.push_str(&format!("        {{ let value = &self.{ident}; {checks} }}\n"));
                    continue;
                }
                (false, true) => "Some(Some(value))",
                _ => "Some(value)",
            };
            out.push_str(&format!("        if let {binding} = &self.{ident} {{ {checks} }}\n"));
        }
        out.push_str("    }\n");
        out
    }
}

/// Wire names whose values never show in `{:?}`: card data, secrets and credentials.
const SENSITIVE_FIELDS: &[&str] = &[
    "pan",
    "cvv",
    "cvc",
    "card_number",
    "secret",
    "password",
    "api_key",
    "credentials",
    "private_key",
    "client_secret",
    "access_token",
    "refresh_token",
];

fn has_sensitive(fields: &[(&Field, String, String)]) -> bool {
    fields.iter().any(|(f, _, _)| SENSITIVE_FIELDS.contains(&f.name.to_ascii_lowercase().as_str()))
}

/// A `Debug` impl that prints `"[redacted]"` for sensitive fields.
fn debug_impl(name: &str, fields: &[(&Field, String, String)]) -> String {
    let mut out = format!(
        "impl std::fmt::Debug for {name} {{\n    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {{\n        f.debug_struct(\"{name}\")\n"
    );
    for (field, ident, _) in fields {
        let label = ident.trim_start_matches("r#");
        if SENSITIVE_FIELDS.contains(&field.name.to_ascii_lowercase().as_str()) {
            out.push_str(&format!("            .field(\"{label}\", &\"[redacted]\")\n"));
        } else {
            out.push_str(&format!("            .field(\"{label}\", &self.{ident})\n"));
        }
    }
    out.push_str("            .finish()\n    }\n}\n");
    out
}

fn setter_name(ident: &str) -> String {
    if ident == "new" { "set_new".into() } else { ident.to_owned() }
}

/// Every (model, field) that is the tag of a discriminated union.
fn discriminated_variants(api: &Api) -> HashSet<(String, String)> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doc_escapes_html_outside_code() {
        let text = doc("Use `crypto:<asset>` or crypto:<asset>@<network>.\n```\na <b>\n```", "");
        assert!(text.contains("`crypto:<asset>`"));
        assert!(text.contains(r"crypto:\<asset>@\<network>"));
        assert!(text.contains("/// a <b>"));
    }
}
