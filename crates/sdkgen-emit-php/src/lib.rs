//! PHP emitter: a PHP 8.1+ SDK on PSR-18 (Guzzle by default), with arrays typed by PHPStan shapes.
//!
//! Layout of the output (paths relative to the target's `out`; PSR-4 namespace `<Namespace>\` in `src/`):
//!
//! ```text
//! composer.json                         generated
//! README.md                             scaffold, written once
//! src/<Client>.php                      one class per client
//! src/Service/<Name>Service.php         one class per resource
//! src/Types.php                         PHPStan type aliases of every model and enum
//! src/Enum/<Enum>.php                   string constants of each enum
//! src/ErrorCode.php                     documented error codes
//! src/Exception/<Class>Exception.php    one exception per status class
//! src/Internal/Schemas.php              the input contract, read by Internal/Validator.php
//! src/... (templates)                   HTTP runtime, pages, keys, webhooks, exceptions
//! ```

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::Result;
use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::ir::{Api, Client, EnumDef, Field, Method, Model, Resource, Response, Role, TypeRef};
use sdkgen_core::naming::{camel, pascal, sanitize, shouty};
use sdkgen_core::pattern::{Dialect, request_patterns};
use sdkgen_core::support::{error_classes, field_spec, input_spec, limit_blank_lines, php_literal, seconds};
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};
use serde_json::{Value, json};

/// The PHP emitter.
pub struct PhpEmitter;

const TEMPLATES: &[(&str, &str)] = &[
    ("composer.json", include_str!("../templates/composer.json")),
    ("README.md", include_str!("../templates/README.md")),
    ("src/ApiResponse.php", include_str!("../templates/src/ApiResponse.php")),
    ("src/ErrorKind.php", include_str!("../templates/src/ErrorKind.php")),
    ("src/KeyKind.php", include_str!("../templates/src/KeyKind.php")),
    ("src/Page.php", include_str!("../templates/src/Page.php")),
    ("src/RequestOptions.php", include_str!("../templates/src/RequestOptions.php")),
    ("src/Webhook.php", include_str!("../templates/src/Webhook.php")),
    ("src/Exception/BaseException.php", include_str!("../templates/src/Exception/BaseException.php")),
    ("src/Exception/ApiException.php", include_str!("../templates/src/Exception/ApiException.php")),
    ("src/Exception/ConnectionException.php", include_str!("../templates/src/Exception/ConnectionException.php")),
    (
        "src/Exception/OutcomeUnknownException.php",
        include_str!("../templates/src/Exception/OutcomeUnknownException.php"),
    ),
    ("src/Exception/TimeoutException.php", include_str!("../templates/src/Exception/TimeoutException.php")),
    ("src/Exception/ValidationException.php", include_str!("../templates/src/Exception/ValidationException.php")),
    (
        "src/Exception/WebhookSignatureException.php",
        include_str!("../templates/src/Exception/WebhookSignatureException.php"),
    ),
    ("src/Internal/HttpClient.php", include_str!("../templates/src/Internal/HttpClient.php")),
    ("src/Internal/Request.php", include_str!("../templates/src/Internal/Request.php")),
    ("src/Internal/Validator.php", include_str!("../templates/src/Internal/Validator.php")),
];

const OPTIONS: &[(&str, &str, &str)] = &[
    ("namespace", "<Prefix>", "Root namespace (PSR-4, `src/`)"),
    ("composer_name", "<slug>/<slug>-php", "Composer package name"),
    ("user_agent", "<slug>-php", "User-Agent product token"),
    ("access_tokens", "false", "Server clients get `withAccessToken()`, for OAuth access tokens instead of an API key"),
    ("scaffold", "true", "Write README.md when missing"),
    ("extra_templates", "[]", "More template paths (from the templates dir) to render into the output"),
];

impl Emitter for PhpEmitter {
    fn id(&self) -> &'static str {
        "php"
    }

    fn description(&self) -> &'static str {
        "PHP 8.1+ SDK on PSR-18 (Guzzle by default), arrays typed with PHPStan shapes"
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

/// Class names of the root namespace; a model alias with one of these names gets a `Data` suffix.
const ROOT_CLASSES: &[&str] =
    &["ApiResponse", "ErrorCode", "ErrorKind", "KeyKind", "Page", "RequestOptions", "Types", "Webhook"];

/// A PHP variable or property name for a wire name: `refund_id` → `refundId`.
pub fn php_var(wire: &str) -> String {
    let name = camel(&sanitize(wire));
    match name.chars().next() {
        None => "value".into(),
        Some(c) if c.is_ascii_digit() => format!("n{name}"),
        Some(_) if name == "this" => "this_".into(),
        Some(_) => name,
    }
}

/// A PHP constant name for an enum value: `succeeded` → `SUCCEEDED`, `3ds` → `VALUE_3DS`.
pub fn php_const(value: &str) -> String {
    let name = shouty(&sanitize(value));
    match name.chars().next() {
        None => "VALUE".into(),
        Some(c) if c.is_ascii_digit() => format!("VALUE_{name}"),
        Some(_) if name == "CLASS" => "CLASS_".into(),
        Some(_) => name,
    }
}

/// A PHPDoc block, indented.
fn doc_block(lines: &[String], indent: &str) -> String {
    let lines: Vec<String> = lines
        .iter()
        .flat_map(|l| if l.is_empty() { vec![String::new()] } else { l.lines().map(str::to_owned).collect() })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    let mut out = format!("{indent}/**\n");
    for line in lines {
        let line = line.replace("*/", "*\\/");
        if line.trim().is_empty() {
            out.push_str(&format!("{indent} *\n"));
        } else {
            out.push_str(&format!("{indent} * {}\n", line.trim_end()));
        }
    }
    out.push_str(&format!("{indent} */\n"));
    out
}

/// A key of a PHPStan array shape: bare when it is an identifier, quoted otherwise.
fn shape_key(wire: &str) -> String {
    let mut chars = wire.chars();
    let plain = chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain { wire.to_owned() } else { php_literal(&Value::String(wire.to_owned())) }
}

struct Generator<'a> {
    api: &'a Api,
    ctx: &'a EmitContext<'a>,
    header: String,
    namespace: String,
    prefix: String,
    /// Models that refer to themselves (through any path); typed as `array<string, mixed>` because PHPStan
    /// rejects circular aliases.
    recursive: HashSet<String>,
    /// Option `access_tokens`.
    access_tokens: bool,
    /// Request patterns as PCRE reads them.
    patterns: BTreeMap<String, String>,
}

impl<'a> Generator<'a> {
    fn new(ctx: &'a EmitContext<'a>) -> Result<Self> {
        let api = ctx.api;
        let default_namespace = ctx.target.package.clone().unwrap_or_else(|| pascal(&api.project.prefix));
        Ok(Self {
            api,
            ctx,
            header: format!(
                "<?php\n\n// {GENERATED_MARKER}\n// sdkgen {}, {} API {}.\n\ndeclare(strict_types=1);",
                ctx.generator_version, api.project.name, api.project.api_version
            ),
            namespace: ctx.option("namespace", default_namespace)?,
            prefix: pascal(&api.project.prefix),
            recursive: recursive_models(api),
            access_tokens: ctx.option("access_tokens", false)?,
            patterns: request_patterns(api, Dialect::Php)?,
        })
    }

    fn run(&self) -> Result<Vec<GeneratedFile>> {
        let mut files = Vec::new();
        let context = self.template_context()?;
        for (path, _) in TEMPLATES {
            if *path == "src/Webhook.php" && !self.api.webhooks.enabled {
                continue;
            }
            let text = limit_blank_lines(&self.ctx.templates.render(path, &context)?, 1);
            match *path {
                "README.md" => {
                    if self.ctx.option("scaffold", true)? {
                        files.push(GeneratedFile::scaffold(*path, text));
                    }
                }
                "src/Exception/BaseException.php" => {
                    files.push(GeneratedFile::new(format!("src/Exception/{}Exception.php", self.prefix), text));
                }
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
                "namespace {}\\Exception;\n\n{}final class {name} extends ApiException\n{{\n}}\n",
                self.namespace,
                doc_block(std::slice::from_ref(&class.doc), "")
            );
            files.push(GeneratedFile::new(format!("src/Exception/{name}.php"), self.php_file(&body)));
        }
        files.push(GeneratedFile::new("src/ErrorCode.php", self.php_file(&self.error_codes())));
        files.push(GeneratedFile::new("src/Internal/Schemas.php", self.php_file(&self.schemas())));
        files.push(GeneratedFile::new("src/Types.php", self.php_file(&self.types())));
        for def in self.api.enums.values() {
            files.push(GeneratedFile::new(
                format!("src/Enum/{}.php", self.alias(&def.name)),
                self.php_file(&self.enum_class(def)),
            ));
        }
        for resource in self.api.all_resources() {
            files.push(GeneratedFile::new(
                format!("src/Service/{}.php", self.service(resource)),
                self.php_file(&self.service_class(resource)),
            ));
        }
        for client in &self.api.clients {
            files.push(GeneratedFile::new(
                format!("src/{}.php", self.client_class(client)),
                self.php_file(&self.client_file(client)),
            ));
        }
        Ok(files)
    }

    fn php_file(&self, body: &str) -> String {
        limit_blank_lines(&format!("{}\n\n{}", self.header, body.trim_start_matches('\n')), 1)
    }

    fn version(&self) -> String {
        self.ctx
            .target
            .version
            .clone()
            .or_else(|| {
                let text = self.ctx.existing("src/Internal/HttpClient.php")?;
                let line = text.lines().find(|l| l.contains(" const VERSION = "))?;
                line.split('\'').nth(1).map(str::to_owned)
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
                json!({ "name": name, "const": php_const(name), "prefixes": def.prefixes, "example": example,
                        "browser_safe": def.browser_safe, "client": client })
            })
            .collect();
        let classes: Vec<Value> = error_classes(api)
            .into_iter()
            .map(|c| {
                let test = if c.min == c.max {
                    format!("$status === {}", c.min)
                } else {
                    format!("$status >= {} && $status <= {}", c.min, c.max)
                };
                json!({ "name": exception_name(&c.name), "test": test, "doc": c.doc })
            })
            .collect();
        let slug = &api.project.slug;
        Ok(json!({
            "header": self.header,
            "marker": GENERATED_MARKER,
            "namespace": self.namespace,
            "prefix": self.prefix,
            "project": api.project,
            "license": api.project.license,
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
            "page_param": "page",
            "error_classes": classes,
            "user_agent": self.ctx.option("user_agent", format!("{slug}-php"))?,
            "composer_name": self.ctx.option("composer_name", format!("{slug}/{slug}-php"))?,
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

    /// The alias (and enum class) name of a model or enum.
    fn alias(&self, name: &str) -> String {
        let name = pascal(name);
        let taken = ROOT_CLASSES.contains(&name.as_str())
            || self.api.clients.iter().any(|c| self.client_class(c) == name)
            || name.ends_with("Exception");
        if taken { format!("{name}Data") } else { name }
    }

    // ------------------------------------------------------------ types

    /// The PHPStan type of `ty`; every alias it names is added to `used`.
    fn php_type(&self, ty: &TypeRef, used: &mut BTreeSet<String>) -> String {
        match ty {
            TypeRef::String { .. } => "string".into(),
            TypeRef::Integer => "int".into(),
            TypeRef::Number => "float|int".into(),
            TypeRef::Boolean => "bool".into(),
            TypeRef::Any => "mixed".into(),
            TypeRef::Literal { value } => match value {
                Value::String(_) | Value::Bool(_) | Value::Number(_) => php_literal(value),
                _ => "mixed".into(),
            },
            TypeRef::Array { items } => format!("list<{}>", self.php_type(items, used)),
            TypeRef::Map { values } => format!("array<string, {}>", self.php_type(values, used)),
            TypeRef::Model { name } => {
                if self.recursive.contains(name) || !self.api.models.contains_key(name) {
                    "array<string, mixed>".into()
                } else {
                    let alias = self.alias(name);
                    used.insert(alias.clone());
                    alias
                }
            }
            TypeRef::Enum { name } => {
                if self.api.enums.contains_key(name) {
                    let alias = self.alias(name);
                    used.insert(alias.clone());
                    alias
                } else {
                    "string".into()
                }
            }
            TypeRef::Shared { name } => match name.as_str() {
                "Instant" | "Id" => "string".into(),
                "MinorAmount" => "int".into(),
                "Metadata" => "array<string, mixed>".into(),
                _ => "mixed".into(),
            },
            TypeRef::Union { variants, .. } => {
                let mut parts: Vec<String> = Vec::new();
                for variant in variants {
                    let part = self.php_type(variant, used);
                    if !parts.contains(&part) {
                        parts.push(part);
                    }
                }
                parts.join("|")
            }
        }
    }

    fn shape(&self, model: &Model, used: &mut BTreeSet<String>) -> String {
        let fields: Vec<String> = model
            .fields
            .iter()
            .map(|f| {
                let mut ty = self.php_type(&f.ty, used);
                if f.nullable && ty != "mixed" {
                    ty = format!("{ty}|null");
                }
                let optional = if f.required { "" } else { "?" };
                format!("{}{optional}: {ty}", shape_key(&f.name))
            })
            .collect();
        if fields.is_empty() {
            return "array<string, mixed>".into();
        }
        format!("array{{\n *     {},\n * }}", fields.join(",\n *     "))
    }

    fn types(&self) -> String {
        let mut aliases: Vec<String> = Vec::new();
        for def in self.api.enums.values() {
            let values: Vec<String> = def.values.iter().map(|v| php_literal(&Value::String(v.clone()))).collect();
            let ty = if values.is_empty() { "string".to_owned() } else { values.join("|") };
            aliases.push(format!(" * @phpstan-type {} {ty}", self.alias(&def.name)));
        }
        for model in self.api.models.values() {
            let mut used = BTreeSet::new();
            let ty = if self.recursive.contains(&model.name) {
                "array<string, mixed>".to_owned()
            } else {
                self.shape(model, &mut used)
            };
            aliases.push(format!(" * @phpstan-type {} {ty}", self.alias(&model.name)));
        }
        format!(
            "namespace {};\n\n/**\n * PHPStan types of the request and response arrays. Import them with\n * `@phpstan-import-type Name from \\{}\\Types`.\n *\n{}\n */\nfinal class Types\n{{\n}}\n",
            self.namespace,
            self.namespace,
            aliases.join("\n")
        )
    }

    fn enum_class(&self, def: &EnumDef) -> String {
        let name = self.alias(&def.name);
        let doc = def.doc.clone().unwrap_or_else(|| format!("Values of `{}`. The API can add values.", def.name));
        let mut out =
            format!("namespace {}\\Enum;\n\n{}final class {name}\n{{\n", self.namespace, doc_block(&[doc], ""));
        let mut used = BTreeSet::new();
        for value in &def.values {
            let mut constant = php_const(value);
            while !used.insert(constant.clone()) {
                constant.push_str("_2");
            }
            if let Some(doc) = def.value_docs.get(value) {
                out.push_str(&doc_block(std::slice::from_ref(doc), "    "));
            }
            out.push_str(&format!("    public const {constant} = {};\n", php_literal(&Value::String(value.clone()))));
        }
        out.push_str("}\n");
        out
    }

    fn error_codes(&self) -> String {
        let mut out = format!(
            "namespace {};\n\n/**\n * Machine-readable error codes the API documents. Other codes can appear; compare with `ApiException::$errorCode`.\n */\nfinal class ErrorCode\n{{\n",
            self.namespace
        );
        let mut used = BTreeSet::new();
        for code in &self.api.errors.codes {
            let mut constant = php_const(code);
            while !used.insert(constant.clone()) {
                constant.push_str("_2");
            }
            out.push_str(&format!("    public const {constant} = {};\n", php_literal(&Value::String(code.clone()))));
        }
        out.push_str("}\n");
        out
    }

    fn schemas(&self) -> String {
        let mut out = format!(
            "namespace {}\\Internal;\n\n/**\n * The input contract of the API: every request model, read by Validator.\n *\n * @internal\n *\n * @phpstan-type FieldSpec array{{type: list<mixed>, required?: bool, nullable?: bool, min_length?: int, max_length?: int, minimum?: float|int, maximum?: float|int, exclusive_minimum?: bool, min_items?: int, max_items?: int, pattern?: string, regex?: string}}\n */\nfinal class Schemas\n{{\n    /**\n     * The schema of an input model, or null for an unknown name.\n     *\n     * @return array{{open: bool, fields: array<string, FieldSpec>}}|null\n     */\n    public static function model(string $name): ?array\n    {{\n        return self::MODELS[$name] ?? null;\n    }}\n\n    private const MODELS = [\n",
            self.namespace
        );
        for model in self.api.models.values().filter(|m| m.role == Role::Input) {
            out.push_str(&format!("        {} => [\n", php_literal(&Value::String(model.name.clone()))));
            out.push_str(&format!("            'open' => {},\n            'fields' => [\n", model.open));
            for field in &model.fields {
                out.push_str(&format!(
                    "                {} => {},\n",
                    php_literal(&Value::String(field.name.clone())),
                    php_literal(&field_spec(self.api, field, &self.patterns))
                ));
            }
            out.push_str("            ],\n        ],\n");
        }
        out.push_str("    ];\n}\n");
        out
    }

    // ------------------------------------------------------------ services

    fn service_class(&self, resource: &Resource) -> String {
        let name = self.service(resource);
        let ns = &self.namespace;
        let mut used = BTreeSet::new();
        let mut methods = String::new();
        for method in &resource.methods {
            methods.push('\n');
            methods.push_str(&self.method(resource, method, &mut used));
        }
        let mut doc: Vec<String> =
            vec![resource.doc.clone().unwrap_or_else(|| format!("The `{}` API.", resource.id.replace('@', " ")))];
        if !used.is_empty() {
            doc.push(String::new());
            doc.extend(used.iter().map(|a| format!("@phpstan-import-type {a} from Types")));
        }
        let mut out = format!(
            "namespace {ns}\\Service;\n\nuse {ns}\\Internal\\HttpClient;\nuse {ns}\\Internal\\Request;\n{}use {ns}\\RequestOptions;\nuse {ns}\\Types;\n\n{}final class {name}\n{{\n",
            if methods.contains("new Page(") { format!("use {ns}\\Page;\n") } else { String::new() },
            doc_block(&doc, "")
        );
        for child in &resource.children {
            let fallback = format!("The `{}` API.", child.id);
            out.push_str(&doc_block(&[child.doc.clone().unwrap_or(fallback)], "    "));
            out.push_str(&format!("    public readonly {} ${};\n\n", self.service(child), php_var(&child.accessor)));
        }
        out.push_str(
            "    /** @internal */\n    public function __construct(private readonly HttpClient $http)\n    {\n",
        );
        for child in &resource.children {
            out.push_str(&format!(
                "        $this->{} = new {}($http);\n",
                php_var(&child.accessor),
                self.service(child)
            ));
        }
        out.push_str("    }\n");
        out.push_str(&methods);
        out.push_str("}\n");
        // `Types` is imported for the `@phpstan-import-type` tags only.
        if used.is_empty() {
            out = out.replace(&format!("use {ns}\\Types;\n"), "");
        }
        out
    }

    fn label(resource: &Resource, method: &Method) -> String {
        format!("{}.{} params", resource.id.split('@').next().unwrap_or_default(), camel(&method.name))
    }

    fn method(&self, resource: &Resource, method: &Method, used: &mut BTreeSet<String>) -> String {
        let name = camel(&method.name);
        let mut taken: BTreeSet<String> =
            ["params", "body", "options", "request", "data", "page"].iter().map(|s| (*s).to_owned()).collect();
        let mut path_args: Vec<(String, String)> = Vec::new();
        for p in &method.path_params {
            let mut arg = php_var(&p.name);
            while !taken.insert(arg.clone()) {
                arg.push('2');
            }
            path_args.push((p.wire.clone(), arg));
        }
        let mut doc: Vec<String> = Vec::new();
        doc.push(method.doc.clone().unwrap_or_else(|| format!("`{} {}`", method.http_method, method.path)));
        if method.doc.is_some() {
            doc.push(String::new());
            doc.push(format!("`{} {}`", method.http_method, method.path));
        }
        doc.push(String::new());
        let mut args: Vec<String> = path_args.iter().map(|(_, a)| format!("string ${a}")).collect();
        let body_type = method.body_type.as_ref().map(|ty| self.php_type(ty, used));
        if let Some(ty) = &body_type {
            let native = if ty.starts_with("list<") || ty.starts_with("array") || self.is_array_alias(ty) {
                "array"
            } else {
                "mixed"
            };
            args.push(format!("{native} $body"));
            doc.push(format!("@param {ty} $body"));
        }
        if let Some(params) = &method.params {
            let alias = self.php_type(&TypeRef::Model { name: params.clone() }, used);
            if method.params_required {
                args.push("array $params".into());
            } else {
                args.push("array $params = []".into());
            }
            doc.push(format!("@param {alias} $params"));
        }
        args.push("?RequestOptions $options = null".into());
        let (ret, native_ret) = match &method.response {
            Response::Void => (None, "void".to_owned()),
            Response::Raw => (Some("mixed".to_owned()), "mixed".to_owned()),
            Response::Data(ty) => {
                let t = self.php_type(ty, used);
                let native = if self.is_array_alias(&t) || t.starts_with("list<") || t.starts_with("array") {
                    "array"
                } else {
                    "mixed"
                };
                (Some(t), native.to_owned())
            }
            Response::Page(ty) => (Some(format!("Page<{}>", self.php_type(ty, used))), "Page".to_owned()),
        };
        if let Some(r) = &ret {
            doc.push(format!("@return {r}"));
        }
        doc.push("@throws \\".to_owned() + &self.namespace + "\\Exception\\" + &self.prefix + "Exception");
        if let Some(message) = &method.deprecated {
            doc.push(format!("@deprecated {message}"));
        }

        // The path expression.
        let path_expr = if path_args.is_empty() {
            php_literal(&Value::String(method.path.clone()))
        } else {
            let mut parts: Vec<String> = Vec::new();
            let mut rest = method.path.as_str();
            loop {
                let next = path_args
                    .iter()
                    .filter_map(|(wire, arg)| rest.find(&format!("{{{wire}}}")).map(|i| (i, wire, arg)))
                    .min_by_key(|(i, _, _)| *i);
                let Some((i, wire, arg)) = next else {
                    if !rest.is_empty() {
                        parts.push(php_literal(&Value::String(rest.to_owned())));
                    }
                    break;
                };
                if i > 0 {
                    parts.push(php_literal(&Value::String(rest[..i].to_owned())));
                }
                parts.push(format!("Request::pathParam(${arg}, {})", php_literal(&Value::String(arg.clone()))));
                rest = &rest[i + wire.len() + 2..];
            }
            parts.join(" . ")
        };
        let mut call = vec![php_literal(&Value::String(method.http_method.clone())), path_expr];
        if method.params.is_some() {
            call.push("$params".into());
        }
        if let Some(p) = &method.params {
            call.push(format!("model: {}", php_literal(&Value::String(p.clone()))));
        }
        if method.params.is_some() || method.body_type.is_some() {
            call.push(format!("label: {}", php_literal(&Value::String(Self::label(resource, method)))));
        }
        if !method.query_fields.is_empty() {
            call.push(format!("queryFields: {}", php_literal(&json!(method.query_fields))));
        }
        if let Some(w) = &method.body_wrapper {
            call.push(format!("bodyWrapper: {}", php_literal(&Value::String(w.clone()))));
        }
        if method.has_body() {
            call.push("emptyBody: true".into());
        }
        if let Some(ty) = &method.body_type {
            call.push("hasBody: true".into());
            call.push("body: $body".into());
            call.push(format!("bodyType: {}", php_literal(&input_spec(self.api, ty))));
        }
        if method.idempotent {
            call.push("idempotent: true".into());
        }
        if !method.retry {
            call.push("retry: false".into());
        }
        if let Some(timeout_ms) = method.timeout_ms {
            call.push(format!("timeout: {}", seconds(timeout_ms)));
        }
        let mut out = doc_block(&doc, "    ");
        out.push_str(&format!("    public function {name}({}): {native_ret}\n    {{\n", args.join(", ")));
        let joined = call.join(", ");
        if joined.len() + 40 <= 120 {
            out.push_str(&format!("        $request = Request::prepare({joined});\n"));
        } else {
            out.push_str(&format!(
                "        $request = Request::prepare(\n            {},\n        );\n",
                call.join(",\n            ")
            ));
        }
        match (&method.response, &ret) {
            (Response::Void, _) => out.push_str("        $this->http->void($request, $options);\n"),
            (Response::Raw, _) => out.push_str("        return $this->http->raw($request, $options);\n"),
            (Response::Data(_), Some(t)) => {
                out.push_str(&format!("        /** @var {t} $data */\n        $data = $this->http->data($request, $options);\n        return $data;\n"));
            }
            (Response::Page(_), Some(t)) => {
                out.push_str(&format!(
                    "        /** @var {t} $page */\n        $page = new Page($this->http->page($request, $options), $this->http, $request, $options);\n        return $page;\n"
                ));
            }
            _ => {}
        }
        out.push_str("    }\n");
        out
    }

    /// Whether a PHPStan type is the alias of a model (an array shape).
    fn is_array_alias(&self, ty: &str) -> bool {
        ty == "array<string, mixed>"
            || self.api.models.values().any(|m| self.alias(&m.name) == ty)
            || (ty.contains('|') && ty.split('|').all(|p| self.is_array_alias(p)))
    }

    // ------------------------------------------------------------ clients

    fn client_file(&self, client: &Client) -> String {
        let api = self.api;
        let ns = &self.namespace;
        let class = self.client_class(client);
        let option = php_var(&client.key_option);
        let mut out = format!(
            "namespace {ns};\n\nuse {ns}\\Internal\\HttpClient;\n\n{}",
            doc_block(
                &[
                    client.doc.clone().unwrap_or_else(|| format!("Client of the {} API.", api.project.name)),
                    String::new(),
                    "Create it once and reuse it.".into(),
                    String::new(),
                    "@phpstan-import-type ClientOptions from HttpClient".into(),
                ],
                ""
            )
        );
        out.push_str(&format!("final class {class}\n{{\n"));
        let mut group: Option<&String> = None;
        let mut fields = Vec::new();
        for entry in &client.resources {
            let Some(resource) = api.resource(&entry.resource) else { continue };
            if entry.group.as_ref() != group {
                group = entry.group.as_ref();
                if let Some(g) = group {
                    out.push_str(&format!("    // {g}\n\n"));
                }
            }
            let accessor = php_var(&entry.accessor);
            out.push_str(&doc_block(
                &[resource.doc.clone().unwrap_or_else(|| format!("The `{}` API.", entry.accessor))],
                "    ",
            ));
            out.push_str(&format!("    public readonly Service\\{} ${accessor};\n\n", self.service(resource)));
            fields.push(format!("        $this->{accessor} = new Service\\{}($this->http);\n", self.service(resource)));
        }
        out.push_str("    private readonly HttpClient $http;\n\n");
        let key_doc = client.key_doc.clone().unwrap_or_else(|| "The API key.".into());
        let env = if client.server_only {
            format!(" Default: the `{}` environment variable.", api.project.api_key_env)
        } else {
            String::new()
        };
        let mut doc = vec![
            "Checks the key and the options. Nothing is sent.".to_owned(),
            String::new(),
            format!("@param {} ${option} {key_doc}{env}", if client.server_only { "string|null" } else { "string" }),
            "@param ClientOptions $options `base_url`, `timeout` and `retry_delay` (seconds), `max_retries`,".into(),
        ];
        let mut line =
            "    `headers`, `http_client` (any PSR-18 client), `request_factory`, `stream_factory`".to_owned();
        if api.api_version.header.is_some() {
            line.push_str(", `api_version`");
        }
        doc.push(line);
        doc.push("@throws Exception\\ValidationException when the key or an option is invalid".into());
        out.push_str(&doc_block(&doc, "    "));
        let kind = client.key.as_ref().map(|k| format!("KeyKind::{}", php_const(k))).unwrap_or_else(|| "null".into());
        let param = if client.server_only { format!("?string ${option} = null") } else { format!("string ${option}") };
        let class_literal = php_literal(&Value::String(class.clone()));
        let mut key = format!(
            "KeyKind::resolve(${option}, {kind}, {class_literal}, {}, {})",
            php_literal(&Value::String(option.clone())),
            client.server_only
        );
        let access_tokens = self.access_tokens && client.server_only;
        if access_tokens {
            key = format!(
                "isset($options['access_token'])\n            ? KeyKind::accessToken($options['access_token'], {class_literal})\n            : {key}"
            );
        }
        out.push_str(&format!(
            "    public function __construct({param}, array $options = [])\n    {{\n        $key = {key};\n        $this->http = new HttpClient($key, $options);\n"
        ));
        for f in &fields {
            out.push_str(f);
        }
        out.push_str("    }\n");
        if access_tokens {
            out.push('\n');
            out.push_str(&doc_block(
                &[
                    "A client that authenticates with an OAuth access token instead of an API key. Access tokens are short".into(),
                    "lived: build a new client after a refresh.".into(),
                    String::new(),
                    "@param ClientOptions $options".into(),
                    "@throws Exception\\ValidationException when the token is missing or is an API key".into(),
                ],
                "    ",
            ));
            out.push_str("    public static function withAccessToken(string $accessToken, array $options = []): self\n    {\n        return new self(null, ['access_token' => $accessToken] + $options);\n    }\n");
        }
        if let Some(marker) = &api.auth.test_marker {
            out.push_str(&format!(
                "\n    /** Whether the client works in the sandbox (its key contains `{marker}`). */\n    public function isTestMode(): bool\n    {{\n        return KeyKind::isTestKey($this->http->apiKey);\n    }}\n"
            ));
        }
        out.push_str("\n    /**\n     * The HTTP exchange of the last call (status, headers, request id, body), or null before the first one.\n     *\n     * @phpstan-impure\n     */\n    public function getLastResponse(): ?ApiResponse\n    {\n        return $this->http->lastResponse();\n    }\n}\n");
        out
    }
}

/// `NotFoundError` → `NotFoundException`.
fn exception_name(class: &str) -> String {
    let stem = class.strip_suffix("Error").unwrap_or(class);
    format!("{}Exception", pascal(stem))
}

/// Models that reach themselves through their fields.
fn recursive_models(api: &Api) -> HashSet<String> {
    fn refs(ty: &TypeRef, out: &mut Vec<String>) {
        match ty {
            TypeRef::Model { name } => out.push(name.clone()),
            TypeRef::Array { items } => refs(items, out),
            TypeRef::Map { values } => refs(values, out),
            TypeRef::Union { variants, .. } => variants.iter().for_each(|v| refs(v, out)),
            _ => {}
        }
    }
    let graph: BTreeMap<&str, Vec<String>> = api
        .models
        .values()
        .map(|m| {
            let mut out = Vec::new();
            m.fields.iter().for_each(|f: &Field| refs(&f.ty, &mut out));
            (m.name.as_str(), out)
        })
        .collect();
    let mut found = HashSet::new();
    for start in graph.keys() {
        let mut stack: Vec<String> = graph[start].clone();
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(next) = stack.pop() {
            if next == *start {
                found.insert((*start).to_owned());
                break;
            }
            if seen.insert(next.clone()) {
                if let Some(children) = graph.get(next.as_str()) {
                    stack.extend(children.iter().cloned());
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(php_var("refund_id"), "refundId");
        assert_eq!(php_var("3ds"), "n3ds");
        assert_eq!(php_const("succeeded"), "SUCCEEDED");
        assert_eq!(php_const("3ds"), "N_3DS");
        assert_eq!(php_const("class"), "CLASS_");
        assert_eq!(exception_name("NotFoundError"), "NotFoundException");
        assert_eq!(exception_name("RateLimit"), "RateLimitException");
    }

    #[test]
    fn shape_keys() {
        assert_eq!(shape_key("amount"), "amount");
        assert_eq!(shape_key("x-id"), "'x-id'");
    }

    #[test]
    fn doc_blocks() {
        assert_eq!(
            doc_block(&["One".into(), String::new(), "a */ b".into()], ""),
            "/**\n * One\n *\n * a *\\/ b\n */\n"
        );
        assert_eq!(doc_block(&[], "  "), "");
    }
}
