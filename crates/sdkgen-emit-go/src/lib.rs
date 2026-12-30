//! Go emitter: a standard-library-only SDK with context-aware calls, functional options and iterators.
//!
//! Layout of the output (paths relative to the target's `out`; one package):
//!
//! ```text
//! http.go, errors.go, key.go, types.go, webhooks.go   runtime (templates)
//! <module>.go                                          services, params, models, enums and unions of a resource
//! client.go                                            clients and the package doc
//! go.mod                                               generated
//! README.md                                            scaffold, written once
//! ```

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{Context, Result};
use indexmap::IndexMap;
use sdkgen_core::builder::SHARED_MODULE;
use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::ir::{
    Api, Client, Constraints, EnumDef, Field, Location, Method, Model, Resource, Response, Role, TypeRef,
};
use sdkgen_core::naming::{camel, pascal, sanitize, snake};
use sdkgen_core::pattern::{Dialect, request_patterns};
use sdkgen_core::support::{
    collapse_blank_lines, error_classes, models_with_rules, union_name, union_tags, variant_tag,
};
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};
use serde_json::{Value, json};

/// The Go emitter.
pub struct GoEmitter;

const TEMPLATES: &[(&str, &str)] = &[
    ("go.mod", include_str!("../templates/go.mod")),
    ("README.md", include_str!("../templates/README.md")),
    ("http.go", include_str!("../templates/http.go")),
    ("errors.go", include_str!("../templates/errors.go")),
    ("key.go", include_str!("../templates/key.go")),
    ("types.go", include_str!("../templates/types.go")),
    ("webhooks.go", include_str!("../templates/webhooks.go")),
];

const OPTIONS: &[(&str, &str, &str)] = &[
    ("user_agent", "<slug>-go", "User-Agent product token"),
    ("package_name", "<slug>", "Go package name"),
    ("gofmt", "true", "Format the generated code with gofmt (when installed)"),
    ("scaffold", "true", "Write README.md when missing"),
];

impl Emitter for GoEmitter {
    fn id(&self) -> &'static str {
        "go"
    }

    fn description(&self) -> &'static str {
        "Go SDK (standard library only, context, functional options, iter.Seq2 pagination)"
    }

    fn templates(&self) -> &'static [(&'static str, &'static str)] {
        TEMPLATES
    }

    fn options(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        OPTIONS
    }

    fn emit(&self, ctx: &EmitContext<'_>) -> Result<Vec<GeneratedFile>> {
        let mut files = Generator::new(ctx)?.run()?;
        if ctx.option("gofmt", true)? {
            gofmt(&mut files)?;
        }
        Ok(files)
    }
}

/// Runs every `.go` file through `gofmt`. Skipped when gofmt is missing.
fn gofmt(files: &mut [GeneratedFile]) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if Command::new("gofmt").arg("-h").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
        return Ok(());
    }
    for file in files.iter_mut().filter(|f| f.path.ends_with(".go")) {
        let mut child = Command::new("gofmt")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("running gofmt")?;
        child.stdin.take().expect("stdin").write_all(file.contents.as_bytes())?;
        let output = child.wait_with_output()?;
        if !output.status.success() {
            anyhow::bail!("gofmt failed on {}: {}", file.path, String::from_utf8_lossy(&output.stderr).trim());
        }
        file.contents = String::from_utf8(output.stdout).context("gofmt output")?;
    }
    Ok(())
}

const KEYWORDS: &[&str] = &[
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

/// Names of the runtime; a model with one of these names gets a `Model` suffix.
const RESERVED_TYPES: &[&str] = &[
    "Error",
    "ErrorKind",
    "Option",
    "Response",
    "Page",
    "Nullable",
    "Metadata",
    "KeyKind",
    "ConnectionError",
    "OutcomeUnknownError",
    "TimeoutError",
    "ValidationError",
    "WebhookSignatureError",
];

const INITIALISMS: &[&str] = &[
    "acl", "api", "ascii", "cpu", "css", "dns", "eof", "guid", "html", "http", "https", "iban", "id", "ip", "json",
    "otp", "sku", "sms", "sql", "ssh", "tcp", "tls", "ttl", "udp", "ui", "uid", "uri", "url", "utf8", "uuid", "vat",
    "xml",
];

/// An exported Go identifier: `account_id` → `AccountID`, `3ds` → `N3ds`, `payment-links` → `PaymentLinks`.
pub fn go_name(text: &str) -> String {
    let snaked = snake(&sanitize(text));
    let mut out = String::new();
    for word in snaked.split('_').filter(|w| !w.is_empty()) {
        if INITIALISMS.contains(&word) {
            out.push_str(&word.to_ascii_uppercase());
        } else {
            out.push_str(&pascal(word));
        }
    }
    if out.is_empty() { "Field".into() } else { out }
}

/// An unexported Go identifier for an argument: `customer_id` → `customerID`; keywords get a `Value` suffix.
pub fn go_arg(text: &str) -> String {
    let name = go_name(text);
    let mut chars = name.chars();
    let first = chars.next().map(|c| c.to_ascii_lowercase()).unwrap_or('x');
    let rest: String = chars.collect();
    // `ID` → `id`, `URLPath` → `urlPath`: lowercase a leading initialism.
    let lowered = INITIALISMS
        .iter()
        .map(|i| i.to_ascii_uppercase())
        .find(|i| name.starts_with(i.as_str()) && name[i.len()..].chars().next().is_none_or(|c| c.is_ascii_uppercase()))
        .map(|i| format!("{}{}", i.to_ascii_lowercase(), &name[i.len()..]))
        .unwrap_or_else(|| format!("{first}{rest}"));
    if KEYWORDS.contains(&lowered.as_str())
        || matches!(lowered.as_str(), "ctx" | "params" | "opts" | "path" | "err" | "body" | "r" | "s")
    {
        format!("{lowered}Value")
    } else {
        lowered
    }
}

/// A `//` comment block.
fn comment(text: &str, indent: &str) -> String {
    text.trim()
        .lines()
        .map(
            |line| {
                if line.trim().is_empty() {
                    format!("{indent}//\n")
                } else {
                    format!("{indent}// {}\n", line.trim_end())
                }
            },
        )
        .collect()
}

/// A model field as written in Go.
struct GoField<'m> {
    field: &'m Field,
    ident: String,
    /// The type without the pointer or `Nullable` wrapper.
    base: String,
    ty: String,
    json_tag: String,
    query: bool,
}

/// A Go string literal.
fn go_string(text: &str) -> String {
    serde_json::to_string(text).expect("a string serializes")
}

struct UnionDef {
    module: String,
    input: bool,
    discriminator: Option<String>,
    /// Variant model names, for model unions.
    variants: Vec<String>,
}

struct Generator<'a> {
    api: &'a Api,
    ctx: &'a EmitContext<'a>,
    header: String,
    package_name: String,
    module_path: String,
    tags: HashSet<(String, String)>,
    unions: RefCell<IndexMap<String, UnionDef>>,
    union_keys: RefCell<IndexMap<String, String>>,
    /// Request patterns as RE2 reads them.
    patterns: BTreeMap<String, String>,
    /// Input models that get a `validate()`.
    validated: HashSet<String>,
}

/// Whether `checks` writes something for a field, apart from the models it holds.
fn has_rules(ty: &TypeRef, rules: &Constraints) -> bool {
    match ty {
        TypeRef::Integer | TypeRef::Number => rules.minimum.is_some() || rules.maximum.is_some(),
        TypeRef::Shared { name } if name == "MinorAmount" => has_rules(&TypeRef::Integer, rules),
        TypeRef::String { .. } => rules.min_length.is_some() || rules.max_length.is_some() || rules.pattern.is_some(),
        TypeRef::Shared { .. } => ty.is_text() && rules.pattern.is_some(),
        TypeRef::Enum { .. } => true,
        TypeRef::Array { items } => {
            rules.min_items.is_some() || rules.max_items.is_some() || has_rules(items, &Constraints::default())
        }
        _ => false,
    }
}

impl<'a> Generator<'a> {
    fn new(ctx: &'a EmitContext<'a>) -> Result<Self> {
        let slug = &ctx.api.project.slug;
        let default_package: String = snake(slug).replace('_', "");
        Ok(Self {
            api: ctx.api,
            ctx,
            header: format!(
                "// {GENERATED_MARKER}\n// sdkgen {}, {} API {}.",
                ctx.generator_version, ctx.api.project.name, ctx.api.project.api_version
            ),
            package_name: ctx.option("package_name", default_package)?,
            module_path: ctx.target.package.clone().unwrap_or_else(|| format!("github.com/{slug}/{slug}-go")),
            tags: union_tags(ctx.api),
            unions: RefCell::new(IndexMap::new()),
            union_keys: RefCell::new(IndexMap::new()),
            patterns: request_patterns(ctx.api, Dialect::Go)?,
            validated: models_with_rules(ctx.api, |f| has_rules(&f.ty, &f.constraints)),
        })
    }

    fn run(&self) -> Result<Vec<GeneratedFile>> {
        let mut files = Vec::new();
        let mut modules: Vec<(String, String)> = Vec::new();
        for module in &self.api.modules {
            let file = if module.name == SHARED_MODULE { "shared".to_owned() } else { snake(&module.name) };
            let file = if matches!(file.as_str(), "http" | "errors" | "key" | "types" | "webhooks" | "client") {
                format!("{file}_api")
            } else {
                file
            };
            modules.push((module.name.clone(), file));
        }
        // Bodies first: they register the unions each module defines.
        let mut bodies: Vec<(String, String, String)> = Vec::new();
        for (module, file) in &modules {
            bodies.push((module.clone(), file.clone(), self.module_body(module)));
        }
        for (module, file, mut body) in bodies {
            body.push_str(&self.unions_for(&module));
            if body.trim().is_empty() {
                continue;
            }
            files.push(GeneratedFile::new(format!("{file}.go"), self.go_file(&body, None)));
        }
        let pending = self.unions_for("");
        if !pending.trim().is_empty() {
            files.push(GeneratedFile::new("unions.go", self.go_file(&pending, None)));
        }
        files.push(GeneratedFile::new("client.go", self.client_file()));
        let context = self.template_context()?;
        for (path, _) in TEMPLATES {
            if *path == "webhooks.go" && !self.api.webhooks.enabled {
                continue;
            }
            let text = collapse_blank_lines(&self.ctx.templates.render(path, &context)?);
            if *path == "README.md" {
                if self.ctx.option("scaffold", true)? {
                    files.push(GeneratedFile::scaffold(*path, text));
                }
            } else {
                files.push(GeneratedFile::new(*path, text));
            }
        }
        Ok(files)
    }

    fn version(&self) -> String {
        self.ctx
            .target
            .version
            .clone()
            .or_else(|| {
                let text = self.ctx.existing("types.go")?;
                let line = text.lines().find(|l| l.starts_with("const Version = "))?;
                line.split('"').nth(1).map(str::to_owned)
            })
            .unwrap_or_else(|| "0.1.0".into())
    }

    fn template_context(&self) -> Result<Value> {
        let api = self.api;
        let keys: Vec<Value> =
            api.auth
                .keys
                .iter()
                .map(|(name, def)| {
                    let client =
                        api.clients.iter().find(|c| c.key.as_deref() == Some(name)).map(|c| format!("New{}", c.name));
                    let example = def.example.clone().unwrap_or_else(|| {
                        def.prefixes.iter().map(|p| format!("{p}...")).collect::<Vec<_>>().join(" or ")
                    });
                    json!({ "name": name, "const": format!("KeyKind{}", go_name(name)), "prefixes": def.prefixes,
                        "example": example, "browser_safe": def.browser_safe, "client": client })
                })
                .collect();
        let classes: Vec<Value> = error_classes(api)
            .into_iter()
            .map(|c| {
                let stem = c.name.strip_suffix("Error").unwrap_or(&c.name);
                json!({ "name": c.name, "go_name": format!("Err{stem}"), "min": c.min, "max": c.max, "doc": c.doc })
            })
            .collect();
        Ok(json!({
            "header": self.header,
            "marker": GENERATED_MARKER,
            "package_name": self.package_name,
            "module": self.module_path,
            "project": api.project,
            "http": api.http,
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
            "error_codes": api.errors.codes.iter().map(|c| json!({ "const": format!("ErrorCode{}", go_name(c)), "value": c })).collect::<Vec<_>>(),
            "user_agent": self.ctx.option("user_agent", format!("{}-go", api.project.slug))?,
            "version": self.version(),
            "client_name": api.clients.first().map(|c| c.name.clone()).unwrap_or_else(|| "Client".into()),
        }))
    }

    /// A Go file: header, package clause, the imports the body uses, the body.
    fn go_file(&self, body: &str, package_doc: Option<&str>) -> String {
        let mut out = format!("{}\n\n", self.header);
        if let Some(doc) = package_doc {
            out.push_str(&comment(doc, ""));
        }
        out.push_str(&format!("package {}\n\n", self.package_name));
        let imports: Vec<&str> = [
            ("context", "context."),
            ("encoding/json", "json."),
            ("iter", "iter."),
            ("net/url", "url."),
            ("os", "os."),
            ("regexp", "regexp."),
            ("strings", "strings."),
            ("unicode/utf8", "utf8."),
        ]
        .into_iter()
        .filter(|(_, marker)| body.contains(marker))
        .map(|(path, _)| path)
        .collect();
        if !imports.is_empty() {
            out.push_str("import (\n");
            for path in imports {
                out.push_str(&format!("\t\"{path}\"\n"));
            }
            out.push_str(")\n\n");
        }
        out.push_str(body.trim_start_matches('\n'));
        collapse_blank_lines(&out)
    }

    // ------------------------------------------------------------ types

    fn type_name(&self, name: &str) -> String {
        if RESERVED_TYPES.contains(&name) || name.ends_with("Service") {
            format!("{name}Model")
        } else {
            name.to_owned()
        }
    }

    fn service(&self, resource: &Resource) -> String {
        format!("{}Service", resource.class_name)
    }

    /// The Go type of a value; `hint` names a union that needs a new type.
    fn go_type(&self, ty: &TypeRef, role: Role, hint: &str, module: &str) -> String {
        match ty {
            TypeRef::String { .. } => "string".into(),
            TypeRef::Integer => "int64".into(),
            TypeRef::Number => "float64".into(),
            TypeRef::Boolean => "bool".into(),
            TypeRef::Any => "any".into(),
            TypeRef::Literal { value } => match value {
                Value::String(_) => "string".into(),
                Value::Bool(_) => "bool".into(),
                Value::Number(n) if n.is_i64() => "int64".into(),
                Value::Number(_) => "float64".into(),
                _ => "any".into(),
            },
            TypeRef::Array { items } => format!("[]{}", self.go_type(items, role, &format!("{hint}Item"), module)),
            TypeRef::Map { values } => {
                format!("map[string]{}", self.go_type(values, role, &format!("{hint}Value"), module))
            }
            TypeRef::Model { name } | TypeRef::Enum { name } => self.type_name(name),
            TypeRef::Shared { name } => match name.as_str() {
                "Instant" | "Id" => "string".into(),
                "MinorAmount" => "int64".into(),
                "Metadata" => "Metadata".into(),
                _ => "any".into(),
            },
            TypeRef::Union { variants, discriminator } => {
                let models: Option<Vec<String>> = variants
                    .iter()
                    .map(|v| match v {
                        TypeRef::Model { name } => Some(name.clone()),
                        _ => None,
                    })
                    .collect();
                let Some(models) = models else {
                    return if role == Role::Input { "any".into() } else { "json.RawMessage".into() };
                };
                let key = format!("{role:?}|{discriminator:?}|{}", models.join(","));
                if let Some(name) = self.union_keys.borrow().get(&key) {
                    return name.clone();
                }
                let base = union_name(ty).unwrap_or_else(|| hint.to_owned());
                let mut name = self.type_name(&base);
                let mut n = 2;
                while self.api.models.contains_key(&name)
                    || self.api.enums.contains_key(&name)
                    || self.unions.borrow().contains_key(&name)
                {
                    name = format!("{base}{n}");
                    n += 1;
                }
                self.union_keys.borrow_mut().insert(key, name.clone());
                self.unions.borrow_mut().insert(
                    name.clone(),
                    UnionDef {
                        module: module.to_owned(),
                        input: role == Role::Input,
                        discriminator: discriminator.clone(),
                        variants: models,
                    },
                );
                name
            }
        }
    }

    fn is_struct(&self, go: &str) -> bool {
        self.api.models.contains_key(go)
            || self.api.models.values().any(|m| self.type_name(&m.name) == go)
            || self.unions.borrow().get(go).is_some_and(|u| !u.input)
    }

    fn field_name(field: &Field, used: &mut BTreeSet<String>) -> String {
        let mut name = go_name(&field.name);
        while !used.insert(name.clone()) {
            name.push('2');
        }
        name
    }

    /// The Go field name and type of each field of `model`, plus the discriminator tag an input variant carries.
    fn model_fields<'m>(&self, model: &'m Model) -> (Vec<GoField<'m>>, Option<(String, String)>) {
        let name = self.type_name(&model.name);
        let mut used = BTreeSet::new();
        let mut fields = Vec::new();
        let mut tag = None;
        for field in &model.fields {
            if model.role == Role::Input && self.tags.contains(&(model.name.clone(), field.name.clone())) {
                if let TypeRef::Literal { value: Value::String(v) } = &field.ty {
                    tag = Some((field.name.clone(), v.clone()));
                    continue;
                }
            }
            let ident = Self::field_name(field, &mut used);
            let base =
                self.go_type(&field.ty, model.role, &format!("{}{}", model.name, pascal(&field.name)), &model.module);
            let collection = base.starts_with("[]")
                || base.starts_with("map[")
                || base == "any"
                || base == "json.RawMessage"
                || base == "Metadata";
            let interface = self.unions.borrow().get(&base).is_some_and(|u| u.input);
            let recursive = base == name;
            let wire = &field.name;
            let (ty, json_tag) = if model.role == Role::Output {
                if field.required && !field.nullable && !self.is_struct(&base) {
                    (base.clone(), format!("json:\"{wire}\""))
                } else if collection || interface {
                    (base.clone(), format!("json:\"{wire},omitempty\""))
                } else {
                    (format!("*{base}"), format!("json:\"{wire},omitempty\""))
                }
            } else if field.required && !field.nullable {
                let ty = if recursive { format!("*{base}") } else { base.clone() };
                (ty, format!("json:\"{wire}\""))
            } else if field.required {
                let ty = if collection || interface { base.clone() } else { format!("*{base}") };
                (ty, format!("json:\"{wire}\""))
            } else if field.nullable {
                (format!("Nullable[{base}]"), format!("json:\"{wire},omitzero\""))
            } else if collection || interface {
                // `omitzero` leaves out nil only, so an empty list or map can still be sent to clear a value.
                (base.clone(), format!("json:\"{wire},omitzero\""))
            } else {
                (format!("*{base}"), format!("json:\"{wire},omitempty\""))
            };
            let query = model.is_params && field.location == Some(Location::Query);
            let json_tag = if query { "json:\"-\"".to_owned() } else { json_tag };
            fields.push(GoField { field, ident, base, ty, json_tag, query });
        }
        (fields, tag)
    }

    fn model(&self, model: &Model) -> String {
        let name = self.type_name(&model.name);
        let mut out = comment(&model.doc.clone().unwrap_or_else(|| format!("{name} is `{}`.", model.name)), "");
        out.push_str(&format!("type {name} struct {{\n"));
        let (fields, tag) = self.model_fields(model);
        for f in &fields {
            if let Some(text) = &f.field.doc {
                out.push_str(&comment(text, "\t"));
            }
            out.push_str(&format!("\t{} {} `{}`\n", f.ident, f.ty, f.json_tag));
        }
        out.push_str("}\n");
        let query: Vec<&GoField<'_>> = fields.iter().filter(|f| f.query).collect();
        if !query.is_empty() {
            out.push_str(&format!("\nfunc (p *{name}) query() url.Values {{\n\tq := url.Values{{}}\n"));
            for f in &query {
                out.push_str(&format!("\taddQuery(q, {}, p.{})\n", go_string(&f.field.name), f.ident));
            }
            out.push_str("\treturn q\n}\n");
        }
        if let Some(checks) = self.validation(model) {
            out.push_str(&format!(
                "\n// validate checks the documented rules before a request is sent.\nfunc (p {name}) validate() []string {{\n\tvar issues []string\n{checks}\treturn issues\n}}\n"
            ));
        }
        if let Some((field, value)) = tag {
            out.push_str(&format!(
                "\n// MarshalJSON adds the `{field}` tag.\nfunc (p {name}) MarshalJSON() ([]byte, error) {{\n\ttype plain {name}\n\treturn json.Marshal(struct {{\n\t\tTag string `json:\"{field}\"`\n\t\tplain\n\t}}{{{}, plain(p)}})\n}}\n",
                go_string(&value)
            ));
        }
        out
    }

    /// The body of `validate()` for an input model, or `None` when no field has a rule to check.
    fn validation(&self, model: &Model) -> Option<String> {
        if !self.validated.contains(&model.name) {
            return None;
        }
        let (fields, _) = self.model_fields(model);
        let mut out = String::new();
        for f in &fields {
            let (guard, expr) = if f.ty == f.base {
                // An optional list or map has no pointer: nil means it was left out.
                let guard = (!f.field.required).then(|| format!("p.{} != nil", f.ident));
                (guard, format!("p.{}", f.ident))
            } else if f.ty.starts_with("Nullable[") {
                (Some(format!("p.{}.Valid", f.ident)), format!("p.{}.Value", f.ident))
            } else if f.ty.starts_with('*') {
                (Some(format!("p.{} != nil", f.ident)), format!("(*p.{})", f.ident))
            } else {
                continue;
            };
            let checks = self.checks(&f.field.ty, &f.field.constraints, &expr, &f.field.name);
            if checks.is_empty() {
                continue;
            }
            match guard {
                Some(guard) => {
                    out.push_str(&format!("\tif {guard} {{\n"));
                    for line in checks {
                        out.push_str(&format!("\t\t{line}\n"));
                    }
                    out.push_str("\t}\n");
                }
                None => {
                    for line in checks {
                        out.push_str(&format!("\t{line}\n"));
                    }
                }
            }
        }
        Some(out)
    }

    /// The check of a `pattern`. The issue names the pattern, never the value: it can be a card number.
    fn pattern_check(&self, rules: &Constraints, expr: &str, label: &str) -> Option<String> {
        let pattern = rules.pattern.as_ref()?;
        Some(format!(
            "if !regexp.MustCompile({}).MatchString({expr}) {{\n\tissues = append(issues, {})\n}}",
            go_string(&self.patterns[pattern]),
            go_string(&format!("{label} must match {pattern}"))
        ))
    }

    /// Go statements that append an issue when `expr` (of IR type `ty`) breaks a rule.
    fn checks(&self, ty: &TypeRef, rules: &Constraints, expr: &str, label: &str) -> Vec<String> {
        let issue = |cond: String, message: String| {
            format!("if {cond} {{\n\tissues = append(issues, {})\n}}", go_string(&message))
        };
        let number = |n: f64, int: bool| if int && n.fract() == 0.0 { format!("{}", n as i64) } else { format!("{n}") };
        let mut out = Vec::new();
        match ty {
            TypeRef::Integer | TypeRef::Number => {
                let int = !matches!(ty, TypeRef::Number);
                if let Some(min) = rules.minimum {
                    let (op, word) = if rules.exclusive_minimum { ("<=", "greater than") } else { ("<", "at least") };
                    out.push(issue(
                        format!("{expr} {op} {}", number(min, int)),
                        format!("{label} must be {word} {}", number(min, int)),
                    ));
                }
                if let Some(max) = rules.maximum {
                    out.push(issue(
                        format!("{expr} > {}", number(max, int)),
                        format!("{label} must be at most {}", number(max, int)),
                    ));
                }
            }
            TypeRef::Shared { name } if name == "MinorAmount" => {
                return self.checks(&TypeRef::Integer, rules, expr, label);
            }
            TypeRef::String { .. } => {
                if let Some(min) = rules.min_length {
                    out.push(issue(
                        format!("utf8.RuneCountInString({expr}) < {min}"),
                        format!("{label} must have at least {min} characters"),
                    ));
                }
                if let Some(max) = rules.max_length {
                    out.push(issue(
                        format!("utf8.RuneCountInString({expr}) > {max}"),
                        format!("{label} must have at most {max} characters"),
                    ));
                }
                out.extend(self.pattern_check(rules, expr, label));
            }
            TypeRef::Shared { .. } if ty.is_text() => out.extend(self.pattern_check(rules, expr, label)),
            TypeRef::Model { .. } | TypeRef::Union { .. } if ty.named().iter().any(|n| self.validated.contains(*n)) => {
                out.push(format!("issues = append(issues, nestedIssues({}, {expr})...)", go_string(label)));
            }
            TypeRef::Enum { name } => {
                let values = self.api.enums.get(name).map(|e| e.values.join(", ")).unwrap_or_default();
                out.push(issue(format!("!{expr}.known()"), format!("{label} must be one of: {values}")));
            }
            TypeRef::Array { items } => {
                if let Some(min) = rules.min_items {
                    out.push(issue(format!("len({expr}) < {min}"), format!("{label} must have at least {min} items")));
                }
                if let Some(max) = rules.max_items {
                    out.push(issue(format!("len({expr}) > {max}"), format!("{label} must have at most {max} items")));
                }
                let inner = self.checks(items, &Constraints::default(), "item", &format!("{label} items"));
                if !inner.is_empty() {
                    let body: Vec<String> =
                        inner.iter().flat_map(|c| c.lines().map(|l| format!("\t{l}")).collect::<Vec<_>>()).collect();
                    out.push(format!("for _, item := range {expr} {{\n{}\n}}", body.join("\n")));
                }
            }
            _ => {}
        }
        out.into_iter().flat_map(|c| c.lines().map(str::to_owned).collect::<Vec<_>>()).collect()
    }

    fn enum_def(&self, def: &EnumDef) -> String {
        let name = self.type_name(&def.name);
        let mut out =
            comment(&def.doc.clone().unwrap_or_else(|| format!("{name} is one of the `{}` values.", def.name)), "");
        out.push_str(&format!("type {name} string\n\n// Values of {name}. The API can add values; compare with these constants.\nconst (\n"));
        let mut used = BTreeSet::new();
        for value in &def.values {
            let mut constant = format!("{name}{}", go_name(value));
            while !used.insert(constant.clone()) {
                constant.push('2');
            }
            if let Some(doc) = def.value_docs.get(value) {
                out.push_str(&comment(doc, "\t"));
            }
            out.push_str(&format!("\t{constant} {name} = {}\n", serde_json::to_string(value).expect("string")));
        }
        out.push_str(")\n");
        let values: Vec<String> = def.values.iter().map(|v| go_string(v)).collect();
        out.push_str(&format!(
            "\n// known reports whether v is one of the values this SDK knows.\nfunc (v {name}) known() bool {{\n\tswitch v {{\n\tcase {}:\n\t\treturn true\n\t}}\n\treturn false\n}}\n",
            values.join(", ")
        ));
        out
    }

    /// Union types registered for `module` ("" for every one not written yet).
    fn unions_for(&self, module: &str) -> String {
        let mut out = String::new();
        let names: Vec<String> = self
            .unions
            .borrow()
            .iter()
            .filter(|(_, d)| module.is_empty() || d.module == module)
            .map(|(n, _)| n.clone())
            .collect();
        for name in names {
            let def = self.unions.borrow_mut().shift_remove(&name).expect("union");
            let list = def.variants.iter().map(|v| self.type_name(v)).collect::<Vec<_>>().join(", ");
            out.push('\n');
            if def.input {
                out.push_str(&format!("// {name} is one of: {list}.\ntype {name} interface {{\n\tis{name}()\n}}\n"));
                for variant in &def.variants {
                    out.push_str(&format!("\nfunc ({}) is{name}() {{}}\n", self.type_name(variant)));
                }
            } else {
                out.push_str(&format!(
                    "// {name} is one of: {list}. Read it with the As methods.\ntype {name} struct {{\n\traw json.RawMessage\n}}\n\n// UnmarshalJSON keeps the JSON of the value.\nfunc (u *{name}) UnmarshalJSON(data []byte) error {{\n\tu.raw = append(json.RawMessage(nil), data...)\n\treturn nil\n}}\n\n// MarshalJSON writes the JSON of the value.\nfunc (u {name}) MarshalJSON() ([]byte, error) {{\n\tif u.raw == nil {{\n\t\treturn []byte(\"null\"), nil\n\t}}\n\treturn u.raw, nil\n}}\n\n// Raw returns the JSON of the value.\nfunc (u {name}) Raw() json.RawMessage {{ return u.raw }}\n"
                ));
                if let Some(d) = &def.discriminator {
                    out.push_str(&format!(
                        "\n// {0} returns the `{d}` tag that tells the shapes apart.\nfunc (u {name}) {0}() string {{\n\tvar tag struct {{\n\t\tValue string `json:\"{d}\"`\n\t}}\n\t_ = json.Unmarshal(u.raw, &tag)\n\treturn tag.Value\n}}\n",
                        go_name(d)
                    ));
                }
                let mut used = BTreeSet::new();
                for variant in &def.variants {
                    let go = self.type_name(variant);
                    let stem = def
                        .discriminator
                        .as_deref()
                        .and_then(|d| variant_tag(self.api, variant, d))
                        .map(|t| go_name(&t))
                        .unwrap_or_else(|| go.clone());
                    let mut method = format!("As{stem}");
                    while !used.insert(method.clone()) {
                        method.push('2');
                    }
                    out.push_str(&format!(
                        "\n// {method} decodes the value as {go}.\nfunc (u {name}) {method}() (*{go}, error) {{\n\tvalue := new({go})\n\terr := json.Unmarshal(u.raw, value)\n\treturn value, err\n}}\n"
                    ));
                }
            }
        }
        out
    }

    // ------------------------------------------------------------ services

    fn module_body(&self, module: &str) -> String {
        let mut out = String::new();
        for resource in self.api.all_resources().into_iter().filter(|r| r.module == module) {
            out.push('\n');
            out.push_str(&self.service_def(resource));
        }
        if let Some(def) = self.api.modules.iter().find(|m| m.name == module) {
            for name in &def.enums {
                out.push('\n');
                out.push_str(&self.enum_def(&self.api.enums[name]));
            }
            for name in &def.models {
                out.push('\n');
                out.push_str(&self.model(&self.api.models[name]));
            }
        }
        out
    }

    fn service_def(&self, resource: &Resource) -> String {
        let name = self.service(resource);
        let fallback = format!("{name} is the `{}` API.", resource.id.replace('@', " "));
        let mut out = comment(&resource.doc.clone().map(|d| format!("{name}: {d}")).unwrap_or(fallback), "");
        out.push_str(&format!("type {name} struct {{\n\thttp *httpClient\n"));
        for child in &resource.children {
            let fallback = format!("{} is the `{}` API.", go_name(&child.accessor), child.id);
            out.push_str(&comment(&child.doc.clone().unwrap_or(fallback), "\t"));
            out.push_str(&format!("\t{} *{}\n", go_name(&child.accessor), self.service(child)));
        }
        out.push_str("}\n\n");
        out.push_str(&format!("func new{name}(h *httpClient) *{name} {{\n\treturn &{name}{{http: h"));
        for child in &resource.children {
            out.push_str(&format!(", {}: new{}(h)", go_name(&child.accessor), self.service(child)));
        }
        out.push_str("}\n}\n");
        for method in &resource.methods {
            out.push('\n');
            out.push_str(&self.method(resource, method));
        }
        out
    }

    fn method(&self, resource: &Resource, method: &Method) -> String {
        let service = self.service(resource);
        let name = go_name(&method.name);
        let builder = format!("{}Request", camel(&method.name));
        let label = format!("{}.{} params", resource.id.split('@').next().unwrap_or_default(), camel(&method.name));
        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut path_args: Vec<(String, String)> = Vec::new();
        for p in &method.path_params {
            let mut arg = go_arg(&p.name);
            while !used.insert(arg.clone()) {
                arg.push('2');
            }
            path_args.push((p.wire.clone(), arg));
        }
        let hint = pascal(&format!("{}_{}", resource.class_name, method.name));
        let body_type =
            method.body_type.as_ref().map(|ty| self.go_type(ty, Role::Input, &format!("{hint}Body"), &resource.module));
        let params = method.params.as_ref().map(|p| self.type_name(p));

        let mut args: Vec<String> = path_args.iter().map(|(_, a)| format!("{a} string")).collect();
        if let Some(ty) = &body_type {
            args.push(format!("body {ty}"));
        }
        if let Some(p) = &params {
            args.push(format!("params *{p}"));
        }
        let call_args: Vec<String> = {
            let mut v: Vec<String> = path_args.iter().map(|(_, a)| a.clone()).collect();
            if body_type.is_some() {
                v.push("body".into());
            }
            if params.is_some() {
                v.push("params".into());
            }
            v
        };

        // The request builder.
        let mut out = format!("func (s *{service}) {builder}({}) (*request, error) {{\n", args.join(", "));
        if let Some(p) = &params {
            if method.params_required {
                out.push_str(&format!(
                    "\tif params == nil {{\n\t\treturn nil, &ValidationError{{Label: {}, Issues: []string{{\"params is required\"}}}}\n\t}}\n",
                    serde_json::to_string(&label).expect("string")
                ));
            } else {
                out.push_str(&format!("\tif params == nil {{\n\t\tparams = &{p}{{}}\n\t}}\n"));
            }
            if method.params.as_ref().and_then(|p| self.api.models.get(p)).and_then(|m| self.validation(m)).is_some() {
                out.push_str(&format!(
                    "\tif issues := params.validate(); len(issues) > 0 {{\n\t\treturn nil, &ValidationError{{Label: {}, Issues: issues}}\n\t}}\n",
                    go_string(&label)
                ));
            }
        }
        if body_type.is_some() {
            out.push_str(&format!(
                "\tif body == nil {{\n\t\treturn nil, &ValidationError{{Label: {}, Issues: []string{{\"body is required\"}}}}\n\t}}\n",
                serde_json::to_string(&label).expect("string")
            ));
            let checks = method
                .body_type
                .as_ref()
                .map(|ty| self.checks(ty, &Constraints::default(), "body", "body"))
                .unwrap_or_default();
            if !checks.is_empty() {
                out.push_str(&format!(
                    "\tvar issues []string\n\t{}\n\tif len(issues) > 0 {{\n\t\treturn nil, &ValidationError{{Label: {}, Issues: issues}}\n\t}}\n",
                    checks.join("\n\t"),
                    go_string(&label)
                ));
            }
        }
        let path = if path_args.is_empty() {
            serde_json::to_string(&method.path).expect("string")
        } else {
            let mut template = method.path.clone();
            for (wire, _) in &path_args {
                template = template.replace(&format!("{{{wire}}}"), "{}");
            }
            let names: Vec<String> = path_args.iter().map(|(_, a)| serde_json::to_string(a).expect("string")).collect();
            let values: Vec<String> = path_args.iter().map(|(_, a)| a.clone()).collect();
            out.push_str(&format!(
                "\tpath, err := pathFor({}, []string{{{}}}, {})\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n",
                serde_json::to_string(&template).expect("string"),
                names.join(", "),
                values.join(", ")
            ));
            "path".into()
        };
        let mut fields = vec![format!("method: \"{}\"", method.http_method), format!("path: {path}")];
        let model_has_query = method
            .params
            .as_ref()
            .and_then(|p| self.api.models.get(p))
            .is_some_and(|m| m.fields.iter().any(|f| f.location == Some(Location::Query)));
        if model_has_query {
            fields.push("query: params.query()".into());
        }
        if !method.body_fields.is_empty() {
            match &method.body_wrapper {
                Some(w) => fields
                    .push(format!("body: map[string]any{{{}: params}}", serde_json::to_string(w).expect("string"))),
                None => fields.push("body: params".into()),
            }
            fields.push("hasBody: true".into());
        } else if body_type.is_some() {
            fields.push("body: body".into());
            fields.push("hasBody: true".into());
        } else if method.empty_body {
            fields.push("body: struct{}{}".into());
            fields.push("hasBody: true".into());
        }
        if method.idempotent {
            fields.push("idempotent: true".into());
        }
        if !method.retry {
            fields.push("noRetry: true".into());
        }
        if let Some(timeout_ms) = method.timeout_ms {
            fields.push(format!("timeoutMS: {timeout_ms}"));
        }
        out.push_str(&format!("\treturn &request{{{}}}, nil\n}}\n", fields.join(", ")));

        // The public method.
        let mut doc =
            method.doc.clone().unwrap_or_else(|| format!("{name} calls `{} {}`.", method.http_method, method.path));
        if method.doc.is_some() {
            doc = format!("{name}: {doc}\n\n`{} {}`", method.http_method, method.path);
        }
        if let Some(message) = &method.deprecated {
            doc.push_str(&format!("\n\nDeprecated: {message}"));
        }
        let mut public_args = vec!["ctx context.Context".to_owned()];
        public_args.extend(args.iter().cloned());
        public_args.push("opts ...Option".into());
        let (ret, call, zero) = match &method.response {
            Response::Void => ("error".to_owned(), "doVoid(ctx, s.http, r, opts)".to_owned(), ""),
            Response::Raw => ("(json.RawMessage, error)".to_owned(), "doRaw(ctx, s.http, r, opts)".to_owned(), "nil, "),
            Response::Data(ty) => {
                let go = self.go_type(ty, Role::Output, &format!("{hint}Result"), &resource.module);
                (format!("(*{go}, error)"), format!("doData[{go}](ctx, s.http, r, opts)"), "nil, ")
            }
            Response::Page(ty) => {
                let go = self.go_type(ty, Role::Output, &format!("{hint}Item"), &resource.module);
                (format!("(*Page[{go}], error)"), format!("doPage[{go}](ctx, s.http, r, opts)"), "nil, ")
            }
        };
        out.push('\n');
        out.push_str(&comment(&doc, ""));
        out.push_str(&format!("func (s *{service}) {name}({}) {ret} {{\n", public_args.join(", ")));
        out.push_str(&format!(
            "\tr, err := s.{builder}({})\n\tif err != nil {{\n\t\treturn {zero}err\n\t}}\n",
            call_args.join(", ")
        ));
        out.push_str(&format!("\treturn {call}\n}}\n"));
        if let Response::Page(ty) = &method.response {
            let go = self.go_type(ty, Role::Output, &format!("{hint}Item"), &resource.module);
            out.push_str(&format!(
                "\n// {name}AutoPaging walks every item of every page of {name}, fetching pages as needed:\n//\n//\tfor item, err := range client.{}.{name}AutoPaging(ctx, params) {{ ... }}\nfunc (s *{service}) {name}AutoPaging({}) iter.Seq2[{go}, error] {{\n\tr, err := s.{builder}({})\n\tif err != nil {{\n\t\treturn func(yield func({go}, error) bool) {{\n\t\t\tvar zero {go}\n\t\t\tyield(zero, err)\n\t\t}}\n\t}}\n\treturn autoPage[{go}](ctx, s.http, r, opts)\n}}\n",
                go_name(&resource.accessor),
                public_args.join(", "),
                call_args.join(", ")
            ));
        }
        out
    }

    // ------------------------------------------------------------ clients

    fn client_file(&self) -> String {
        let api = self.api;
        let mut body = String::new();
        for client in &api.clients {
            body.push('\n');
            body.push_str(&self.client_def(client));
        }
        let doc = format!(
            "Package {} is the Go SDK of the {} API.\n\n{}",
            self.package_name, api.project.name, api.project.description
        );
        self.go_file(&body, Some(&doc))
    }

    fn client_def(&self, client: &Client) -> String {
        let api = self.api;
        let name = &client.name;
        let option = go_arg(&client.key_option);
        let fallback = format!("{name} is a client of the {} API.", api.project.name);
        let mut out = comment(&client.doc.clone().map(|d| format!("{name}: {d}")).unwrap_or(fallback), "");
        out.push_str("//\n// Safe for concurrent use. Create it once and reuse it.\n");
        out.push_str(&format!("type {name} struct {{\n\thttp *httpClient\n"));
        let mut group: Option<&String> = None;
        let mut fields = Vec::new();
        for entry in &client.resources {
            let Some(resource) = api.resource(&entry.resource) else { continue };
            if entry.group.as_ref() != group {
                group = entry.group.as_ref();
                if let Some(g) = group {
                    out.push_str(&format!("\n\t// {g}\n\n"));
                }
            }
            let accessor = go_name(&entry.accessor);
            let fallback = format!("{accessor} is the `{}` API.", entry.accessor);
            out.push_str(&comment(&resource.doc.clone().unwrap_or(fallback), "\t"));
            out.push_str(&format!("\t{accessor} *{}\n", self.service(resource)));
            fields.push(format!("{accessor}: new{}(h)", self.service(resource)));
        }
        out.push_str("}\n\n");
        let kind = client.key.as_ref().map(|k| format!("KeyKind{}", go_name(k))).unwrap_or_else(|| "\"\"".into());
        let key_doc = client.key_doc.clone().unwrap_or_else(|| "the API key".into());
        out.push_str(&comment(
            &format!("New{name} checks the key ({key_doc}) and the options and creates a client. Nothing is sent."),
            "",
        ));
        out.push_str(&format!(
            "func New{name}({option} string, opts ...Option) (*{name}, error) {{\n\tkey, err := checkKey({option}, {kind}, {}, {})\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\th, err := newHTTPClient(key, opts)\n\tif err != nil {{\n\t\treturn nil, err\n\t}}\n\treturn &{name}{{http: h{}}}, nil\n}}\n",
            serde_json::to_string(&format!("New{name}")).expect("string"),
            serde_json::to_string(&option).expect("string"),
            fields.iter().map(|f| format!(", {f}")).collect::<String>()
        ));
        if client.server_only {
            let env = &api.project.api_key_env;
            out.push_str(&format!(
                "\n// New{name}FromEnv creates a client with the key in the `{env}` environment variable.\nfunc New{name}FromEnv(opts ...Option) (*{name}, error) {{\n\tkey := os.Getenv({0})\n\tif strings.TrimSpace(key) == \"\" {{\n\t\treturn nil, &ValidationError{{Label: \"New{name}FromEnv arguments\", Issues: []string{{\"set {env} or pass a key to New{name}\"}}}}\n\t}}\n\treturn New{name}(key, opts...)\n}}\n",
                serde_json::to_string(env).expect("string")
            ));
        }
        if let Some(marker) = &api.auth.test_marker {
            out.push_str(&format!(
                "\n// IsTestMode reports whether the client works in the sandbox (its key contains `{marker}`).\nfunc (c *{name}) IsTestMode() bool {{ return IsTestKey(c.http.apiKey) }}\n"
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers() {
        assert_eq!(go_name("account_id"), "AccountID");
        assert_eq!(go_name("payment-links"), "PaymentLinks");
        assert_eq!(go_name("3ds"), "N3ds");
        assert_eq!(go_name("api_version"), "APIVersion");
        assert_eq!(go_arg("customer_id"), "customerID");
        assert_eq!(go_arg("id"), "id");
        assert_eq!(go_arg("url_path"), "urlPath");
        assert_eq!(go_arg("type"), "typeValue");
        assert_eq!(go_arg("params"), "paramsValue");
    }

    #[test]
    fn comments() {
        assert_eq!(comment("a\n\nb", "\t"), "\t// a\n\t//\n\t// b\n");
    }
}
