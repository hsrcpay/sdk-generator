//! Rust emitter: an async SDK on reqwest and serde.
//!
//! Layout of the output (paths relative to the target's `out`):
//!
//! ```text
//! src/{client,error,http,key,macros,types,webhooks}.rs   runtime (templates)
//! src/resources/<module>.rs                               resources, params builders, models and enums
//! src/resources/mod.rs, src/lib.rs                        module tree and re-exports
//! Cargo.toml                                              generated; keeps the version already in the output
//! README.md                                               scaffold, written once
//! ```

mod types;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::{Context, Result, bail};
use indexmap::IndexMap;
use sdkgen_core::builder::SHARED_MODULE;
use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::ir::{Api, Client, Location, Method, Resource, Response, Role, TypeRef};
use sdkgen_core::naming::{pascal, shouty, snake};
use sdkgen_core::pattern::{Dialect, request_patterns};
use sdkgen_core::support::models_with_rules;
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};
use serde_json::{Value, json};

use crate::types::{TypeWriter, Unions, doc, field_ident};

/// The Rust emitter.
pub struct RustEmitter;

const TEMPLATES: &[(&str, &str)] = &[
    ("Cargo.toml", include_str!("../templates/Cargo.toml")),
    ("README.md", include_str!("../templates/README.md")),
    ("rustfmt.toml", include_str!("../templates/rustfmt.toml")),
    ("src/macros.rs", include_str!("../templates/src/macros.rs")),
    ("src/error.rs", include_str!("../templates/src/error.rs")),
    ("src/http.rs", include_str!("../templates/src/http.rs")),
    ("src/key.rs", include_str!("../templates/src/key.rs")),
    ("src/client.rs", include_str!("../templates/src/client.rs")),
    ("src/types.rs", include_str!("../templates/src/types.rs")),
    ("src/webhooks.rs", include_str!("../templates/src/webhooks.rs")),
];

const OPTIONS: &[(&str, &str, &str)] = &[
    ("user_agent", "<slug>-rust", "User-Agent product token"),
    ("crate_name", "<package>", "Crate name used in docs (`use <crate>::...`)"),
    ("rustfmt", "true", "Format the generated code with rustfmt (when installed), using the emitted rustfmt.toml"),
];

impl Emitter for RustEmitter {
    fn id(&self) -> &'static str {
        "rust"
    }

    fn description(&self) -> &'static str {
        "Rust SDK (async, reqwest + serde, builder params, paginators)"
    }

    fn templates(&self) -> &'static [(&'static str, &'static str)] {
        TEMPLATES
    }

    fn options(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        OPTIONS
    }

    fn emit(&self, ctx: &EmitContext<'_>) -> Result<Vec<GeneratedFile>> {
        let mut files = Generator::new(ctx)?.run()?;
        if ctx.option("rustfmt", true)? {
            let config =
                files.iter().find(|f| f.path == "rustfmt.toml").map(|f| f.contents.clone()).unwrap_or_default();
            format_files(&mut files, &config)?;
        }
        Ok(files)
    }
}

/// Runs every `.rs` file through `rustfmt`, so the output matches `cargo fmt`. Skipped when rustfmt is missing.
fn format_files(files: &mut [GeneratedFile], config: &str) -> Result<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut args = vec!["--edition".to_owned(), "2024".to_owned(), "--emit".to_owned(), "stdout".to_owned()];
    let options: Vec<String> = config
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| format!("{}={}", key.trim(), value.trim().trim_matches('"')))
        .collect();
    if !options.is_empty() {
        args.push("--config".into());
        args.push(options.join(","));
    }
    if Command::new("rustfmt").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
        return Ok(());
    }
    for file in files.iter_mut().filter(|f| f.path.ends_with(".rs")) {
        let mut child = Command::new("rustfmt")
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("running rustfmt")?;
        child.stdin.take().expect("stdin").write_all(file.contents.as_bytes())?;
        let output = child.wait_with_output()?;
        if !output.status.success() {
            anyhow::bail!("rustfmt failed on {}: {}", file.path, String::from_utf8_lossy(&output.stderr).trim());
        }
        file.contents = String::from_utf8(output.stdout).context("rustfmt output")?;
    }
    Ok(())
}

pub(crate) struct Generator<'a> {
    pub(crate) api: &'a Api,
    ctx: &'a EmitContext<'a>,
    header: String,
    pub(crate) unions: RefCell<Unions>,
    /// Request patterns as `regex-lite` reads them.
    pub(crate) patterns: BTreeMap<String, String>,
    /// Input models that get a `check_patterns()`.
    pub(crate) checked: HashSet<String>,
}

impl<'a> Generator<'a> {
    fn new(ctx: &'a EmitContext<'a>) -> Result<Self> {
        Ok(Self {
            api: ctx.api,
            ctx,
            header: format!(
                "// {GENERATED_MARKER}\n// sdkgen {}, {} API {}.",
                ctx.generator_version, ctx.api.project.name, ctx.api.project.api_version
            ),
            unions: RefCell::new(Unions::default()),
            patterns: request_patterns(ctx.api, Dialect::Rust)?,
            checked: models_with_rules(ctx.api, |f| f.ty.is_text() && f.constraints.pattern.is_some()),
        })
    }

    fn package(&self) -> String {
        self.ctx.target.package.clone().unwrap_or_else(|| self.api.project.slug.clone())
    }

    fn run(&self) -> Result<Vec<GeneratedFile>> {
        let mut files = Vec::new();
        let mut modules = Vec::new();
        for module in &self.api.modules {
            if module.name == SHARED_MODULE {
                continue;
            }
            let name = snake(&module.name);
            files.push(GeneratedFile::new(format!("src/resources/{name}.rs"), self.module_file(&module.name)));
            modules.push(name);
        }
        let shared = self.shared_types();
        let context = self.template_context(shared)?;
        for (path, _) in TEMPLATES {
            if *path == "src/webhooks.rs" && !self.api.webhooks.enabled {
                continue;
            }
            let text = self.ctx.templates.render(path, &context)?;
            // A project template of the manifest can predate the pattern checks.
            if *path == "Cargo.toml" && !self.checked.is_empty() && !text.contains("regex-lite") {
                bail!(
                    "the Cargo.toml template needs the dependency `regex-lite = \"0.1\"`: requests have pattern rules"
                );
            }
            files.push(if *path == "README.md" {
                GeneratedFile::scaffold(*path, text)
            } else {
                GeneratedFile::new(*path, text)
            });
        }
        let mut mod_rs = format!(
            "{}\n//! One module per API resource. Each module adds its accessors to the clients.\n\n",
            self.header
        );
        for name in &modules {
            mod_rs.push_str(&format!("pub mod {name};\n"));
        }
        files.push(GeneratedFile::new("src/resources/mod.rs", mod_rs));
        files.push(GeneratedFile::new("src/lib.rs", self.lib_rs()));
        Ok(files)
    }

    fn template_context(&self, shared_types: String) -> Result<Value> {
        let api = self.api;
        let keys: Vec<Value> = api
            .auth
            .keys
            .iter()
            .map(|(name, def)| {
                let client = api.clients.iter().find(|c| c.key.as_deref() == Some(name)).map(|c| c.name.clone());
                let example = def
                    .example
                    .clone()
                    .unwrap_or_else(|| def.prefixes.iter().map(|p| format!("{p}...")).collect::<Vec<_>>().join(" or "));
                json!({ "name": name, "variant": pascal(name), "prefixes": def.prefixes, "example": example, "client": client })
            })
            .collect();
        let clients: Vec<Value> = api
            .clients
            .iter()
            .map(|c| {
                let fallback = format!("Client of the {} API.", api.project.name);
                json!({
                    "name": c.name,
                    "doc": doc(c.doc.as_deref().unwrap_or(&fallback), "").trim_end(),
                    "option": snake(&c.key_option),
                    "key_variant": c.key.as_ref().map(|k| pascal(k)),
                    "server_only": c.server_only,
                })
            })
            .collect();
        let version = self
            .ctx
            .target
            .version
            .clone()
            .or_else(|| self.ctx.existing("Cargo.toml").and_then(|text| cargo_version(&text)))
            .unwrap_or_else(|| "0.1.0".into());
        let author = match &api.project.author_email {
            Some(email) => format!("{} <{email}>", api.project.author_name),
            None => api.project.author_name.clone(),
        };
        let header = &api.auth.header;
        let auth_header = if header.eq_ignore_ascii_case("authorization") {
            "reqwest::header::AUTHORIZATION".to_owned()
        } else {
            serde_json::to_string(header)?
        };
        Ok(json!({
            "header": self.header,
            "marker": GENERATED_MARKER,
            "project": api.project,
            "http": api.http,
            "auth": api.auth,
            "auth_header_rs": auth_header,
            "auth_prefix": if api.auth.scheme.is_empty() { String::new() } else { format!("{} ", api.auth.scheme) },
            "keys": keys,
            "clients": clients,
            "api_version": api.api_version,
            "idempotency": api.idempotency,
            "webhooks": api.webhooks,
            "data_field": api.data_field,
            "page_items": api.page_items,
            "page_fields": api.page_fields,
            "error_codes": api.errors.codes.iter().map(|c| json!({ "const": shouty(c), "value": c })).collect::<Vec<_>>(),
            "user_agent": self.ctx.option("user_agent", format!("{}-rust", api.project.slug))?,
            "package": self.package(),
            "crate": self.ctx.option("crate_name", snake(&self.package()))?,
            "version": version,
            "author": author,
            "repository": self.ctx.target.repository,
            "shared_types": shared_types,
            "has_patterns": !self.checked.is_empty(),
            // `pub mod webhooks` (signature helpers) shadows a `webhooks` resource module in `pub use resources::*`;
            // the helper module re-exports the resource types so `hsrcpay::webhooks::Webhook` still resolves.
            "webhooks_resource_module": api.modules.iter().any(|m| snake(&m.name) == "webhooks"),
        }))
    }

    fn lib_rs(&self) -> String {
        let api = self.api;
        let mut out = format!("{}\n", self.header);
        let intro = format!(
            "{}\n\nEvery method returns a [`Call`]: `.await` it, or change that one call first with `.timeout(..)`, \
             `.max_retries(..)`, `.idempotency_key(..)` or `.header(..)`. `.with_response()` also returns the HTTP status, \
             headers and request id; list calls have `.paginate()`.",
            api.project.description
        );
        out.push_str(&doc(&intro, "").replace("///", "//!"));
        out.push_str("\n#[cfg(not(any(feature = \"rustls\", feature = \"native-tls\")))]\n");
        out.push_str(&format!(
            "compile_error!(\"{} needs a TLS backend: enable the `rustls` (default) or the `native-tls` feature\");\n\n",
            self.package()
        ));
        out.push_str(
            "#[macro_use]\nmod macros;\n\nmod client;\nmod error;\nmod http;\nmod key;\nmod resources;\nmod types;\n",
        );
        if api.webhooks.enabled {
            out.push_str("pub mod webhooks;\n");
        }
        out.push('\n');
        let mut client_exports: Vec<String> = api.clients.iter().map(|c| c.name.clone()).collect();
        client_exports.push("ClientBuilder".into());
        client_exports.push("DEFAULT_BASE_URL".into());
        if api.api_version.header.is_some() {
            client_exports.push("API_VERSION".into());
        }
        client_exports.sort();
        out.push_str(&format!("pub use client::{{{}}};\n", client_exports.join(", ")));
        if api.errors.codes.is_empty() {
            out.push_str("pub use error::{ApiError, Error, ErrorKind, Timeout};\n");
        } else {
            out.push_str("pub use error::{ApiError, Error, ErrorKind, Timeout, codes};\n");
        }
        out.push_str("pub use http::{Call, Paginator, Response, new_idempotency_key};\n");
        if api.auth.test_marker.is_some() {
            out.push_str("pub use key::{KeyKind, is_test_key};\n");
        } else {
            out.push_str("pub use key::KeyKind;\n");
        }
        out.push_str("pub use resources::*;\n");
        let mut shared: Vec<String> = vec!["Metadata".into(), "Page".into()];
        if let Some(module) = api.modules.iter().find(|m| m.name == SHARED_MODULE) {
            shared.extend(module.models.iter().cloned());
            shared.extend(module.enums.iter().cloned());
        }
        shared.extend(self.unions.borrow().in_module(SHARED_MODULE));
        shared.sort();
        out.push_str(&format!("pub use types::{{{}}};\n\n", shared.join(", ")));
        out.push_str("/// Version of this SDK, as sent in the `User-Agent` header.\n");
        out.push_str("pub const SDK_VERSION: &str = env!(\"CARGO_PKG_VERSION\");\n");
        out
    }

    fn shared_types(&self) -> String {
        let Some(module) = self.api.modules.iter().find(|m| m.name == SHARED_MODULE) else { return String::new() };
        let writer = TypeWriter::new(self, SHARED_MODULE);
        let mut out = String::new();
        for name in &module.enums {
            out.push('\n');
            out.push_str(&writer.enum_def(&self.api.enums[name]));
        }
        for name in &module.models {
            out.push('\n');
            out.push_str(&writer.model(&self.api.models[name]));
        }
        out.push_str(&writer.unions_for_module());
        out
    }

    /// Struct name of a resource. Adds `Resource` when a model or enum already has the name.
    pub(crate) fn resource_struct(&self, resource: &Resource) -> String {
        let name = resource.class_name.clone();
        if self.api.models.contains_key(&name) || self.api.enums.contains_key(&name) {
            format!("{name}Resource")
        } else {
            name
        }
    }

    fn module_file(&self, module: &str) -> String {
        let writer = TypeWriter::new(self, module);
        let mut body = String::new();

        let resources: Vec<&Resource> = self.api.all_resources().into_iter().filter(|r| r.module == module).collect();
        for resource in &resources {
            body.push_str(&self.resource(resource, &writer));
        }
        let def = self.api.modules.iter().find(|m| m.name == module).expect("module");
        for name in &def.enums {
            body.push('\n');
            body.push_str(&writer.enum_def(&self.api.enums[name]));
        }
        for name in &def.models {
            body.push('\n');
            body.push_str(&writer.model(&self.api.models[name]));
        }
        body.push_str(&writer.unions_for_module());

        let mut out = format!("{}\n", self.header);
        let top = resources.iter().find(|r| !r.id.contains('.')).or(resources.first());
        match top.and_then(|r| r.module_doc.as_ref()) {
            Some(text) => out.push_str(&doc(text, "").replace("///", "//!")),
            None => out.push_str(&format!("//! The {} API.\n", top.map_or(module, |r| r.class_name.as_str()))),
        }
        if def.models.iter().any(|name| self.api.models[name].fields.iter().any(|f| f.doc.is_none())) {
            out.push_str("// Some fields have no description in the API spec.\n#![allow(missing_docs)]\n");
        }
        out.push('\n');
        let mut uses = Vec::new();
        let serialize = body.contains("Serialize");
        let deserialize = body.contains("Deserialize");
        match (serialize, deserialize) {
            (true, true) => uses.push("use serde::{Deserialize, Serialize};".to_owned()),
            (true, false) => uses.push("use serde::Serialize;".to_owned()),
            (false, true) => uses.push("use serde::Deserialize;".to_owned()),
            (false, false) => {}
        }
        let mut http = Vec::new();
        for name in ["Call", "HttpClient", "Request"] {
            if body.contains(&format!("{name}::"))
                || body.contains(&format!("{name}<"))
                || body.contains(&format!("&'a {name}"))
            {
                http.push(name);
            }
        }
        if !http.is_empty() {
            uses.push(format!("use crate::http::{{{}}};", http.join(", ")));
        }
        if body.contains("Page<") {
            uses.push("use crate::types::Page;".into());
        }
        if !uses.is_empty() {
            out.push_str(&uses.join("\n"));
            out.push_str("\n\n");
        }
        out.push_str(body.trim_start_matches('\n'));
        out
    }

    fn resource(&self, resource: &Resource, writer: &TypeWriter<'_>) -> String {
        let name = self.resource_struct(resource);
        let mut out = String::new();
        for client in &self.api.clients {
            if let Some(entry) = client.resources.iter().find(|r| r.resource == resource.id) {
                out.push_str(&self.client_accessor(client, &entry.accessor, resource, &name));
            }
        }
        let fallback = format!("The `{}` API.", resource.id.replace('@', " "));
        out.push_str(&doc(resource.doc.as_deref().unwrap_or(&fallback), ""));
        out.push_str(&format!(
            "#[derive(Debug, Clone, Copy)]\npub struct {name}<'a> {{\n    pub(crate) http: &'a HttpClient,\n}}\n\n"
        ));
        out.push_str(&format!("impl<'a> {name}<'a> {{\n"));
        let mut first = true;
        for child in &resource.children {
            if !first {
                out.push('\n');
            }
            first = false;
            let child_struct = self.resource_struct(child);
            let path = if child.module == resource.module {
                child_struct.clone()
            } else {
                format!("crate::resources::{}::{child_struct}", snake(&child.module))
            };
            let fallback = format!("The `{}` API.", child.id);
            out.push_str(&doc(child.doc.as_deref().unwrap_or(&fallback), "    "));
            out.push_str(&format!(
                "    pub fn {}(&self) -> {path}<'a> {{\n        {path} {{ http: self.http }}\n    }}\n",
                method_ident(&child.accessor)
            ));
        }
        for method in &resource.methods {
            if !first {
                out.push('\n');
            }
            first = false;
            out.push_str(&self.method(method, writer));
        }
        out.push_str("}\n\n");
        out
    }

    fn client_accessor(&self, client: &Client, accessor: &str, resource: &Resource, name: &str) -> String {
        let fallback = format!("The `{accessor}` API.");
        format!(
            "impl crate::{} {{\n{}    pub fn {}(&self) -> {name}<'_> {{\n        {name} {{ http: self.http() }}\n    }}\n}}\n\n",
            client.name,
            doc(resource.doc.as_deref().unwrap_or(&fallback), "    "),
            method_ident(accessor)
        )
    }

    fn method(&self, method: &Method, writer: &TypeWriter<'_>) -> String {
        let mut out = String::new();
        let mut text = method.doc.clone().unwrap_or_default();
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str(&format!("`{} {}`", method.http_method, method.path));
        out.push_str(&doc(&text, "    "));
        if let Some(message) = &method.deprecated {
            out.push_str(&format!("    #[deprecated(note = {})]\n", serde_json::to_string(message).expect("string")));
        }
        let mut args = vec!["&self".to_owned()];
        let mut used: BTreeSet<String> = ["self", "params", "request", "body"].iter().map(|s| s.to_string()).collect();
        let mut path_args = IndexMap::new();
        for p in &method.path_params {
            let mut arg = snake(&p.name);
            if used.contains(&arg) || is_keyword(&arg) {
                arg = format!("{arg}_value");
            }
            used.insert(arg.clone());
            args.push(format!("{arg}: &str"));
            path_args.insert(p.wire.clone(), arg);
        }
        if let Some(params) = &method.params {
            if let Some(body_type) = &method.body_type {
                // A body that is not an object (a union, an array) comes first; the query params follow it.
                let hint = union_name(body_type).unwrap_or_else(|| format!("{}Body", pascal(&method.name)));
                let ty = writer.rust_type(body_type, &hint, Role::Input);
                args.push(format!("body: {ty}"));
            }
            args.push(format!("params: {}", writer.model_path(params)));
        } else if let Some(body_type) = &method.body_type {
            let hint = union_name(body_type).unwrap_or_else(|| format!("{}Body", pascal(&method.name)));
            let ty = writer.rust_type(body_type, &hint, Role::Input);
            args.push(format!("params: {ty}"));
        }
        let (ret, constructor) = match &method.response {
            Response::Void => ("()".to_owned(), "Call::empty"),
            Response::Raw => ("serde_json::Value".to_owned(), "Call::data"),
            Response::Data(ty) => {
                (writer.rust_type(ty, &format!("{}Result", pascal(&method.name)), Role::Output), "Call::data")
            }
            Response::Page(ty) => {
                let item = writer.rust_type(ty, &format!("{}Item", pascal(&method.name)), Role::Output);
                (format!("Page<{item}>"), "Call::page")
            }
        };
        let signature = format!("    pub fn {}({}) -> Call<{ret}> {{\n", method_ident(&method.name), args.join(", "));
        if signature.len() > 121 {
            out.push_str(&format!("    pub fn {}(\n", method_ident(&method.name)));
            for arg in &args {
                out.push_str(&format!("        {arg},\n"));
            }
            out.push_str(&format!("    ) -> Call<{ret}> {{\n"));
        } else {
            out.push_str(&signature);
        }

        let segments: Vec<String> = method
            .path
            .split('/')
            .filter(|s| !s.is_empty())
            .map(|s| match s.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                Some(wire) => path_args.get(wire).cloned().unwrap_or_else(|| snake(wire)),
                None => format!("\"{s}\""),
            })
            .collect();
        let verb = method.http_method.to_ascii_lowercase();
        let mut chain: Vec<String> = Vec::new();
        if let Some(ty) = &method.body_type {
            let checks = writer.pattern_checks(ty, None, "body");
            if !checks.is_empty() {
                let arg = if method.params.is_some() { "body" } else { "params" };
                chain.push(format!(".check(|issues| {{ let value = &{arg}; {checks} }})"));
            }
        }
        if method.params.as_ref().is_some_and(|p| self.checked.contains(p)) {
            chain.push(".check(|issues| params.check_patterns(\"\", issues))".into());
        }
        if let Some(model) = method.params.as_ref().and_then(|p| self.api.models.get(p)) {
            if !method.body_fields.is_empty() {
                for field in model.fields.iter().filter(|f| f.location == Some(Location::Query)) {
                    let ident = field_ident(&field.name);
                    let value = if writer.is_optional(field) {
                        format!("params.{ident}.as_ref()")
                    } else {
                        format!("Some(&params.{ident})")
                    };
                    chain.push(format!(".query_field(\"{}\", {value})", field.name));
                }
                match &method.body_wrapper {
                    Some(wrapper) => chain.push(format!(".json(&serde_json::json!({{ \"{wrapper}\": &params }}))")),
                    None => chain.push(".json(&params)".into()),
                }
            } else if !method.query_fields.is_empty() {
                chain.push(".query(&params)".into());
            }
            if method.body_type.is_some() {
                chain.push(".json(&body)".into());
            }
        } else if method.body_type.is_some() {
            chain.push(".json(&params)".into());
        }
        if method.empty_body && method.body_fields.is_empty() && method.body_type.is_none() {
            chain.push(".json(&serde_json::json!({}))".into());
        }
        if method.idempotent {
            chain.push(".idempotent()".into());
        }
        if !method.retry {
            chain.push(".no_retry()".into());
        }
        if let Some(timeout_ms) = method.timeout_ms {
            chain.push(format!(".timeout_ms({timeout_ms})"));
        }
        let request = format!("Request::{verb}(&[{}]){}", segments.join(", "), chain.join(""));
        let line = format!("        {constructor}(self.http, {request})\n");
        if line.len() <= 121 {
            out.push_str(&line);
        } else {
            out.push_str(&format!("        let request = Request::{verb}(&[{}])", segments.join(", ")));
            for part in &chain {
                out.push_str(&format!("\n            {part}"));
            }
            out.push_str(&format!(";\n        {constructor}(self.http, request)\n"));
        }
        out.push_str("    }\n");
        out
    }
}

fn cargo_version(text: &str) -> Option<String> {
    let package = text.split("[package]").nth(1)?;
    for line in package.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            break;
        }
        if let Some(rest) = line.strip_prefix("version") {
            let value = rest.trim_start().strip_prefix('=')?.trim().trim_matches('"');
            return Some(value.to_owned());
        }
    }
    None
}

pub(crate) fn is_keyword(word: &str) -> bool {
    matches!(
        word,
        "as" | "break"
            | "const"
            | "continue"
            | "crate"
            | "else"
            | "enum"
            | "extern"
            | "false"
            | "fn"
            | "for"
            | "if"
            | "impl"
            | "in"
            | "let"
            | "loop"
            | "match"
            | "mod"
            | "move"
            | "mut"
            | "pub"
            | "ref"
            | "return"
            | "self"
            | "Self"
            | "static"
            | "struct"
            | "super"
            | "trait"
            | "true"
            | "type"
            | "unsafe"
            | "use"
            | "where"
            | "while"
            | "async"
            | "await"
            | "dyn"
            | "abstract"
            | "become"
            | "box"
            | "do"
            | "final"
            | "macro"
            | "override"
            | "priv"
            | "typeof"
            | "unsized"
            | "virtual"
            | "yield"
            | "try"
            | "gen"
    )
}

pub(crate) fn method_ident(name: &str) -> String {
    let ident = snake(name);
    if matches!(ident.as_str(), "self" | "super" | "crate" | "Self") {
        format!("{ident}_")
    } else if is_keyword(&ident) {
        format!("r#{ident}")
    } else {
        ident
    }
}

/// Name of a union body from its variants: `CreatePetParamsCat` + `CreatePetParamsDog` → `CreatePetParams`.
fn union_name(ty: &TypeRef) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(
            cargo_version("[package]\nname = \"x\"\nversion = \"1.2.3\"\n[dependencies]\n").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(cargo_version("[dependencies]\nversion = \"9\"\n"), None);
        assert_eq!(method_ident("type"), "r#type");
        assert_eq!(method_ident("markPrimary"), "mark_primary");
    }

    #[test]
    fn union_names_come_from_the_common_prefix() {
        let model = |name: &str| TypeRef::Model { name: name.into() };
        let union =
            |names: &[&str]| TypeRef::Union { variants: names.iter().map(|n| model(n)).collect(), discriminator: None };
        assert_eq!(
            union_name(&union(&["CreatePetParamsCat", "CreatePetParamsDog"])).as_deref(),
            Some("CreatePetParams")
        );
        assert_eq!(union_name(&union(&["PayCard", "PayCash"])).as_deref(), Some("Pay"));
        assert_eq!(union_name(&union(&["Ab", "Cd"])), None);
    }
}
