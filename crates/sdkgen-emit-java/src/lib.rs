//! Java emitter: a Java 17+ SDK on `java.net.http` and Jackson, built with Gradle.
//!
//! Layout of the output (paths relative to the target's `out`; `<pkg>` is the package as a path):
//!
//! ```text
//! build.gradle.kts, settings.gradle.kts            generated
//! README.md                                        scaffold, written once
//! src/main/java/<pkg>/<Client>.java                one class per client, with a builder
//! src/main/java/<pkg>/<Name>Service.java           one class per resource
//! src/main/java/<pkg>/models/<Model>.java          records (responses), params with builders (requests), enums
//! src/main/java/<pkg>/<Class>Exception.java        one exception per status class
//! src/main/java/<pkg>/ErrorCode.java, Schemas.java documented error codes; the input contract
//! src/main/java/<pkg>/... (templates)              HTTP runtime, pages, keys, webhooks, exceptions
//! ```

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::Result;
use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::ir::{Api, Client, EnumDef, Method, Model, Resource, Response, Role, TypeRef};
use sdkgen_core::naming::{camel, pascal, sanitize, shouty};
use sdkgen_core::pattern::{Dialect, request_patterns};
use sdkgen_core::support::{error_classes, field_spec, input_spec, limit_blank_lines, union_tags};
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};
use serde_json::{Value, json};

/// The Java emitter.
pub struct JavaEmitter;

const TEMPLATES: &[(&str, &str)] = &[
    ("build.gradle.kts", include_str!("../templates/build.gradle.kts")),
    ("settings.gradle.kts", include_str!("../templates/settings.gradle.kts")),
    ("README.md", include_str!("../templates/README.md")),
    ("java/ApiException.java", include_str!("../templates/java/ApiException.java")),
    ("java/BaseException.java", include_str!("../templates/java/BaseException.java")),
    ("java/ConnectionException.java", include_str!("../templates/java/ConnectionException.java")),
    ("java/ErrorKind.java", include_str!("../templates/java/ErrorKind.java")),
    ("java/HttpTransport.java", include_str!("../templates/java/HttpTransport.java")),
    ("java/KeyKind.java", include_str!("../templates/java/KeyKind.java")),
    ("java/Page.java", include_str!("../templates/java/Page.java")),
    ("java/Params.java", include_str!("../templates/java/Params.java")),
    ("java/Request.java", include_str!("../templates/java/Request.java")),
    ("java/RequestOptions.java", include_str!("../templates/java/RequestOptions.java")),
    ("java/ResponseInfo.java", include_str!("../templates/java/ResponseInfo.java")),
    ("java/OutcomeUnknownException.java", include_str!("../templates/java/OutcomeUnknownException.java")),
    ("java/TimeoutException.java", include_str!("../templates/java/TimeoutException.java")),
    ("java/ValidationException.java", include_str!("../templates/java/ValidationException.java")),
    ("java/Validator.java", include_str!("../templates/java/Validator.java")),
    ("java/Webhook.java", include_str!("../templates/java/Webhook.java")),
    ("java/WebhookSignatureException.java", include_str!("../templates/java/WebhookSignatureException.java")),
];

const OPTIONS: &[(&str, &str, &str)] = &[
    ("group_id", "<package>", "Maven group id"),
    ("artifact_id", "<slug>-java", "Maven artifact id (and Gradle project name)"),
    ("user_agent", "<slug>-java", "User-Agent product token"),
    ("access_tokens", "false", "Server clients get `withAccessToken()`, for OAuth access tokens instead of an API key"),
    ("scaffold", "true", "Write README.md when missing"),
    ("extra_templates", "[]", "More template paths (from the templates dir) to render into the output"),
];

impl Emitter for JavaEmitter {
    fn id(&self) -> &'static str {
        "java"
    }

    fn description(&self) -> &'static str {
        "Java 17+ SDK on java.net.http and Jackson, built with Gradle"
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
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "void",
    "volatile",
    "while",
    "true",
    "false",
    "null",
    "var",
    "record",
    "yield",
    "sealed",
    "permits",
];

/// Names a model cannot take: the classes of the root package and the `java.lang` types the models use.
const RESERVED_TYPES: &[&str] = &[
    "ApiException",
    "Boolean",
    "Double",
    "ErrorCode",
    "ErrorKind",
    "HttpTransport",
    "KeyKind",
    "List",
    "Long",
    "Map",
    "Object",
    "OutcomeUnknownException",
    "Page",
    "Params",
    "Request",
    "RequestOptions",
    "ResponseInfo",
    "Schemas",
    "String",
    "Validator",
    "Webhook",
    "JsonNode",
    "Builder",
];

/// A Java identifier for a wire name: `refund_id` → `refundId`, `default` → `default_`, `3ds` → `n3ds`.
pub fn java_ident(wire: &str) -> String {
    let name = camel(&sanitize(wire));
    let name = match name.chars().next() {
        None => "value".into(),
        Some(c) if c.is_ascii_digit() => format!("n{name}"),
        Some(_) => name,
    };
    if KEYWORDS.contains(&name.as_str()) { format!("{name}_") } else { name }
}

/// A Java constant name: `succeeded` → `SUCCEEDED`, `3ds` → `VALUE_3DS`.
pub fn java_const(value: &str) -> String {
    let name = shouty(&sanitize(value));
    match name.chars().next() {
        None => "VALUE".into(),
        Some(c) if c.is_ascii_digit() => format!("VALUE_{name}"),
        Some(_) => name,
    }
}

/// A Java string literal.
fn jstr(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

/// A Javadoc block, indented. `{@code}` stays readable; `*/` is broken up.
fn javadoc(lines: &[String], indent: &str) -> String {
    let lines: Vec<String> = lines
        .iter()
        .flat_map(|l| if l.is_empty() { vec![String::new()] } else { l.lines().map(str::to_owned).collect() })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let escape = |l: &str| {
        let (lead, rest) = l.strip_prefix("<p>").map_or(("", l), |r| ("<p>", r));
        let html = html_text(rest);
        format!("{lead}{}", html.replace("*/", "*&#47;").replace('@', "{@literal @}").replace("{{@literal @}", "{@"))
    };
    if lines.len() == 1 && lines[0].len() + indent.len() + 7 <= 120 && !lines[0].starts_with('@') {
        return format!("{indent}/** {} */\n", escape(&lines[0]));
    }
    let mut out = format!("{indent}/**\n");
    for line in lines {
        if line.trim().is_empty() {
            out.push_str(&format!("{indent} *\n"));
        } else if line.starts_with('@') {
            out.push_str(&format!("{indent} * {}\n", line.replace("*/", "*&#47;")));
        } else {
            out.push_str(&format!("{indent} * {}\n", escape(line.trim_end())));
        }
    }
    out.push_str(&format!("{indent} */\n"));
    out
}

/// Escapes `&`, `<` and `>` for Javadoc HTML, except inside inline tags such as `{@code a < b}`.
fn html_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'@') => {
                depth += 1;
                out.push(c);
            }
            '{' if depth > 0 => {
                depth += 1;
                out.push(c);
            }
            '}' if depth > 0 => {
                depth -= 1;
                out.push(c);
            }
            '&' if depth == 0 => out.push_str("&amp;"),
            '<' if depth == 0 => out.push_str("&lt;"),
            '>' if depth == 0 => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

struct Generator<'a> {
    api: &'a Api,
    ctx: &'a EmitContext<'a>,
    header: String,
    package: String,
    prefix: String,
    tags: HashSet<(String, String)>,
    /// Option `access_tokens`.
    access_tokens: bool,
    /// Request patterns as Java reads them.
    patterns: BTreeMap<String, String>,
}

/// How a TypeRef is written in Java, and how its Jackson type is built at run time.
struct JType {
    text: String,
    /// A `JavaType` expression (`HttpTransport.type(Charge.class)`).
    runtime: String,
}

impl<'a> Generator<'a> {
    fn new(ctx: &'a EmitContext<'a>) -> Result<Self> {
        let api = ctx.api;
        let slug = sanitize(&api.project.slug).replace(['-', '_'], "").to_lowercase();
        Ok(Self {
            api,
            ctx,
            header: format!(
                "// {GENERATED_MARKER}\n// sdkgen {}, {} API {}.",
                ctx.generator_version, api.project.name, api.project.api_version
            ),
            package: ctx.target.package.clone().unwrap_or_else(|| format!("com.{slug}")),
            prefix: pascal(&api.project.prefix),
            tags: union_tags(api),
            access_tokens: ctx.option("access_tokens", false)?,
            patterns: request_patterns(api, Dialect::Java)?,
        })
    }

    fn src(&self, path: &str) -> String {
        format!("src/main/java/{}/{path}", self.package.replace('.', "/"))
    }

    fn models_package(&self) -> String {
        format!("{}.models", self.package)
    }

    fn run(&self) -> Result<Vec<GeneratedFile>> {
        let mut files = Vec::new();
        let context = self.template_context()?;
        for (path, _) in TEMPLATES {
            if *path == "java/Webhook.java" && !self.api.webhooks.enabled {
                continue;
            }
            let text = limit_blank_lines(&self.ctx.templates.render(path, &context)?, 1);
            match *path {
                "README.md" => {
                    if self.ctx.option("scaffold", true)? {
                        files.push(GeneratedFile::scaffold(*path, text));
                    }
                }
                "java/BaseException.java" => {
                    files.push(GeneratedFile::new(self.src(&format!("{}Exception.java", self.prefix)), text))
                }
                p if p.starts_with("java/") => files.push(GeneratedFile::new(self.src(&p["java/".len()..]), text)),
                _ => files.push(GeneratedFile::new(*path, text)),
            }
        }
        for extra in self.ctx.option::<Vec<String>>("extra_templates", Vec::new())? {
            let text = limit_blank_lines(&self.ctx.templates.render(&extra, &context)?, 1);
            files.push(GeneratedFile::new(extra, text));
        }
        for class in error_classes(self.api) {
            let name = exception_name(&class.name);
            let body = format!(
                "package {};\n\nimport com.fasterxml.jackson.databind.JsonNode;\nimport java.net.http.HttpHeaders;\nimport java.time.Duration;\n\n{}public final class {name} extends ApiException {{\n    private static final long serialVersionUID = 1L;\n\n    public {name}(String message, int status, String type, String errorCode, String param, JsonNode details,\n            JsonNode body, String requestId, Duration retryAfter, HttpHeaders headers) {{\n        super(message, status, type, errorCode, param, details, body, requestId, retryAfter, headers);\n    }}\n}}\n",
                self.package,
                javadoc(std::slice::from_ref(&class.doc), "")
            );
            files.push(GeneratedFile::new(self.src(&format!("{name}.java")), self.java_file(&body)));
        }
        files.push(GeneratedFile::new(self.src("ErrorCode.java"), self.java_file(&self.error_codes())));
        files.push(GeneratedFile::new(self.src("Schemas.java"), self.java_file(&self.schemas())));
        for def in self.api.enums.values() {
            files.push(GeneratedFile::new(
                self.src(&format!("models/{}.java", self.type_name(&def.name))),
                self.java_file(&self.enum_class(def)),
            ));
        }
        let unions = self.input_unions();
        for model in self.api.models.values() {
            let text = if model.role == Role::Input { self.params_class(model, &unions) } else { self.record(model) };
            files.push(GeneratedFile::new(
                self.src(&format!("models/{}.java", self.type_name(&model.name))),
                self.java_file(&text),
            ));
        }
        let mut written = BTreeSet::new();
        for (name, variants) in &unions {
            if written.insert(name.clone()) {
                let body = format!(
                    "package {};\n\n/** One of: {}. */\npublic interface {name} {{\n}}\n",
                    self.models_package(),
                    variants.join(", ")
                );
                files.push(GeneratedFile::new(self.src(&format!("models/{name}.java")), self.java_file(&body)));
            }
        }
        for resource in self.api.all_resources() {
            files.push(GeneratedFile::new(
                self.src(&format!("{}.java", self.service(resource))),
                self.java_file(&self.service_class(resource)),
            ));
        }
        for client in &self.api.clients {
            files.push(GeneratedFile::new(
                self.src(&format!("{}.java", self.client_class(client))),
                self.java_file(&self.client_file(client)),
            ));
        }
        Ok(files)
    }

    fn java_file(&self, body: &str) -> String {
        limit_blank_lines(&format!("{}\n\n{}", self.header, body.trim_start_matches('\n')), 1)
    }

    fn version(&self) -> String {
        self.ctx
            .target
            .version
            .clone()
            .or_else(|| {
                let text = self.ctx.existing(&self.src("HttpTransport.java"))?;
                let line = text.lines().find(|l| l.contains(" String VERSION = "))?;
                line.split('"').nth(1).map(str::to_owned)
            })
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
                json!({ "name": name, "const": java_const(name), "prefixes": def.prefixes, "example": example,
                        "browser_safe": def.browser_safe, "client": client })
            })
            .collect();
        let classes: Vec<Value> = error_classes(api)
            .into_iter()
            .map(|c| {
                let test = if c.min == c.max {
                    format!("status == {}", c.min)
                } else {
                    format!("status >= {} && status <= {}", c.min, c.max)
                };
                json!({ "name": exception_name(&c.name), "test": test, "doc": c.doc })
            })
            .collect();
        let slug = sanitize(&api.project.slug).replace('_', "-");
        Ok(json!({
            "header": self.header,
            "marker": GENERATED_MARKER,
            "generator_version": self.ctx.generator_version,
            "package": self.package,
            "prefix": self.prefix,
            "project": api.project,
            "http": api.http,
            "auth": api.auth,
            "auth_prefix": if api.auth.scheme.is_empty() { String::new() } else { format!("{} ", api.auth.scheme) },
            "keys": keys,
            "browser_safe": api.auth.keys.iter().filter(|(_, d)| d.browser_safe).map(|(n, _)| n.clone()).collect::<Vec<_>>(),
            "api_version": api.api_version,
            "idempotency": api.idempotency,
            "webhooks": api.webhooks,
            "data_field": api.data_field,
            "page_items": api.page_items,
            "page_fields": api.page_fields,
            "page_param": "page",
            "error_classes": classes,
            "user_agent": self.ctx.option("user_agent", format!("{}-java", api.project.slug))?,
            "group_id": self.ctx.option("group_id", self.package.clone())?,
            "artifact_id": self.ctx.option("artifact_id", format!("{slug}-java"))?,
            "version": self.version(),
            "access_tokens": self.access_tokens,
            "client_class": api.clients.first().map(|c| self.client_class(c)).unwrap_or_else(|| format!("{}Client", self.prefix)),
        }))
    }

    // ------------------------------------------------------------ naming

    fn client_class(&self, client: &Client) -> String {
        format!("{}{}", self.prefix, pascal(&client.name))
    }

    fn service(&self, resource: &Resource) -> String {
        format!("{}Service", pascal(&resource.class_name))
    }

    fn type_name(&self, name: &str) -> String {
        let name = pascal(name);
        let taken = RESERVED_TYPES.contains(&name.as_str())
            || self.api.clients.iter().any(|c| self.client_class(c) == name)
            || name.ends_with("Exception")
            || name.ends_with("Service");
        if taken { format!("{name}Model") } else { name }
    }

    fn union_name(&self, ty: &TypeRef) -> Option<(String, Vec<String>)> {
        let TypeRef::Union { variants, .. } = ty else { return None };
        let models: Vec<String> = variants
            .iter()
            .map(|v| match v {
                TypeRef::Model { name } if self.api.models.get(name).is_some_and(|m| m.role == Role::Input) => {
                    Some(self.type_name(name))
                }
                _ => None,
            })
            .collect::<Option<_>>()?;
        let base = sdkgen_core::support::union_name(ty)?;
        let mut name = self.type_name(&base);
        if models.contains(&name) || self.api.models.contains_key(&base) || self.api.enums.contains_key(&base) {
            name = format!("{name}Variant");
        }
        Some((name, models))
    }

    fn input_union(&self, ty: &TypeRef, unions: &mut Vec<(String, Vec<String>)>) {
        match ty {
            TypeRef::Union { .. } => {
                if let Some(u) = self.union_name(ty) {
                    unions.push(u);
                }
            }
            TypeRef::Array { items } => self.input_union(items, unions),
            TypeRef::Map { values } => self.input_union(values, unions),
            _ => {}
        }
    }

    // ------------------------------------------------------------ types

    fn jtype(&self, ty: &TypeRef, role: Role) -> JType {
        let simple = |text: &str| JType { text: text.into(), runtime: format!("HttpTransport.type({text}.class)") };
        match ty {
            TypeRef::String { .. } => simple("String"),
            TypeRef::Integer => simple("Long"),
            TypeRef::Number => simple("Double"),
            TypeRef::Boolean => simple("Boolean"),
            TypeRef::Any => simple("Object"),
            TypeRef::Literal { value } => match value {
                Value::String(_) => simple("String"),
                Value::Bool(_) => simple("Boolean"),
                Value::Number(n) if n.is_i64() => simple("Long"),
                Value::Number(_) => simple("Double"),
                _ => simple("Object"),
            },
            TypeRef::Array { items } => {
                let inner = self.jtype(items, role);
                JType {
                    text: format!("List<{}>", inner.text),
                    runtime: format!("HttpTransport.list({})", inner.runtime),
                }
            }
            TypeRef::Map { values } => {
                let inner = self.jtype(values, role);
                JType {
                    text: format!("Map<String, {}>", inner.text),
                    runtime: format!("HttpTransport.map({})", inner.runtime),
                }
            }
            TypeRef::Model { name } => match self.api.models.get(name) {
                Some(_) => simple(&self.type_name(name)),
                None => simple("JsonNode"),
            },
            TypeRef::Enum { name } => {
                if self.api.enums.contains_key(name) {
                    simple(&self.type_name(name))
                } else {
                    simple("String")
                }
            }
            TypeRef::Shared { name } => match name.as_str() {
                "Instant" | "Id" => simple("String"),
                "MinorAmount" => simple("Long"),
                "Metadata" => JType {
                    text: "Map<String, Object>".into(),
                    runtime: "HttpTransport.map(HttpTransport.type(Object.class))".into(),
                },
                _ => simple("Object"),
            },
            TypeRef::Union { .. } => {
                if role == Role::Input {
                    match self.union_name(ty) {
                        Some((name, _)) => simple(&name),
                        None => simple("Object"),
                    }
                } else {
                    simple("JsonNode")
                }
            }
        }
    }

    /// Imports a body needs: collections, Jackson and the models package.
    fn imports(&self, body: &str, in_models: bool) -> String {
        let mut out = Vec::new();
        for (import, marker) in [
            ("com.fasterxml.jackson.annotation.JsonCreator", "@JsonCreator"),
            ("com.fasterxml.jackson.annotation.JsonIgnoreProperties", "@JsonIgnoreProperties"),
            ("com.fasterxml.jackson.annotation.JsonProperty", "@JsonProperty"),
            ("com.fasterxml.jackson.annotation.JsonValue", "@JsonValue"),
            ("com.fasterxml.jackson.databind.JsonNode", "JsonNode"),
            ("java.util.LinkedHashMap", "LinkedHashMap"),
            ("java.util.List", "List<"),
            ("java.util.Map", "Map<"),
            ("java.util.Objects", "Objects."),
        ] {
            if body.contains(marker) {
                out.push(format!("import {import};\n"));
            }
        }
        if in_models && body.contains(" extends Params") {
            out.push(format!("import {}.Params;\n", self.package));
        }
        out.sort();
        if out.is_empty() { String::new() } else { format!("{}\n", out.join("")) }
    }

    fn record(&self, model: &Model) -> String {
        let name = self.type_name(&model.name);
        let mut used = BTreeSet::new();
        let mut components = Vec::new();
        let mut docs = vec![model.doc.clone().unwrap_or_else(|| format!("`{}`.", model.name)).replace('`', "")];
        docs.push(String::new());
        for field in &model.fields {
            let mut ident = java_ident(&field.name);
            while !used.insert(ident.clone()) {
                ident.push('2');
            }
            let ty = self.jtype(&field.ty, Role::Output).text;
            components.push(format!("        @JsonProperty({}) {ty} {ident}", jstr(&field.name)));
            let doc = field.doc.clone().unwrap_or_else(|| format!("`{}`", field.name)).replace('`', "");
            let optional = if field.required && !field.nullable { "" } else { " (may be null)" };
            docs.push(format!("@param {ident} {}{optional}", doc.lines().next().unwrap_or_default()));
        }
        let body = format!(
            "{}@JsonIgnoreProperties(ignoreUnknown = true)\npublic record {name}(\n{}) {{\n}}\n",
            javadoc(&docs, ""),
            if components.is_empty() { String::new() } else { format!("{}\n", components.join(",\n")) }
        );
        format!("package {};\n\n{}{body}", self.models_package(), self.imports(&body, true))
    }

    fn params_class(&self, model: &Model, unions: &[(String, Vec<String>)]) -> String {
        let name = self.type_name(&model.name);
        let mut implements: Vec<String> = Vec::new();
        for (union, variants) in unions {
            if variants.contains(&name) && !implements.contains(union) {
                implements.push(union.clone());
            }
        }
        let mut tag: Option<(String, String)> = None;
        let mut setters = String::new();
        let mut used = BTreeSet::new();
        let mut required = Vec::new();
        for field in &model.fields {
            if self.tags.contains(&(model.name.clone(), field.name.clone())) {
                if let TypeRef::Literal { value: Value::String(v) } = &field.ty {
                    tag = Some((field.name.clone(), v.clone()));
                    continue;
                }
            }
            let mut ident = java_ident(&field.name);
            while !used.insert(ident.clone()) || ident == "build" {
                ident.push('2');
            }
            if field.required {
                required.push(field.name.clone());
            }
            let mut ty = self.jtype(&field.ty, Role::Input).text;
            if !field.nullable {
                // A primitive lets `amount(100)` compile; null can only be sent where the API accepts it.
                ty = match ty.as_str() {
                    "Long" => "long".into(),
                    "Double" => "double".into(),
                    "Boolean" => "boolean".into(),
                    _ => ty,
                };
            }
            let mut doc = vec![field.doc.clone().unwrap_or_else(|| format!("Sets `{}`.", field.name)).replace('`', "")];
            if field.nullable {
                doc.push("Pass null to send an explicit null.".into());
            }
            if field.required {
                doc.push("Required.".into());
            }
            setters.push_str(&javadoc(&[doc.join(" ")], "        "));
            setters.push_str(&format!(
                "        public Builder {ident}({ty} {ident}) {{\n            values.put({}, {ident});\n            return this;\n        }}\n\n",
                jstr(&field.name)
            ));
        }
        let init = match &tag {
            Some((field, value)) => format!(
                "\n        private Builder() {{\n            values.put({}, {});\n        }}\n",
                jstr(field),
                jstr(value)
            ),
            None => "\n        private Builder() {\n        }\n".into(),
        };
        let doc = model
            .doc
            .clone()
            .unwrap_or_else(|| format!("Arguments `{}`. Build with {{@link #builder()}}.", model.name))
            .replace('`', "");
        let implements =
            if implements.is_empty() { String::new() } else { format!(" implements {}", implements.join(", ")) };
        let body = format!(
            "{}public final class {name} extends Params{implements} {{\n    private {name}(Map<String, Object> values) {{\n        super(values);\n    }}\n\n    public static Builder builder() {{\n        return new Builder();\n    }}\n\n    /** Builds {{@link {name}}}. Unset fields are not sent. */\n    public static final class Builder {{\n        private final Map<String, Object> values = new LinkedHashMap<>();\n{init}\n{setters}        public {name} build() {{\n            return new {name}(values);\n        }}\n    }}\n}}\n",
            javadoc(&[doc], "")
        );
        format!("package {};\n\n{}{body}", self.models_package(), self.imports(&body, true))
    }

    fn enum_class(&self, def: &EnumDef) -> String {
        let name = self.type_name(&def.name);
        let doc = def
            .doc
            .clone()
            .unwrap_or_else(|| format!("Values of `{}`. The API can add values.", def.name))
            .replace('`', "");
        let mut constants = String::new();
        let mut used = BTreeSet::new();
        for value in &def.values {
            let mut constant = java_const(value);
            while !used.insert(constant.clone()) {
                constant.push_str("_2");
            }
            if let Some(doc) = def.value_docs.get(value) {
                constants.push_str(&javadoc(&[doc.replace('`', "")], "    "));
            }
            constants.push_str(&format!("    public static final {name} {constant} = new {name}({});\n", jstr(value)));
        }
        let known: Vec<String> = def.values.iter().map(|v| jstr(v)).collect();
        let body = format!(
            "{}public final class {name} {{\n{constants}\n    private static final List<String> KNOWN = List.of({});\n\n    private final String value;\n\n    private {name}(String value) {{\n        this.value = Objects.requireNonNull(value, \"value\");\n    }}\n\n    /** The value for a wire string, known or not. */\n    @JsonCreator\n    public static {name} of(String value) {{\n        return new {name}(value);\n    }}\n\n    /** The wire string. */\n    @JsonValue\n    public String value() {{\n        return value;\n    }}\n\n    /** Whether this SDK knows the value. */\n    public boolean known() {{\n        return KNOWN.contains(value);\n    }}\n\n    @Override\n    public boolean equals(Object other) {{\n        return other instanceof {name} that && value.equals(that.value);\n    }}\n\n    @Override\n    public int hashCode() {{\n        return value.hashCode();\n    }}\n\n    @Override\n    public String toString() {{\n        return value;\n    }}\n}}\n",
            javadoc(&[doc], ""),
            known.join(", ")
        );
        format!("package {};\n\n{}{body}", self.models_package(), self.imports(&body, true))
    }

    fn error_codes(&self) -> String {
        let mut out = format!(
            "package {};\n\n/** Machine-readable error codes the API documents. Other codes can appear; compare with {{@link ApiException#errorCode()}}. */\npublic final class ErrorCode {{\n",
            self.package
        );
        let mut used = BTreeSet::new();
        for code in &self.api.errors.codes {
            let mut constant = java_const(code);
            while !used.insert(constant.clone()) {
                constant.push_str("_2");
            }
            out.push_str(&format!("    public static final String {constant} = {};\n", jstr(code)));
        }
        out.push_str("\n    private ErrorCode() {\n    }\n}\n");
        out
    }

    fn schemas(&self) -> String {
        let mut models = serde_json::Map::new();
        for model in self.api.models.values().filter(|m| m.role == Role::Input) {
            let fields: serde_json::Map<String, Value> =
                model.fields.iter().map(|f| (f.name.clone(), field_spec(self.api, f, &self.patterns))).collect();
            models.insert(model.name.clone(), json!({ "open": model.open, "fields": fields }));
        }
        let text = Value::Object(models).to_string();
        // Split into pieces well under the 64 KiB limit of one class-file constant.
        let chunks: Vec<String> = text
            .chars()
            .collect::<Vec<_>>()
            .chunks(4000)
            .map(|c| format!("            {}", jstr(&c.iter().collect::<String>())))
            .collect();
        format!(
            "package {};\n\nimport com.fasterxml.jackson.core.JsonProcessingException;\nimport com.fasterxml.jackson.databind.JsonNode;\nimport java.util.LinkedHashMap;\nimport java.util.Map;\n\n/** The input contract of the API: every request model, read by {{@link Validator}}. */\nfinal class Schemas {{\n    static final Map<String, JsonNode> MODELS = load();\n\n    private Schemas() {{\n    }}\n\n    private static Map<String, JsonNode> load() {{\n        String text = String.join(\"\",\n{});\n        Map<String, JsonNode> models = new LinkedHashMap<>();\n        try {{\n            HttpTransport.MAPPER.readTree(text).properties().forEach(e -> models.put(e.getKey(), e.getValue()));\n        }} catch (JsonProcessingException error) {{\n            throw new IllegalStateException(\"bad schema table\", error);\n        }}\n        return models;\n    }}\n}}\n",
            self.package,
            chunks.join(",\n")
        )
    }

    // ------------------------------------------------------------ services

    fn service_class(&self, resource: &Resource) -> String {
        let name = self.service(resource);
        let mut out = String::new();
        let doc = resource
            .doc
            .clone()
            .unwrap_or_else(|| format!("The `{}` API.", resource.id.replace('@', " ")))
            .replace('`', "");
        out.push_str(&javadoc(&[doc], ""));
        out.push_str(&format!("public final class {name} {{\n    private final HttpTransport http;\n"));
        for child in &resource.children {
            out.push_str(&format!("    private final {} {};\n", self.service(child), java_ident(&child.accessor)));
        }
        out.push_str(&format!("\n    {name}(HttpTransport http) {{\n        this.http = http;\n"));
        for child in &resource.children {
            out.push_str(&format!(
                "        this.{} = new {}(http);\n",
                java_ident(&child.accessor),
                self.service(child)
            ));
        }
        out.push_str("    }\n");
        for child in &resource.children {
            let doc = child.doc.clone().unwrap_or_else(|| format!("The `{}` API.", child.id)).replace('`', "");
            out.push('\n');
            out.push_str(&javadoc(&[doc], "    "));
            out.push_str(&format!(
                "    public {} {}() {{\n        return {};\n    }}\n",
                self.service(child),
                java_ident(&child.accessor),
                java_ident(&child.accessor)
            ));
        }
        for method in &resource.methods {
            out.push_str(&self.method(resource, method));
        }
        out.push_str("}\n");
        let models: BTreeSet<String> = self
            .api
            .models
            .keys()
            .map(|m| self.type_name(m))
            .chain(self.api.enums.keys().map(|e| self.type_name(e)))
            .chain(self.input_unions().into_iter().map(|(n, _)| n))
            .filter(|t| contains_word(&out, t))
            .collect();
        let mut imports: Vec<String> =
            models.iter().map(|m| format!("import {}.{m};\n", self.models_package())).collect();
        for (import, marker) in [
            ("com.fasterxml.jackson.databind.JsonNode", "JsonNode"),
            ("java.util.List", "List<"),
            ("java.util.Map", "Map<"),
        ] {
            if out.contains(marker) {
                imports.push(format!("import {import};\n"));
            }
        }
        imports.sort();
        format!(
            "package {};\n\n{}{}",
            self.package,
            if imports.is_empty() { String::new() } else { format!("{}\n", imports.join("")) },
            out
        )
    }

    /// Every union of input models (name, variant class names), in first-use order.
    fn input_unions(&self) -> Vec<(String, Vec<String>)> {
        let mut unions = Vec::new();
        for model in self.api.models.values() {
            for field in &model.fields {
                self.input_union(&field.ty, &mut unions);
            }
        }
        for resource in self.api.all_resources() {
            for method in &resource.methods {
                if let Some(ty) = &method.body_type {
                    self.input_union(ty, &mut unions);
                }
            }
        }
        let mut seen = BTreeSet::new();
        unions.retain(|(n, _)| seen.insert(n.clone()));
        unions
    }

    fn label(resource: &Resource, method: &Method) -> String {
        format!("{}.{} params", resource.id.split('@').next().unwrap_or_default(), camel(&method.name))
    }

    fn method(&self, resource: &Resource, method: &Method) -> String {
        let name = java_ident(&method.name);
        let mut taken: BTreeSet<String> =
            ["params", "body", "options", "request"].iter().map(|s| (*s).to_owned()).collect();
        let mut path_args: Vec<(String, String)> = Vec::new();
        for p in &method.path_params {
            let mut arg = java_ident(&p.name);
            while !taken.insert(arg.clone()) {
                arg.push('2');
            }
            path_args.push((p.wire.clone(), arg));
        }
        let mut params: Vec<(String, String)> =
            path_args.iter().map(|(_, a)| ("String".to_owned(), a.clone())).collect();
        if let Some(ty) = &method.body_type {
            params.push((self.jtype(ty, Role::Input).text, "body".into()));
        }
        let params_type = method.params.as_ref().map(|p| self.type_name(p));
        if let Some(p) = &params_type {
            params.push((p.clone(), "params".into()));
        }
        let (ret, call) = match &method.response {
            Response::Void => ("void".to_owned(), "http.none(request, options)".to_owned()),
            Response::Raw => ("JsonNode".to_owned(), "http.raw(request, options)".to_owned()),
            Response::Data(ty) => {
                let t = self.jtype(ty, Role::Output);
                (t.text.clone(), format!("http.data(request, options, {})", t.runtime))
            }
            Response::Page(ty) => {
                let t = self.jtype(ty, Role::Output);
                (format!("Page<{}>", t.text), format!("http.page(request, options, {})", t.runtime))
            }
        };
        let mut doc = vec![
            method.doc.clone().unwrap_or_else(|| format!("{} {}", method.http_method, method.path)).replace('`', ""),
        ];
        if method.doc.is_some() {
            doc.push(String::new());
            doc.push(format!("<p>{{@code {} {}}}", method.http_method, method.path));
        }
        let mut builder =
            vec![format!("Request.to({}, {})", jstr(&method.http_method), self.path_expr(&method.path, &path_args))];
        if let Some(p) = &method.params {
            builder.push(format!(".params(params, {}, {})", jstr(p), jstr(&Self::label(resource, method))));
        }
        if !method.query_fields.is_empty() {
            builder.push(format!(
                ".query({})",
                method.query_fields.iter().map(|f| jstr(f)).collect::<Vec<_>>().join(", ")
            ));
        }
        if let Some(w) = &method.body_wrapper {
            builder.push(format!(".bodyWrapper({})", jstr(w)));
        }
        if method.has_body() {
            builder.push(".emptyBody()".into());
        }
        if let Some(ty) = &method.body_type {
            builder.push(format!(
                ".body(body, {}, {})",
                jstr(&input_spec(self.api, ty).to_string()),
                jstr(&Self::label(resource, method))
            ));
        }
        if method.idempotent {
            builder.push(".idempotent()".into());
        }
        if !method.retry {
            builder.push(".noRetry()".into());
        }
        if let Some(timeout_ms) = method.timeout_ms {
            builder.push(format!(".timeoutMillis({timeout_ms}L)"));
        }
        builder.push(".build()".into());
        let ret_kw = if ret == "void" { "" } else { "return " };
        let deprecated = if method.deprecated.is_some() { "    @Deprecated\n" } else { "" };
        let mut out = String::new();
        // Full form.
        let full_args: Vec<String> =
            params.iter().map(|(t, n)| format!("{t} {n}")).chain(["RequestOptions options".to_owned()]).collect();
        let mut full_doc = doc.clone();
        if let Some(message) = &method.deprecated {
            full_doc.push(String::new());
            full_doc.push(format!("@deprecated {message}"));
        }
        out.push('\n');
        out.push_str(&javadoc(&full_doc, "    "));
        out.push_str(deprecated);
        out.push_str(&format!("    public {ret} {name}({}) {{\n", full_args.join(", ")));
        out.push_str(&format!("        Request request = {};\n", builder.join("\n                ")));
        out.push_str(&format!("        {ret_kw}{call};\n    }}\n"));
        // Without options.
        let short_args: Vec<String> = params.iter().map(|(t, n)| format!("{t} {n}")).collect();
        let names: Vec<String> = params.iter().map(|(_, n)| n.clone()).collect();
        out.push('\n');
        out.push_str(&javadoc(&[format!("{{@link #{name}}} with the client's options.")], "    "));
        out.push_str(deprecated);
        out.push_str(&format!(
            "    public {ret} {name}({}) {{\n        {ret_kw}{name}({});\n    }}\n",
            short_args.join(", "),
            names.iter().cloned().chain(["null".to_owned()]).collect::<Vec<_>>().join(", ")
        ));
        // Without params when they are optional.
        if params_type.is_some() && !method.params_required {
            let args: Vec<String> =
                params.iter().filter(|(_, n)| n != "params").map(|(t, n)| format!("{t} {n}")).collect();
            let names: Vec<String> =
                params.iter().map(|(_, n)| if n == "params" { "null".to_owned() } else { n.clone() }).collect();
            out.push('\n');
            out.push_str(&javadoc(&[format!("{{@link #{name}}} without arguments.")], "    "));
            out.push_str(deprecated);
            out.push_str(&format!(
                "    public {ret} {name}({}) {{\n        {ret_kw}{name}({});\n    }}\n",
                args.join(", "),
                names.into_iter().chain(["null".to_owned()]).collect::<Vec<_>>().join(", ")
            ));
        }
        if method.deprecated.is_some() {
            out = out.replace(
                "    @Deprecated\n    public",
                "    @Deprecated\n    @SuppressWarnings(\"deprecation\")\n    public",
            );
        }
        out
    }

    fn path_expr(&self, path: &str, args: &[(String, String)]) -> String {
        if args.is_empty() {
            return jstr(path);
        }
        let mut parts: Vec<String> = Vec::new();
        let mut rest = path;
        loop {
            let next = args
                .iter()
                .filter_map(|(wire, arg)| rest.find(&format!("{{{wire}}}")).map(|i| (i, wire, arg)))
                .min_by_key(|(i, _, _)| *i);
            let Some((i, wire, arg)) = next else {
                if !rest.is_empty() {
                    parts.push(jstr(rest));
                }
                break;
            };
            if i > 0 {
                parts.push(jstr(&rest[..i]));
            }
            parts.push(format!("Request.pathParam({arg}, {})", jstr(arg)));
            rest = &rest[i + wire.len() + 2..];
        }
        parts.join(" + ")
    }

    // ------------------------------------------------------------ clients

    fn client_file(&self, client: &Client) -> String {
        let api = self.api;
        let class = self.client_class(client);
        let mut out = format!(
            "package {};\n\nimport java.net.http.HttpClient;\nimport java.time.Duration;\nimport java.util.LinkedHashMap;\nimport java.util.Map;\n\n",
            self.package
        );
        out.push_str(&javadoc(
            &[
                client
                    .doc
                    .clone()
                    .unwrap_or_else(|| format!("Client of the {} API.", api.project.name))
                    .replace('`', ""),
                String::new(),
                "<p>Thread-safe. Create it once with {@link #builder()} and reuse it.".to_owned(),
            ],
            "",
        ));
        out.push_str(&format!("public final class {class} {{\n    private final HttpTransport http;\n"));
        let mut accessors = String::new();
        let mut inits = String::new();
        for entry in &client.resources {
            let Some(resource) = api.resource(&entry.resource) else { continue };
            let accessor = java_ident(&entry.accessor);
            out.push_str(&format!("    private final {} {accessor};\n", self.service(resource)));
            inits.push_str(&format!("        this.{accessor} = new {}(http);\n", self.service(resource)));
            let doc = resource.doc.clone().unwrap_or_else(|| format!("The `{}` API.", entry.accessor)).replace('`', "");
            accessors.push('\n');
            accessors.push_str(&javadoc(&[doc], "    "));
            accessors.push_str(&format!(
                "    public {} {accessor}() {{\n        return {accessor};\n    }}\n",
                self.service(resource)
            ));
        }
        let kind = client.key.as_ref().map(|k| format!("KeyKind.{}", java_const(k))).unwrap_or_else(|| "null".into());
        let option = java_ident(&client.key_option);
        let access_tokens = self.access_tokens && client.server_only;
        let mut key = format!(
            "KeyKind.resolve(builder.{option}, {kind}, {}, {}, {})",
            jstr(&class),
            jstr(&option),
            client.server_only
        );
        if access_tokens {
            key = format!(
                "builder.accessToken != null\n                ? KeyKind.accessToken(builder.accessToken, {})\n                : {key}",
                jstr(&class)
            );
        }
        out.push_str(&format!(
            "\n    private {class}(Builder builder) {{\n        String key = {key};\n        this.http = new HttpTransport(key, new HttpTransport.Settings(builder.baseUrl, builder.timeout, builder.maxRetries,\n                builder.retryDelay, builder.apiVersion, builder.headers, builder.httpClient));\n{inits}    }}\n"
        ));
        let env = if client.server_only {
            format!(" Default: the {} environment variable.", api.project.api_key_env)
        } else {
            String::new()
        };
        out.push_str("\n    /** A builder; {@link Builder#build()} checks the key and the options. Nothing is sent. */\n    public static Builder builder() {\n        return new Builder();\n    }\n");
        if access_tokens {
            out.push('\n');
            out.push_str(&javadoc(
                &[
                    "A builder of a client that authenticates with an OAuth access token instead of an API key. Access"
                        .into(),
                    "tokens are short lived: build a new client after a refresh.".into(),
                ],
                "    ",
            ));
            out.push_str("    public static Builder withAccessToken(String accessToken) {\n        Builder builder = new Builder();\n        builder.accessToken = accessToken == null ? \"\" : accessToken;\n        return builder;\n    }\n");
        }
        out.push_str(&accessors);
        if let Some(marker) = &api.auth.test_marker {
            out.push_str(&format!(
                "\n    /** Whether the client works in the sandbox (its key contains {{@code {marker}}}). */\n    public boolean isTestMode() {{\n        return KeyKind.isTestKey(http.apiKey);\n    }}\n"
            ));
        }
        let key_doc = client.key_doc.clone().unwrap_or_else(|| "The API key.".into()).replace('`', "");
        let version = if api.api_version.header.is_some() {
            "\n        /** API version to request. Default: the version the types of this SDK describe. */\n        public Builder apiVersion(String apiVersion) {\n            this.apiVersion = apiVersion;\n            return this;\n        }\n"
        } else {
            ""
        };
        let token_field = if access_tokens { "        private String accessToken;\n" } else { "" };
        out.push_str(&format!(
            "\n    /** Builds a {{@link {class}}}. */\n    public static final class Builder {{\n        private String {option};\n{token_field}        private String baseUrl;\n        private Duration timeout;\n        private int maxRetries = HttpTransport.DEFAULT_MAX_RETRIES;\n        private Duration retryDelay;\n        private String apiVersion;\n        private final Map<String, String> headers = new LinkedHashMap<>();\n        private HttpClient httpClient;\n\n        private Builder() {{\n        }}\n\n{}        public Builder {option}(String {option}) {{\n            this.{option} = {option};\n            return this;\n        }}\n\n        /** API origin. Default: {{@code {}}}. */\n        public Builder baseUrl(String baseUrl) {{\n            this.baseUrl = baseUrl;\n            return this;\n        }}\n\n        /** Timeout of each attempt. Default: {} ms, longer for the calls that need it. */\n        public Builder timeout(Duration timeout) {{\n            this.timeout = timeout;\n            return this;\n        }}\n\n        /** How many times a failed call is repeated when that is safe. {{@code 0}} turns retries off. */\n        public Builder maxRetries(int maxRetries) {{\n            this.maxRetries = maxRetries;\n            return this;\n        }}\n\n        /** Base delay of the exponential backoff. */\n        public Builder retryDelay(Duration retryDelay) {{\n            this.retryDelay = retryDelay;\n            return this;\n        }}\n{version}\n        /** A header sent with every request. */\n        public Builder header(String name, String value) {{\n            this.headers.put(name, value);\n            return this;\n        }}\n\n        /** Your own {{@link HttpClient}} (proxies, executors). */\n        public Builder httpClient(HttpClient httpClient) {{\n            this.httpClient = httpClient;\n            return this;\n        }}\n\n        /**\n         * Checks the key and the options and creates the client. Nothing is sent.\n         *\n         * @throws ValidationException when the key or an option is invalid\n         */\n        public {class} build() {{\n            return new {class}(this);\n        }}\n    }}\n}}\n",
            javadoc(&[format!("{key_doc}{env}")], "        "),
            api.project.base_url,
            api.http.timeout_ms
        ));
        out
    }
}

/// Whether `text` holds `word` as a whole identifier.
fn contains_word(text: &str, word: &str) -> bool {
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '"')
            && !after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '"')
    })
}

/// `NotFoundError` → `NotFoundException`.
fn exception_name(class: &str) -> String {
    let stem = class.strip_suffix("Error").unwrap_or(class);
    format!("{}Exception", pascal(stem))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(java_ident("refund_id"), "refundId");
        assert_eq!(java_ident("default"), "default_");
        assert_eq!(java_ident("3ds"), "n3ds");
        assert_eq!(java_const("succeeded"), "SUCCEEDED");
        assert_eq!(java_const("3ds"), "N_3DS");
        assert_eq!(exception_name("NotFoundError"), "NotFoundException");
    }

    #[test]
    fn words() {
        assert!(contains_word("Page<Charge> x", "Charge"));
        assert!(!contains_word("ChargeStatus x", "Charge"));
        assert!(!contains_word("\"Charge\"", "Charge"));
    }

    #[test]
    fn javadocs() {
        assert_eq!(javadoc(&["One line.".into()], ""), "/** One line. */\n");
        assert_eq!(
            javadoc(&["a".into(), String::new(), "@param x y".into()], ""),
            "/**\n * a\n *\n * @param x y\n */\n"
        );
        assert_eq!(javadoc(&["Mail a@b */".into()], ""), "/** Mail a{@literal @}b *&#47; */\n");
        assert_eq!(javadoc(&["A <-> B & {@code x < y}".into()], ""), "/** A &lt;-&gt; B &amp; {@code x < y} */\n");
        assert_eq!(javadoc(&["<p>{@code GET /a}".into()], ""), "/** <p>{@code GET /a} */\n");
    }
}
