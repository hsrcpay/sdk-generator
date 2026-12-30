//! Python emitter: a typed SDK on httpx with sync and async clients.
//!
//! Layout of the output (paths relative to the target's `out`; `<m>` is the import name):
//!
//! ```text
//! src/<m>/{_errors,_http,_keys,_validation,webhooks}.py   runtime (templates)
//! src/<m>/types/<module>.py                               TypedDicts and Literal enums
//! src/<m>/resources/<module>.py                           resources: sync, async and raw-response classes
//! src/<m>/_schemas.py                                     the input contract, read by the validator
//! src/<m>/_client.py, __init__.py, _version.py, py.typed  clients and exports
//! pyproject.toml                                          generated; keeps the version already in the output
//! README.md                                               scaffold, written once
//! ```

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use sdkgen_core::builder::SHARED_MODULE;
use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::ir::{Api, Client, EnumDef, Field, Method, Model, Resource, Response, Role, TypeRef};
use sdkgen_core::naming::{sanitize, shouty, snake};
use sdkgen_core::pattern::{Dialect, request_patterns};
use sdkgen_core::support::{error_classes, field_spec, input_spec, limit_blank_lines, manifest_value, seconds};
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};
use serde_json::{Value, json};

/// The Python emitter.
pub struct PythonEmitter;

const TEMPLATES: &[(&str, &str)] = &[
    ("pyproject.toml", include_str!("../templates/pyproject.toml")),
    ("README.md", include_str!("../templates/README.md")),
    ("package/_errors.py", include_str!("../templates/package/_errors.py")),
    ("package/_http.py", include_str!("../templates/package/_http.py")),
    ("package/_keys.py", include_str!("../templates/package/_keys.py")),
    ("package/_validation.py", include_str!("../templates/package/_validation.py")),
    ("package/webhooks.py", include_str!("../templates/package/webhooks.py")),
];

const OPTIONS: &[(&str, &str, &str)] = &[
    ("user_agent", "<slug>-python", "User-Agent product token"),
    ("module", "<package, snake case>", "Import name of the package (`import <module>`)"),
    ("scaffold", "true", "Write README.md when missing"),
];

impl Emitter for PythonEmitter {
    fn id(&self) -> &'static str {
        "python"
    }

    fn description(&self) -> &'static str {
        "Python SDK (httpx, sync + async clients, TypedDict types, argument validation)"
    }

    fn templates(&self) -> &'static [(&'static str, &'static str)] {
        TEMPLATES
    }

    fn options(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        OPTIONS
    }

    fn emit(&self, ctx: &EmitContext<'_>) -> Result<Vec<GeneratedFile>> {
        Generator::new(ctx)?.run()
    }
}

const KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del",
    "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "nonlocal",
    "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Names the generated modules import; a model with one of these names gets a `Model` suffix.
const RESERVED_TYPES: &[&str] = &[
    "Any",
    "Dict",
    "List",
    "Optional",
    "Union",
    "Literal",
    "Required",
    "TypeAlias",
    "TypedDict",
    "TYPE_CHECKING",
    "Metadata",
    "NotGiven",
    "Request",
    "RequestOptions",
    "APIResponse",
    "SyncPage",
    "AsyncPage",
];

/// A Python identifier for a wire name: `from` → `from_`, `methodKinds` → `method_kinds`, `3ds` → `n_3ds`.
pub fn py_ident(wire: &str) -> String {
    let mut ident = snake(&sanitize(wire));
    if ident.is_empty() {
        ident = "field".into();
    }
    if KEYWORDS.contains(&ident.as_str()) { format!("{ident}_") } else { ident }
}

fn is_plain_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !KEYWORDS.contains(&name)
}

/// A docstring body, indented; quotes and backslashes are escaped.
fn docstring(text: &str, indent: &str) -> String {
    let text = text.trim().replace('\\', "\\\\").replace("\"\"\"", "\\\"\\\"\\\"");
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() == 1 && lines[0].len() + indent.len() + 6 <= 120 {
        let line = lines[0];
        let line = if line.ends_with('"') { format!("{line} ") } else { line.to_owned() };
        return format!("{indent}\"\"\"{line}\"\"\"\n");
    }
    let mut out = format!("{indent}\"\"\"");
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
            if !line.trim().is_empty() {
                out.push_str(indent);
            }
        }
        out.push_str(line.trim_end());
    }
    out.push_str(&format!("\n{indent}\"\"\"\n"));
    out
}

/// `#:` comment lines (attribute docs read by Sphinx and IDEs).
fn attr_doc(text: &str, indent: &str) -> String {
    text.trim().lines().map(|line| format!("{indent}#: {}\n", line.trim_end()).replace("#: \n", "#:\n")).collect()
}

/// Whether `word` appears in `text` as a whole identifier.
fn uses(text: &str, word: &str) -> bool {
    let bytes = text.as_bytes();
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut start = 0;
    while let Some(found) = text[start..].find(word) {
        let i = start + found;
        let end = i + word.len();
        let before = i == 0 || !is_ident(bytes[i - 1]);
        let after = end >= bytes.len() || !is_ident(bytes[end]);
        if before && after {
            return true;
        }
        start = end;
    }
    false
}

/// A JSON value as a Python literal.
pub fn py_literal(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => serde_json::to_string(s).expect("string"),
        Value::Array(items) => format!("[{}]", items.iter().map(py_literal).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", serde_json::to_string(k).expect("string"), py_literal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// One argument of a generated method.
struct Arg {
    ident: String,
    wire: String,
    ty: String,
    required: bool,
    doc: Option<String>,
}

struct Generator<'a> {
    api: &'a Api,
    ctx: &'a EmitContext<'a>,
    header: String,
    module: String,
    prefix: String,
    /// Request patterns as `re` reads them.
    patterns: BTreeMap<String, String>,
}

impl<'a> Generator<'a> {
    fn new(ctx: &'a EmitContext<'a>) -> Result<Self> {
        let distribution = ctx.target.package.clone().unwrap_or_else(|| ctx.api.project.slug.clone());
        Ok(Self {
            api: ctx.api,
            ctx,
            header: format!(
                "# {GENERATED_MARKER}\n# sdkgen {}, {} API {}.",
                ctx.generator_version, ctx.api.project.name, ctx.api.project.api_version
            ),
            module: ctx.option("module", snake(&distribution))?,
            prefix: ctx.api.project.prefix.clone(),
            patterns: request_patterns(ctx.api, Dialect::Python)?,
        })
    }

    fn distribution(&self) -> String {
        self.ctx.target.package.clone().unwrap_or_else(|| self.api.project.slug.clone())
    }

    fn run(&self) -> Result<Vec<GeneratedFile>> {
        let root = format!("src/{}", self.module);
        let mut files = Vec::new();
        let context = self.template_context()?;
        for (path, _) in TEMPLATES {
            if *path == "package/webhooks.py" && !self.api.webhooks.enabled {
                continue;
            }
            let text = pep8(&self.ctx.templates.render(path, &context)?);
            match path.strip_prefix("package/") {
                Some(rest) => files.push(GeneratedFile::new(format!("{root}/{rest}"), text)),
                None if *path == "README.md" => {
                    if self.ctx.option("scaffold", true)? {
                        files.push(GeneratedFile::scaffold(*path, text));
                    }
                }
                None => files.push(GeneratedFile::new(*path, text)),
            }
        }
        files.push(GeneratedFile::new(format!("{root}/py.typed"), format!("{}\n", self.header)));
        files.push(GeneratedFile::new(
            format!("{root}/_version.py"),
            format!(
                "{}\n\nVERSION = {}  # x-release-please-version\n",
                self.header,
                serde_json::to_string(&self.version())?
            ),
        ));
        files.push(GeneratedFile::new(format!("{root}/_schemas.py"), self.schemas_file()));

        let mut type_modules = Vec::new();
        let mut resource_modules = Vec::new();
        for module in &self.api.modules {
            let name = self.module_file(&module.name);
            files.push(GeneratedFile::new(format!("{root}/types/{name}.py"), self.types_file(&module.name)));
            type_modules.push(name.clone());
            let resources = self.module_resources(&module.name);
            if !resources.is_empty() {
                files.push(GeneratedFile::new(
                    format!("{root}/resources/{name}.py"),
                    self.resources_file(&module.name, &resources),
                ));
                resource_modules.push((name, resources));
            }
        }
        if !self.api.modules.iter().any(|m| m.name == SHARED_MODULE) {
            files.push(GeneratedFile::new(format!("{root}/types/shared.py"), self.types_file(SHARED_MODULE)));
            type_modules.insert(0, "shared".into());
        }
        let mut types_init = format!("{}\n\"\"\"Types of the request and response objects.\"\"\"\n\n", self.header);
        for name in &type_modules {
            types_init.push_str(&format!("from .{name} import *  # noqa: F403\n"));
        }
        files.push(GeneratedFile::new(format!("{root}/types/__init__.py"), types_init));
        let mut resources_init = format!("{}\n\"\"\"Resource classes.\"\"\"\n\n", self.header);
        let mut all = Vec::new();
        for (name, resources) in &resource_modules {
            let mut classes = Vec::new();
            for resource in resources {
                for variant in &VARIANTS {
                    classes.push(self.class_name(resource, variant));
                }
            }
            resources_init.push_str(&import_line(&format!(".{name}"), &classes));
            all.extend(classes);
        }
        all.sort();
        resources_init.push_str(&format!("\n__all__ = {}\n", py_list(&all)));
        files.push(GeneratedFile::new(format!("{root}/resources/__init__.py"), resources_init));
        files.push(GeneratedFile::new(format!("{root}/_client.py"), self.client_file()));
        files.push(GeneratedFile::new(format!("{root}/__init__.py"), self.init_file()));
        Ok(files)
    }

    fn version(&self) -> String {
        self.ctx
            .target
            .version
            .clone()
            .or_else(|| self.ctx.existing("pyproject.toml").and_then(|text| manifest_value(&text, "version")))
            .unwrap_or_else(|| "0.1.0".into())
    }

    fn template_context(&self) -> Result<Value> {
        let api = self.api;
        let keys: Vec<Value> = api
            .auth
            .keys
            .iter()
            .map(|(name, def)| {
                let client = api.clients.iter().find(|c| c.key.as_deref() == Some(name)).map(|c| self.client_class(c));
                let example = def
                    .example
                    .clone()
                    .unwrap_or_else(|| def.prefixes.iter().map(|p| format!("{p}...")).collect::<Vec<_>>().join(" or "));
                json!({ "name": name, "const": shouty(name), "prefixes": def.prefixes, "example": example,
                        "browser_safe": def.browser_safe, "client": client })
            })
            .collect();
        let classes: Vec<Value> = error_classes(api)
            .into_iter()
            .map(|c| {
                let test = if c.min == c.max {
                    format!("status == {}", c.min)
                } else {
                    format!("{} <= status <= {}", c.min, c.max)
                };
                json!({ "name": c.name, "test": test, "doc": c.doc })
            })
            .collect();
        Ok(json!({
            "header": self.header,
            "marker": GENERATED_MARKER,
            "prefix": self.prefix,
            "project": api.project,
            "http": api.http,
            "timeout_s": seconds(api.http.timeout_ms),
            "retry_delay_s": seconds(api.http.retry_delay_ms),
            "max_backoff_s": seconds(api.http.max_backoff_ms),
            "auth": api.auth,
            "auth_prefix": if api.auth.scheme.is_empty() { String::new() } else { format!("{} ", api.auth.scheme) },
            "keys": keys,
            "api_version": api.api_version,
            "idempotency": api.idempotency,
            "webhooks": api.webhooks,
            "data_field": api.data_field,
            "page_items": api.page_items,
            "page_fields": api.page_fields,
            "error_classes": classes,
            "error_codes": api.errors.codes.iter().map(|c| json!({ "const": shouty(c), "value": c })).collect::<Vec<_>>(),
            "user_agent": self.ctx.option("user_agent", format!("{}-python", api.project.slug))?,
            "distribution": self.distribution(),
            "module": self.module,
            "version": self.version(),
            "repository": self.ctx.target.repository,
            "client_class": api.clients.first().map(|c| self.client_class(c)).unwrap_or_else(|| format!("{}Client", self.prefix)),
        }))
    }

    // ------------------------------------------------------------ naming

    fn client_class(&self, client: &Client) -> String {
        format!("{}{}", self.prefix, client.name)
    }

    fn module_file(&self, module: &str) -> String {
        py_ident(module)
    }

    fn type_name(&self, name: &str) -> String {
        if RESERVED_TYPES.contains(&name) { format!("{name}Model") } else { name.to_owned() }
    }

    fn resource_class(&self, resource: &Resource) -> String {
        let name = resource.class_name.clone();
        if self.api.models.contains_key(&name)
            || self.api.enums.contains_key(&name)
            || RESERVED_TYPES.contains(&name.as_str())
        {
            format!("{name}Resource")
        } else {
            name
        }
    }

    fn class_name(&self, resource: &Resource, variant: &Variant) -> String {
        format!("{}{}{}", variant.prefix, self.resource_class(resource), variant.suffix)
    }

    /// Resources of a module, children first.
    fn module_resources(&self, module: &str) -> Vec<&'a Resource> {
        self.api.all_resources().into_iter().filter(|r| r.module == module).collect()
    }

    // ------------------------------------------------------------ types

    /// A Python type annotation. `names` collects the named types it refers to, by module.
    fn py_type(&self, ty: &TypeRef, names: &mut BTreeMap<String, BTreeSet<String>>) -> String {
        match ty {
            TypeRef::String { .. } => "str".into(),
            TypeRef::Integer => "int".into(),
            TypeRef::Number => "float".into(),
            TypeRef::Boolean => "bool".into(),
            TypeRef::Any => "Any".into(),
            TypeRef::Literal { value } => match value {
                Value::String(_) | Value::Bool(_) => format!("Literal[{}]", py_literal(value)),
                Value::Number(n) if n.is_i64() => format!("Literal[{n}]"),
                _ => "Any".into(),
            },
            TypeRef::Array { items } => format!("List[{}]", self.py_type(items, names)),
            TypeRef::Map { values } => format!("Dict[str, {}]", self.py_type(values, names)),
            TypeRef::Model { name } | TypeRef::Enum { name } => {
                let module = self.api.module_of(name).unwrap_or(SHARED_MODULE).to_owned();
                let ident = self.type_name(name);
                names.entry(module).or_default().insert(ident.clone());
                ident
            }
            TypeRef::Shared { name } => match name.as_str() {
                "Instant" | "Id" => "str".into(),
                "MinorAmount" => "int".into(),
                "Metadata" => {
                    names.entry(SHARED_MODULE.into()).or_default().insert("Metadata".into());
                    "Metadata".into()
                }
                _ => "Any".into(),
            },
            TypeRef::Union { variants, .. } => {
                let mut rendered: Vec<String> = Vec::new();
                for variant in variants {
                    let t = self.py_type(variant, names);
                    if !rendered.contains(&t) {
                        rendered.push(t);
                    }
                }
                if rendered.len() == 1 { rendered.remove(0) } else { format!("Union[{}]", rendered.join(", ")) }
            }
        }
    }

    fn field_type(&self, field: &Field, names: &mut BTreeMap<String, BTreeSet<String>>) -> String {
        let ty = self.py_type(&field.ty, names);
        if field.nullable { format!("Optional[{ty}]") } else { ty }
    }

    fn typed_dict(&self, model: &Model, names: &mut BTreeMap<String, BTreeSet<String>>) -> String {
        let name = self.type_name(&model.name);
        let doc = model.doc.clone().unwrap_or_else(|| format!("`{}`.", model.name));
        let class_syntax = model.fields.iter().all(|f| is_plain_ident(&f.name));
        let mut out = String::new();
        if class_syntax {
            out.push_str(&format!("class {name}(TypedDict, total=False):\n"));
            out.push_str(&docstring(&doc, "    "));
            out.push('\n');
            for field in &model.fields {
                let ty = self.field_type(field, names);
                let ty = if field.required { format!("Required[{ty}]") } else { ty };
                if let Some(text) = &field.doc {
                    out.push('\n');
                    out.push_str(&attr_doc(text, "    "));
                }
                out.push_str(&format!("    {}: {ty}\n", field.name));
            }
        } else {
            out.push_str(&attr_doc(&doc, ""));
            out.push_str(&format!(
                "{name} = TypedDict(\n    {},\n    {{\n",
                serde_json::to_string(&name).expect("string")
            ));
            for field in &model.fields {
                let ty = self.field_type(field, names);
                let ty = if field.required { format!("Required[{ty}]") } else { ty };
                out.push_str(&format!(
                    "        {}: {},\n",
                    serde_json::to_string(&field.name).expect("string"),
                    py_literal(&Value::String(ty))
                ));
            }
            out.push_str("    },\n    total=False,\n)\n");
        }
        out
    }

    fn enum_alias(&self, def: &EnumDef) -> String {
        let mut out = attr_doc(def.doc.as_deref().unwrap_or(&format!("Values of `{}`.", def.name)), "");
        let values: Vec<String> = def.values.iter().map(|v| serde_json::to_string(v).expect("string")).collect();
        out.push_str(&format!("{}: TypeAlias = Literal[{}]\n", self.type_name(&def.name), values.join(", ")));
        out
    }

    fn types_file(&self, module: &str) -> String {
        let def = self.api.modules.iter().find(|m| m.name == module);
        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut body = String::new();
        let mut exported = Vec::new();
        if module == SHARED_MODULE {
            body.push_str("\n#: Your key-value data on an object.\nMetadata: TypeAlias = Dict[str, Any]\n");
            exported.push("Metadata".to_owned());
        }
        if let Some(def) = def {
            for name in &def.enums {
                body.push('\n');
                body.push_str(&self.enum_alias(&self.api.enums[name]));
                exported.push(self.type_name(name));
            }
            for name in &def.models {
                body.push_str("\n\n\n");
                body.push_str(&self.typed_dict(&self.api.models[name], &mut names));
                exported.push(self.type_name(name));
            }
        }
        names.remove(module);
        let mut out = format!("{}\n", self.header);
        let title = if module == SHARED_MODULE {
            "Types shared by every resource.".to_owned()
        } else {
            format!("Types of the `{module}` API.")
        };
        out.push_str(&format!("\"\"\"{title}\"\"\"\n\nfrom __future__ import annotations\n\n"));
        let typing: Vec<&str> =
            ["Any", "Dict", "List", "Optional", "Union"].into_iter().filter(|w| uses(&body, w)).collect();
        let mut needs_checking = !names.is_empty();
        let mut typing_line: Vec<&str> = Vec::new();
        if needs_checking {
            typing_line.push("TYPE_CHECKING");
        }
        typing_line.extend(typing);
        if !typing_line.is_empty() {
            out.push_str(&format!("from typing import {}\n\n", typing_line.join(", ")));
        }
        let ext: Vec<&str> =
            ["Literal", "Required", "TypeAlias", "TypedDict"].into_iter().filter(|w| uses(&body, w)).collect();
        if !ext.is_empty() {
            out.push_str(&format!("from typing_extensions import {}\n", ext.join(", ")));
        }
        if needs_checking {
            out.push_str("\nif TYPE_CHECKING:\n");
            for (other, idents) in &names {
                let line =
                    import_line(&format!(".{}", self.module_file(other)), &idents.iter().cloned().collect::<Vec<_>>());
                out.push_str(&indent(&line, "    "));
            }
            needs_checking = false;
        }
        let _ = needs_checking;
        exported.sort();
        out.push_str(&format!("\n__all__ = {}\n", py_list(&exported)));
        out.push_str(&body);
        pep8(&out)
    }

    // ------------------------------------------------------------ validation contract

    fn schemas_file(&self) -> String {
        let mut out = format!(
            "{}\n\"\"\"The input contract of the API: every request model, read by `_validation`.\"\"\"\n\nfrom typing import Any, Dict\n\nMODELS: Dict[str, Dict[str, Any]] = {{\n",
            self.header
        );
        for model in self.api.models.values().filter(|m| m.role == Role::Input) {
            out.push_str(&format!("    {}: {{\n", serde_json::to_string(&model.name).expect("string")));
            out.push_str(&format!("        \"open\": {},\n        \"fields\": {{\n", py_literal(&json!(model.open))));
            for field in &model.fields {
                out.push_str(&format!(
                    "            {}: {},\n",
                    serde_json::to_string(&field.name).expect("string"),
                    py_literal(&field_spec(self.api, field, &self.patterns))
                ));
            }
            out.push_str("        },\n    },\n");
        }
        out.push_str("}\n");
        out
    }

    // ------------------------------------------------------------ resources

    fn resources_file(&self, module: &str, resources: &[&Resource]) -> String {
        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut child_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut body = String::new();
        for resource in resources {
            for method in &resource.methods {
                body.push_str("\n\n\n");
                body.push_str(&self.builder_fn(resource, method));
            }
        }
        for resource in resources {
            for child in &resource.children {
                if child.module != module {
                    for variant in &VARIANTS {
                        child_imports.entry(child.module.clone()).or_default().insert(self.class_name(child, variant));
                    }
                }
            }
            for variant in &VARIANTS {
                body.push_str("\n\n\n");
                body.push_str(&self.resource_class_body(resource, variant, &mut names));
            }
        }
        let mut out = format!("{}\n", self.header);
        let top = resources.iter().find(|r| !r.id.contains('.')).or(resources.first());
        let title = top.and_then(|r| r.module_doc.clone()).unwrap_or_else(|| format!("The `{module}` API."));
        out.push_str(&docstring(&title, ""));
        out.push_str("\nfrom __future__ import annotations\n\n");
        let mut typing: Vec<&str> = Vec::new();
        if !names.is_empty() {
            typing.push("TYPE_CHECKING");
        }
        typing.extend(["Any", "Dict", "List", "Optional", "Union", "cast"].into_iter().filter(|w| uses(&body, w)));
        if !typing.is_empty() {
            out.push_str(&format!("from typing import {}\n\n", typing.join(", ")));
        }
        let ext: Vec<&str> = ["Literal", "deprecated"].into_iter().filter(|w| uses(&body, w)).collect();
        if !ext.is_empty() {
            out.push_str(&format!("from typing_extensions import {}\n\n", ext.join(", ")));
        }
        let runtime: Vec<&str> = [
            "NOT_GIVEN",
            "APIResponse",
            "AsyncHttpClient",
            "AsyncPage",
            "NotGiven",
            "Request",
            "RequestOptions",
            "SyncHttpClient",
            "SyncPage",
            "path_param",
            "prepare",
        ]
        .into_iter()
        .filter(|w| uses(&body, w))
        .collect();
        let runtime: Vec<String> = runtime.into_iter().map(str::to_owned).collect();
        out.push_str(&import_line(".._http", &runtime));
        for (other, classes) in &child_imports {
            out.push_str(&import_line(
                &format!(".{}", self.module_file(other)),
                &classes.iter().cloned().collect::<Vec<_>>(),
            ));
        }
        if !names.is_empty() {
            out.push_str("\nif TYPE_CHECKING:\n");
            for (other, idents) in &names {
                let line = import_line(
                    &format!("..types.{}", self.module_file(other)),
                    &idents.iter().cloned().collect::<Vec<_>>(),
                );
                out.push_str(&indent(&line, "    "));
            }
        }
        let mut exported: Vec<String> = resources
            .iter()
            .flat_map(|r| VARIANTS.iter().map(move |v| (r, v)))
            .map(|(r, v)| self.class_name(r, v))
            .collect();
        exported.sort();
        out.push_str(&format!("\n__all__ = {}\n", py_list(&exported)));
        out.push_str(&body);
        pep8(&out)
    }

    fn builder_name(resource: &Resource, method: &Method) -> String {
        let id: String = resource.id.chars().map(|c| if c == '.' || c == '@' || c == '-' { '_' } else { c }).collect();
        format!("_{}_{}", snake(&id), snake(&method.name))
    }

    fn label(resource: &Resource, method: &Method) -> String {
        format!("{}.{} params", resource.id.split('@').next().unwrap_or_default(), py_ident(&method.name))
    }

    /// Path arguments, then the body argument, then keyword arguments.
    fn args(
        &self,
        method: &Method,
        names: &mut BTreeMap<String, BTreeSet<String>>,
    ) -> (Vec<Arg>, Option<String>, Vec<Arg>) {
        let mut used: BTreeSet<String> =
            ["self", "request_options", "body", "request"].iter().map(|s| s.to_string()).collect();
        let mut path = Vec::new();
        for p in &method.path_params {
            let mut ident = py_ident(&p.name);
            while used.contains(&ident) {
                ident.push_str("_value");
            }
            used.insert(ident.clone());
            path.push(Arg { ident, wire: p.wire.clone(), ty: "str".into(), required: true, doc: None });
        }
        let body = method.body_type.as_ref().map(|ty| self.py_type(ty, names));
        let mut kwargs = Vec::new();
        if let Some(model) = method.params.as_ref().and_then(|p| self.api.models.get(p)) {
            for field in &model.fields {
                let mut ident = py_ident(&field.name);
                while used.contains(&ident) {
                    ident.push('_');
                }
                used.insert(ident.clone());
                let ty = self.field_type(field, names);
                kwargs.push(Arg {
                    ident,
                    wire: field.name.clone(),
                    ty,
                    required: field.required,
                    doc: field.doc.clone(),
                });
            }
        }
        kwargs.sort_by_key(|a| !a.required);
        (path, body, kwargs)
    }

    fn builder_fn(&self, resource: &Resource, method: &Method) -> String {
        let mut scratch = BTreeMap::new();
        let (path, body, kwargs) = self.args(method, &mut scratch);
        let mut params: Vec<String> = path.iter().map(|a| format!("{}: str", a.ident)).collect();
        if body.is_some() {
            params.push("body: Any".into());
        }
        params.extend(kwargs.iter().map(|a| format!("{}: Any", a.ident)));
        let mut path_expr = method.path.clone();
        for arg in &path {
            path_expr = path_expr.replace(
                &format!("{{{}}}", arg.wire),
                &format!(
                    "{{path_param({0}, {1})}}",
                    arg.ident,
                    py_literal(&Value::String(arg.ident.clone())).replace('"', "'")
                ),
            );
        }
        let path_expr = if path.is_empty() {
            serde_json::to_string(&method.path).expect("string")
        } else {
            format!("f{}", serde_json::to_string(&path_expr).expect("string"))
        };
        let given: Vec<String> = kwargs
            .iter()
            .map(|a| format!("{}: {}", serde_json::to_string(&a.wire).expect("string"), a.ident))
            .collect();
        let dict = format!("{{{}}}", given.join(", "));
        let dict = if dict.len() <= 110 {
            dict
        } else {
            format!("{{\n{}        }}", given.iter().map(|g| format!("            {g},\n")).collect::<String>())
        };
        let mut call = vec![serde_json::to_string(&method.http_method).expect("string"), path_expr, dict];
        if let Some(params) = &method.params {
            call.push(format!("model={}", serde_json::to_string(params).expect("string")));
        }
        if method.params.is_some() || method.body_type.is_some() {
            call.push(format!("label={}", serde_json::to_string(&Self::label(resource, method)).expect("string")));
        }
        if !method.query_fields.is_empty() {
            call.push(format!("query={}", py_tuple(&method.query_fields)));
        }
        if let Some(wrapper) = &method.body_wrapper {
            call.push(format!("body_wrapper={}", serde_json::to_string(wrapper).expect("string")));
        }
        if method.has_body() {
            call.push("empty_body=True".into());
        }
        if let Some(ty) = &method.body_type {
            call.push("body=body".into());
            call.push(format!("body_type={}", py_literal(&input_spec(self.api, ty))));
        }
        if method.idempotent {
            call.push("idempotent=True".into());
        }
        if !method.retry {
            call.push("retry=False".into());
        }
        if let Some(timeout_ms) = method.timeout_ms {
            call.push(format!("timeout={}", seconds(timeout_ms)));
        }
        let kind = match method.response {
            Response::Void => "void",
            Response::Data(_) => "data",
            Response::Page(_) => "page",
            Response::Raw => "raw",
        };
        call.push(format!("kind=\"{kind}\""));
        let mut out = format!("def {}({}) -> Request:\n", Self::builder_name(resource, method), params.join(", "));
        if out.len() > 121 {
            out = format!("def {}(\n", Self::builder_name(resource, method));
            for p in &params {
                out.push_str(&format!("    {p},\n"));
            }
            out.push_str(") -> Request:\n");
        }
        out.push_str("    return prepare(\n");
        for part in call {
            out.push_str(&format!("        {part},\n"));
        }
        out.push_str("    )\n");
        out
    }

    fn resource_class_body(
        &self,
        resource: &Resource,
        variant: &Variant,
        names: &mut BTreeMap<String, BTreeSet<String>>,
    ) -> String {
        let class = self.class_name(resource, variant);
        let http = if variant.is_async { "AsyncHttpClient" } else { "SyncHttpClient" };
        let mut out = format!("class {class}:\n");
        let fallback = format!("The `{}` API.", resource.id.replace('@', " "));
        let mut doc = resource.doc.clone().unwrap_or(fallback);
        if variant.raw {
            doc.push_str(
                "\n\nEvery method returns an `APIResponse`: the data together with the status, headers and request id.",
            );
        }
        out.push_str(&docstring(&doc, "    "));
        out.push_str(&format!("\n    def __init__(self, http: {http}) -> None:\n        self._http = http\n"));
        for child in &resource.children {
            out.push_str(&format!(
                "        self.{} = {}(http)\n",
                py_ident(&child.accessor),
                self.class_name(child, variant)
            ));
        }
        if !variant.raw {
            let raw =
                Variant { prefix: variant.prefix, suffix: "WithRawResponse", is_async: variant.is_async, raw: true };
            out.push_str(&format!(
                "\n    @property\n    def with_raw_response(self) -> {0}:\n        \"\"\"The same methods, returning the HTTP exchange with the data.\"\"\"\n        return {0}(self._http)\n",
                self.class_name(resource, &raw)
            ));
        }
        for method in &resource.methods {
            out.push('\n');
            out.push_str(&self.method(resource, method, variant, names));
        }
        out
    }

    fn method(
        &self,
        resource: &Resource,
        method: &Method,
        variant: &Variant,
        names: &mut BTreeMap<String, BTreeSet<String>>,
    ) -> String {
        let (path, body, kwargs) = self.args(method, names);
        let mut args = vec!["self".to_owned()];
        args.extend(path.iter().map(|a| format!("{}: str", a.ident)));
        if let Some(ty) = &body {
            args.push(format!("body: {ty}"));
        }
        args.push("*".into());
        for a in &kwargs {
            if a.required {
                args.push(format!("{}: {}", a.ident, a.ty));
            } else {
                args.push(format!("{}: Union[{}, NotGiven] = NOT_GIVEN", a.ident, a.ty));
            }
        }
        args.push("request_options: Optional[RequestOptions] = None".into());
        let page = if variant.is_async { "AsyncPage" } else { "SyncPage" };
        let data = match &method.response {
            Response::Void => "None".to_owned(),
            Response::Raw => "Any".to_owned(),
            Response::Data(ty) => self.py_type(ty, names),
            Response::Page(ty) => format!("{page}[{}]", self.py_type(ty, names)),
        };
        let ret = if variant.raw { format!("APIResponse[{data}]") } else { data.clone() };
        let name = {
            let ident = py_ident(&method.name);
            if ident == "with_raw_response" { "with_raw_response_".to_owned() } else { ident }
        };
        let mut out = String::new();
        if let Some(message) = &method.deprecated {
            out.push_str(&format!("    @deprecated({})\n", serde_json::to_string(message).expect("string")));
        }
        let def = if variant.is_async { "async def" } else { "def" };
        let line = format!("    {def} {name}({}) -> {ret}:\n", args.join(", "));
        if line.len() <= 121 {
            out.push_str(&line);
        } else {
            out.push_str(&format!("    {def} {name}(\n"));
            for a in &args {
                out.push_str(&format!("        {a},\n"));
            }
            out.push_str(&format!("    ) -> {ret}:\n"));
        }
        let mut doc = method.doc.clone().unwrap_or_default();
        if !doc.is_empty() {
            doc.push_str("\n\n");
        }
        doc.push_str(&format!("`{} {}`", method.http_method, method.path));
        if let Some(message) = &method.deprecated {
            doc.push_str(&format!("\n\nDeprecated: {message}"));
        }
        let documented: Vec<&Arg> = kwargs.iter().filter(|a| a.doc.is_some()).collect();
        if !documented.is_empty() {
            doc.push_str("\n\nArgs:");
            for a in documented {
                let text = a.doc.as_deref().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                doc.push_str(&format!("\n    {}: {text}", a.ident));
            }
        }
        out.push_str(&docstring(&doc, "        "));
        let mut call_args: Vec<String> = path.iter().map(|a| a.ident.clone()).collect();
        if body.is_some() {
            call_args.push("body".into());
        }
        call_args.extend(kwargs.iter().map(|a| a.ident.clone()));
        let builder = Self::builder_name(resource, method);
        let request = format!("        request = {builder}({})\n", call_args.join(", "));
        if request.len() <= 121 {
            out.push_str(&request);
        } else {
            out.push_str(&format!("        request = {builder}(\n"));
            for a in &call_args {
                out.push_str(&format!("            {a},\n"));
            }
            out.push_str("        )\n");
        }
        let awaiting = if variant.is_async { "await " } else { "" };
        let call = if variant.raw { "call_raw" } else { "call" };
        let invoke = format!("{awaiting}self._http.{call}(request, request_options)");
        if variant.raw || !matches!(method.response, Response::Void | Response::Raw) {
            out.push_str(&format!("        return cast({}, {invoke})\n", serde_json::to_string(&ret).expect("string")));
        } else if matches!(method.response, Response::Raw) {
            out.push_str(&format!("        return {invoke}\n"));
        } else {
            out.push_str(&format!("        {invoke}\n"));
        }
        out
    }

    // ------------------------------------------------------------ clients and exports

    fn client_file(&self) -> String {
        let api = self.api;
        let mut out = format!("{}\n\"\"\"The clients.\"\"\"\n\nfrom __future__ import annotations\n\n", self.header);
        out.push_str("from types import TracebackType\nfrom typing import Mapping, Optional, Type\n\nimport httpx\n\n");
        out.push_str("from ._http import AsyncHttpClient, SyncHttpClient\n");
        let mut keys = vec!["KeyKind", "resolve_key"];
        if api.auth.test_marker.is_some() {
            keys.push("is_test_key");
        }
        out.push_str(&format!("from ._keys import {}\n", keys.join(", ")));
        let mut by_module: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for client in &api.clients {
            for entry in &client.resources {
                if let Some(resource) = api.resource(&entry.resource) {
                    for variant in VARIANTS.iter().filter(|v| !v.raw) {
                        by_module
                            .entry(resource.module.clone())
                            .or_default()
                            .insert(self.class_name(resource, variant));
                    }
                }
            }
        }
        for (module, classes) in &by_module {
            out.push_str(&import_line(
                &format!(".resources.{}", self.module_file(module)),
                &classes.iter().cloned().collect::<Vec<_>>(),
            ));
        }
        let mut exported = Vec::new();
        for client in &api.clients {
            for is_async in [false, true] {
                out.push_str("\n\n\n");
                out.push_str(&self.client_class_body(client, is_async));
                exported.push(format!("{}{}", if is_async { "Async" } else { "" }, self.client_class(client)));
            }
        }
        out.push_str(&format!("\n\n__all__ = {}\n", py_list(&exported)));
        pep8(&out)
    }

    fn client_class_body(&self, client: &Client, is_async: bool) -> String {
        let api = self.api;
        let class = format!("{}{}", if is_async { "Async" } else { "" }, self.client_class(client));
        let option = py_ident(&client.key_option);
        let http_class = if is_async { "AsyncHttpClient" } else { "SyncHttpClient" };
        let httpx_class = if is_async { "httpx.AsyncClient" } else { "httpx.Client" };
        let mut out = format!("class {class}:\n");
        let fallback = format!("Client of the {} API.", api.project.name);
        out.push_str(&docstring(client.doc.as_deref().unwrap_or(&fallback), "    "));
        out.push('\n');
        let key_arg =
            if client.server_only { format!("{option}: Optional[str] = None") } else { format!("{option}: str") };
        let mut args = vec!["self".to_owned(), key_arg, "*".into(), "base_url: Optional[str] = None".into()];
        args.push("timeout: Optional[float] = None".into());
        args.push("max_retries: Optional[int] = None".into());
        args.push("retry_delay: Optional[float] = None".into());
        if api.api_version.header.is_some() {
            args.push("api_version: Optional[str] = None".into());
        }
        args.push("default_headers: Optional[Mapping[str, str]] = None".into());
        args.push(format!("http_client: Optional[{httpx_class}] = None"));
        out.push_str("    def __init__(\n");
        for a in &args {
            out.push_str(&format!("        {a},\n"));
        }
        out.push_str("    ) -> None:\n");
        let key_doc = client.key_doc.clone().unwrap_or_else(|| "API key.".into());
        let mut doc = format!("Checks the key and the settings; nothing is sent.\n\nArgs:\n    {option}: {key_doc}");
        if client.server_only {
            doc.push_str(&format!(" Default: the `{}` environment variable.", api.project.api_key_env));
        }
        doc.push_str(&format!(
            "\n    base_url: API origin. Default: `{}`.\n    timeout: Timeout of each attempt, in seconds. Default: `{}`, longer for the calls that need it.\n    max_retries: How many times a failed call is repeated when that is safe. `0` turns retries off.\n    retry_delay: Base delay of the exponential backoff, in seconds.",
            api.project.base_url,
            seconds(api.http.timeout_ms)
        ));
        if api.api_version.header.is_some() {
            doc.push_str(
                "\n    api_version: API version to request. Default: the version the types of this SDK describe.",
            );
        }
        doc.push_str("\n    default_headers: Headers sent with every request.\n    http_client: Your own httpx client (proxies, transports). Closing it stays your job.");
        out.push_str(&docstring(&doc, "        "));
        let kind = client.key.as_ref().map(|k| format!("KeyKind.{}", shouty(k))).unwrap_or_else(|| "None".into());
        out.push_str(&format!(
            "        key = resolve_key({option}, {kind}, {}, {}, from_env={})\n",
            serde_json::to_string(&class).expect("string"),
            serde_json::to_string(&option).expect("string"),
            if client.server_only { "True" } else { "False" }
        ));
        out.push_str(&format!("        self._http = {http_class}(\n            key,\n            http_client=http_client,\n            base_url=base_url,\n            timeout=timeout,\n            max_retries=max_retries,\n            retry_delay=retry_delay,\n"));
        if api.api_version.header.is_some() {
            out.push_str("            api_version=api_version,\n");
        }
        out.push_str("            default_headers=default_headers,\n        )\n");
        let variant = if is_async { &VARIANTS[2] } else { &VARIANTS[0] };
        let mut group: Option<&String> = None;
        for entry in &client.resources {
            let Some(resource) = api.resource(&entry.resource) else { continue };
            if entry.group.as_ref() != group {
                group = entry.group.as_ref();
                if let Some(g) = group {
                    out.push_str(&format!("        # {g}\n"));
                }
            }
            if let Some(text) = &resource.doc {
                out.push_str(&attr_doc(text, "        "));
            }
            out.push_str(&format!(
                "        self.{}: {1} = {1}(self._http)\n",
                py_ident(&entry.accessor),
                self.class_name(resource, variant)
            ));
        }
        if api.auth.test_marker.is_some() {
            out.push_str(&format!(
                "\n    @property\n    def is_test_mode(self) -> bool:\n        \"\"\"Whether this client works in the sandbox (its key contains `{}`).\"\"\"\n        return is_test_key(self._http.api_key)\n",
                api.auth.test_marker.clone().unwrap_or_default()
            ));
        }
        if is_async {
            out.push_str(&format!(
                "\n    async def close(self) -> None:\n        \"\"\"Closes the connection pool, unless it came from `http_client`.\"\"\"\n        await self._http.close()\n\n    async def __aenter__(self) -> \"{class}\":\n        return self\n\n    async def __aexit__(\n        self,\n        exc_type: Optional[Type[BaseException]],\n        exc: Optional[BaseException],\n        traceback: Optional[TracebackType],\n    ) -> None:\n        await self.close()\n"
            ));
        } else {
            out.push_str(&format!(
                "\n    def close(self) -> None:\n        \"\"\"Closes the connection pool, unless it came from `http_client`.\"\"\"\n        self._http.close()\n\n    def __enter__(self) -> \"{class}\":\n        return self\n\n    def __exit__(\n        self,\n        exc_type: Optional[Type[BaseException]],\n        exc: Optional[BaseException],\n        traceback: Optional[TracebackType],\n    ) -> None:\n        self.close()\n"
            ));
        }
        out
    }

    fn init_file(&self) -> String {
        let api = self.api;
        let mut out = format!("{}\n", self.header);
        out.push_str(&docstring(&api.project.description, ""));
        out.push('\n');
        let mut exported: Vec<String> = Vec::new();
        let mut clients = Vec::new();
        for client in &api.clients {
            clients.push(self.client_class(client));
            clients.push(format!("Async{}", self.client_class(client)));
        }
        clients.sort();
        out.push_str(&format!("from ._client import {}\n", clients.join(", ")));
        exported.extend(clients);
        let mut errors: Vec<String> = vec![
            format!("{}Error", self.prefix),
            "APIConnectionError".into(),
            "APIError".into(),
            "APITimeoutError".into(),
            "OutcomeUnknownError".into(),
            "ErrorKind".into(),
            "ValidationError".into(),
            "WebhookSignatureError".into(),
            "classify_error".into(),
            "is_retryable".into(),
            "make_api_error".into(),
        ];
        if !api.errors.codes.is_empty() {
            errors.push("ErrorCode".into());
        }
        errors.extend(error_classes(api).into_iter().map(|c| c.name));
        errors.sort();
        errors.dedup();
        out.push_str(&format!(
            "from ._errors import (\n{})\n",
            errors.iter().map(|e| format!("    {e},\n")).collect::<String>()
        ));
        exported.extend(errors);
        let mut http: Vec<String> = [
            "DEFAULT_BASE_URL",
            "NOT_GIVEN",
            "APIResponse",
            "AsyncPage",
            "NotGiven",
            "RequestOptions",
            "SyncPage",
            "new_idempotency_key",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        if api.api_version.header.is_some() {
            http.insert(0, "API_VERSION".into());
        }
        out.push_str(&format!("from ._http import {}\n", http.join(", ")));
        exported.extend(http);
        let mut keys = vec!["API_KEY_ENV".to_owned(), "KeyKind".into(), "detect_key_kind".into()];
        if api.auth.test_marker.is_some() {
            keys.push("is_test_key".into());
        }
        out.push_str(&format!("from ._keys import {}\n", keys.join(", ")));
        exported.extend(keys);
        out.push_str("from ._version import VERSION\n");
        exported.push("VERSION".into());
        if api.webhooks.enabled {
            out.push_str("from . import types, webhooks\n");
            exported.push("webhooks".into());
        } else {
            out.push_str("from . import types\n");
        }
        exported.push("types".into());
        exported.sort();
        out.push_str(&format!("\n__all__ = {}\n", py_list(&exported)));
        out
    }
}

/// One of the four classes generated for each resource.
struct Variant {
    prefix: &'static str,
    suffix: &'static str,
    is_async: bool,
    raw: bool,
}

const VARIANTS: [Variant; 4] = [
    Variant { prefix: "", suffix: "", is_async: false, raw: false },
    Variant { prefix: "", suffix: "WithRawResponse", is_async: false, raw: true },
    Variant { prefix: "Async", suffix: "", is_async: true, raw: false },
    Variant { prefix: "Async", suffix: "WithRawResponse", is_async: true, raw: true },
];

/// At most two blank lines in a row, as PEP 8 has them between top-level definitions.
fn pep8(text: &str) -> String {
    limit_blank_lines(text, 2)
}

/// `from <module> import a, b`, wrapped in parentheses when long.
fn import_line(module: &str, names: &[String]) -> String {
    let line = format!("from {module} import {}\n", names.join(", "));
    if line.len() <= 121 {
        return line;
    }
    format!("from {module} import (\n{})\n", names.iter().map(|n| format!("    {n},\n")).collect::<String>())
}

/// Every non-empty line indented.
fn indent(text: &str, prefix: &str) -> String {
    text.lines().map(|l| if l.is_empty() { "\n".to_owned() } else { format!("{prefix}{l}\n") }).collect()
}

/// A tuple literal of strings.
fn py_tuple(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| serde_json::to_string(s).expect("string")).collect();
    if quoted.len() == 1 { format!("({},)", quoted[0]) } else { format!("({})", quoted.join(", ")) }
}

/// A Python list literal of strings, wrapped one per line when long.
fn py_list(items: &[String]) -> String {
    let quoted: Vec<String> = items.iter().map(|s| serde_json::to_string(s).expect("string")).collect();
    let line = format!("[{}]", quoted.join(", "));
    if line.len() <= 100 {
        return line;
    }
    format!("[\n{}]", quoted.iter().map(|q| format!("    {q},\n")).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        assert_eq!(py_ident("from"), "from_");
        assert_eq!(py_ident("methodKinds"), "method_kinds");
        assert_eq!(py_ident("3ds"), "n_3ds");
        assert_eq!(py_ident("type"), "type");
        assert!(is_plain_ident("amount"));
        assert!(!is_plain_ident("content-type"));
        assert!(!is_plain_ident("from"));
    }

    #[test]
    fn literals_and_docs() {
        assert_eq!(py_literal(&json!({ "a": [true, null, 1.5, "x"] })), r#"{"a": [True, None, 1.5, "x"]}"#);
        assert_eq!(docstring("Says \"hi\"", "    "), "    \"\"\"Says \"hi\" \"\"\"\n");
        assert_eq!(docstring("a\n\nb", ""), "\"\"\"a\n\nb\n\"\"\"\n");
        assert!(uses("x: Dict[str, Any]", "Any"));
        assert!(!uses("AnyThing", "Any"));
    }
}
