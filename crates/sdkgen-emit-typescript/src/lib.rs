//! TypeScript emitter: a zod-validated, fetch-based SDK for Node.js and Bun.
//!
//! Layout of the output (paths relative to the target's `out`):
//!
//! ```text
//! src/core/*.ts                 runtime (templates: http, config, errors, key, classify, resource, schemas)
//! src/modules/<module>/         schemas.ts (zod schemas + types), resource.ts (resource classes), index.ts
//! src/<client>.ts               one file per client
//! src/index.ts                  public exports
//! package.json                  merged: generated keys are rewritten, everything else is kept
//! scripts/, tsconfig.json, ...  scaffolds, written once
//! ```

mod schemas;

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use sdkgen_core::builder::SHARED_MODULE;
use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::ir::{Api, Client, Method, Resource, Response, Role};
use sdkgen_core::naming::{camel, kebab, shouty};
use sdkgen_core::pattern::{Dialect, request_patterns};
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};
use serde_json::{Value, json};

use crate::schemas::{Imports, SchemaWriter};

/// The TypeScript emitter.
pub struct TypeScriptEmitter;

const TEMPLATES: &[(&str, &str)] = &[
    ("src/core/http.ts", include_str!("../templates/src/core/http.ts")),
    ("src/core/config.ts", include_str!("../templates/src/core/config.ts")),
    ("src/core/errors.ts", include_str!("../templates/src/core/errors.ts")),
    ("src/core/key.ts", include_str!("../templates/src/core/key.ts")),
    ("src/core/classify.ts", include_str!("../templates/src/core/classify.ts")),
    ("src/core/resource.ts", include_str!("../templates/src/core/resource.ts")),
    ("src/core/schemas.ts", include_str!("../templates/src/core/schemas.ts")),
    ("src/core/webhooks.ts", include_str!("../templates/src/core/webhooks.ts")),
    ("scripts/build.ts", include_str!("../templates/scripts/build.ts")),
    ("scripts/verify-dist.ts", include_str!("../templates/scripts/verify-dist.ts")),
    ("tsconfig.json", include_str!("../templates/tsconfig.json")),
    ("gitignore", include_str!("../templates/gitignore")),
    ("README.md", include_str!("../templates/README.md")),
];

const OPTIONS: &[(&str, &str, &str)] = &[
    ("user_agent", "<slug>-node", "User-Agent product token"),
    ("resource_suffix", "Resource", "Suffix of resource class names"),
    ("strict_responses", "false", "Response objects reject unknown keys (default: kept, z.looseObject)"),
    ("zod_version", "^4.1.0", "zod range written into package.json when it has none"),
    ("node_engine", ">=20", "engines.node of package.json"),
    ("scaffold", "true", "Write README, tsconfig, scripts and .gitignore when missing"),
    ("extra_templates", "[]", "More template paths (from the templates dir) to render into the output"),
];

impl Emitter for TypeScriptEmitter {
    fn id(&self) -> &'static str {
        "typescript"
    }

    fn description(&self) -> &'static str {
        "TypeScript SDK (zod schemas, fetch, ESM + CJS build with Bun)"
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

pub(crate) struct Generator<'a> {
    pub(crate) api: &'a Api,
    ctx: &'a EmitContext<'a>,
    pub(crate) prefix: String,
    resource_suffix: String,
    pub(crate) strict_responses: bool,
    header: String,
}

impl<'a> Generator<'a> {
    fn new(ctx: &'a EmitContext<'a>) -> Result<Self> {
        Ok(Self {
            api: ctx.api,
            ctx,
            prefix: ctx.api.project.prefix.clone(),
            resource_suffix: ctx.option("resource_suffix", "Resource".to_owned())?,
            strict_responses: ctx.option("strict_responses", false)?,
            header: format!(
                "// {GENERATED_MARKER}\n// sdkgen {}, {} API {}.",
                ctx.generator_version, ctx.api.project.name, ctx.api.project.api_version
            ),
        })
    }

    fn run(&self) -> Result<Vec<GeneratedFile>> {
        request_patterns(self.api, Dialect::EcmaScript)?;
        let mut files = Vec::new();
        let context = self.template_context()?;
        for (path, _) in TEMPLATES.iter().filter(|(p, _)| p.starts_with("src/")) {
            if *path == "src/core/webhooks.ts" && !self.api.webhooks.enabled {
                continue;
            }
            let text = self.ctx.templates.render(path, &context)?;
            files.push(GeneratedFile::new(*path, collapse_blank_lines(&text)));
        }
        if self.ctx.option("scaffold", true)? {
            for (path, _) in TEMPLATES.iter().filter(|(p, _)| !p.starts_with("src/")) {
                let out = if *path == "gitignore" { ".gitignore".to_owned() } else { (*path).to_owned() };
                files.push(GeneratedFile::scaffold(out, self.ctx.templates.render(path, &context)?));
            }
        }
        for extra in self.ctx.option::<Vec<String>>("extra_templates", Vec::new())? {
            files.push(GeneratedFile::new(extra.clone(), self.ctx.templates.render(&extra, &context)?));
        }

        for module in &self.api.modules {
            if module.name == SHARED_MODULE {
                continue;
            }
            let resources = self.module_resources(&module.name);
            let dir = format!("src/modules/{}", module.name);
            files.push(GeneratedFile::new(format!("{dir}/schemas.ts"), self.module_schemas(&module.name)));
            let mut index = format!("{}\nexport * from \"./schemas\";\n", self.header);
            if !resources.is_empty() {
                files.push(GeneratedFile::new(
                    format!("{dir}/resource.ts"),
                    self.module_resources_file(&module.name, &resources),
                ));
                let classes: BTreeSet<String> = resources.iter().map(|r| self.class(r)).collect();
                index.push_str(&format!(
                    "export {{ {} }} from \"./resource\";\n",
                    classes.into_iter().collect::<Vec<_>>().join(", ")
                ));
            }
            files.push(GeneratedFile::new(format!("{dir}/index.ts"), index));
        }
        for client in &self.api.clients {
            files.push(GeneratedFile::new(format!("src/{}.ts", kebab(&client.name)), self.client_file(client)));
        }
        files.push(GeneratedFile::new("src/index.ts", self.index_file()));
        files.push(GeneratedFile::new("package.json", self.package_json()?));
        Ok(files)
    }

    // ------------------------------------------------------------ naming

    pub(crate) fn class(&self, resource: &Resource) -> String {
        format!("{}{}", resource.class_name, self.resource_suffix)
    }

    fn client_class(&self, client: &Client) -> String {
        format!("{}{}", self.prefix, client.name)
    }

    fn module_resources(&self, module: &str) -> Vec<&'a Resource> {
        fn post_order<'r>(resource: &'r Resource, out: &mut Vec<&'r Resource>) {
            for child in &resource.children {
                post_order(child, out);
            }
            out.push(resource);
        }
        let mut all = Vec::new();
        for top in &self.api.resources {
            post_order(top, &mut all);
        }
        all.into_iter().filter(|r| r.module == module).collect()
    }

    /// `customers.addresses` → `customers.addresses`, `checkout_sessions` → `checkoutSessions`.
    fn label(resource: &Resource) -> String {
        resource.id.split('@').next().unwrap_or_default().split('.').map(camel).collect::<Vec<_>>().join(".")
    }

    // ------------------------------------------------------------ templates

    fn template_context(&self) -> Result<Value> {
        let api = self.api;
        let keys: Vec<Value> = api
            .auth
            .keys
            .iter()
            .map(|(name, def)| {
                let client = api.clients.iter().find(|c| c.key.as_deref() == Some(name)).map(|c| self.client_class(c));
                json!({
                    "name": name,
                    "const": shouty(name),
                    "prefixes": def.prefixes,
                    "example": def.example.clone().unwrap_or_else(|| def.prefixes.iter().map(|p| format!("{p}...")).collect::<Vec<_>>().join(" or ")),
                    "browser_safe": def.browser_safe,
                    "client": client,
                })
            })
            .collect();
        let browser = api
            .clients
            .iter()
            .find(|c| c.key.as_ref().and_then(|k| api.auth.keys.get(k)).is_some_and(|k| k.browser_safe));
        let browser_hint = match browser {
            Some(client) => format!(
                "Use {} with a {} key, or pass dangerouslyAllowBrowser: true if you understand the risk.",
                self.client_class(client),
                client.key.clone().unwrap_or_default()
            ),
            None => "Pass dangerouslyAllowBrowser: true if you understand the risk.".to_owned(),
        };
        let idempotent: BTreeSet<String> = api
            .all_resources()
            .iter()
            .flat_map(|r| {
                r.methods
                    .iter()
                    .filter(|m| m.idempotent)
                    .map(move |m| format!("`{}.{}`", Self::label(r), camel(&m.name)))
            })
            .collect();
        let main_client = api.clients.first();
        let verify_client = main_client.map(|c| {
            let marker = api.auth.test_marker.clone().unwrap_or_else(|| "_test_".into());
            let key = c
                .key
                .as_ref()
                .and_then(|k| api.auth.keys.get(k))
                .and_then(|k| k.prefixes.first().cloned())
                .map(|p| format!("{}{}smoke", p.trim_end_matches('_'), marker))
                .unwrap_or_else(|| "smoke".into());
            json!({
                "class": self.client_class(c),
                "option": camel(&c.key_option),
                "key": key,
                "accessors": c.resources.iter().take(2).map(|r| camel(&r.accessor)).collect::<Vec<_>>(),
            })
        });
        let mut verify_exports = Vec::new();
        if let Some(c) = main_client {
            verify_exports.push(self.client_class(c));
        }
        for suffix in ["ApiError", "ConnectionError", "TimeoutError", "OutcomeUnknownError", "AbortError"] {
            verify_exports.push(format!("{}{suffix}", self.prefix));
        }
        if let Some(first) = api.resources.first() {
            verify_exports.push(self.class(first));
        }
        let mut shared = String::new();
        if let Some(module) = api.modules.iter().find(|m| m.name == SHARED_MODULE)
            && !(module.models.is_empty() && module.enums.is_empty())
        {
            let mut imports = Imports::default();
            shared = SchemaWriter::new(self, SHARED_MODULE).write(&module.enums, &module.models, &mut imports);
        }
        let mut error_classes: Vec<(u8, Value)> = Vec::new();
        for (status, name) in &api.errors.classes {
            let (rank, test, doc) = match status.as_str() {
                "4xx" => (1, "status >= 400 && status < 500".to_owned(), "Any other 4xx answer.".to_owned()),
                "5xx" => (1, "status >= 500".to_owned(), "The API failed (5xx).".to_owned()),
                code => (0, format!("status === {code}"), format!("The API answered {code}.")),
            };
            error_classes.push((rank, json!({ "name": name, "test": test, "doc": doc })));
        }
        error_classes.sort_by_key(|(rank, _)| *rank);
        let error_classes: Vec<Value> = error_classes.into_iter().map(|(_, v)| v).collect();
        let error_codes: Vec<Value> =
            api.errors.codes.iter().map(|c| json!({ "const": shouty(c), "value": c })).collect();
        let mut http = serde_json::to_value(&api.http)?;
        http["timeout_ms_ts"] = Value::String(ts_number(api.http.timeout_ms));
        let auth_header = &api.auth.header;
        Ok(json!({
            "header": self.header,
            "prefix": self.prefix,
            "project": api.project,
            "http": http,
            "auth": api.auth,
            "auth_header_ts": if is_ident(auth_header) { auth_header.clone() } else { serde_json::to_string(auth_header)? },
            "auth_prefix": if api.auth.scheme.is_empty() { String::new() } else { format!("{} ", api.auth.scheme) },
            "keys": keys,
            "api_version": api.api_version,
            "idempotency": api.idempotency,
            "webhooks": api.webhooks,
            "data_field": api.data_field,
            "page_items": api.page_items,
            "page_fields": api.page_fields,
            "error_classes": error_classes,
            "error_codes": error_codes,
            "browser_hint": browser_hint,
            "idempotent_methods": idempotent,
            "user_agent": self.ctx.option("user_agent", format!("{}-node", api.project.slug))?,
            "package_name": self.package_name(),
            "shared_types": shared,
            "verify_exports": verify_exports,
            "verify_client": verify_client,
            "clients": api.clients.iter().map(|c| json!({
                "class": self.client_class(c),
                "option": camel(&c.key_option),
                "resources": c.resources.iter().map(|r| camel(&r.accessor)).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "resources": api.resources.iter().filter(|r| r.variant.is_none()).map(|r| json!({
                "accessor": camel(&r.accessor),
                "methods": r.methods.iter().map(|m| camel(&m.name)).collect::<Vec<_>>(),
                "children": r.children.iter().map(|c| camel(&c.accessor)).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "target": self.ctx.target,
        }))
    }

    fn package_name(&self) -> String {
        self.ctx.target.package.clone().unwrap_or_else(|| format!("@{}/sdk", self.api.project.slug))
    }

    // ------------------------------------------------------------ schemas.ts

    fn module_schemas(&self, module: &str) -> String {
        let def = self.api.modules.iter().find(|m| m.name == module).expect("module");
        let mut imports = Imports::default();
        let body = SchemaWriter::new(self, module).write(&def.enums, &def.models, &mut imports);
        let mut out = format!("{}\nimport {{ z }} from \"zod\";\n", self.header);
        out.push_str(&render_import(&imports.core, &imports.core_types, "../../core/schemas"));
        out.push_str(&imports.render_module_imports(module, false));
        out.push('\n');
        out.push_str(&body);
        out
    }

    // ------------------------------------------------------------ resource.ts

    fn module_resources_file(&self, module: &str, resources: &[&Resource]) -> String {
        let mut imports = Imports::default();
        let mut body = String::new();
        let mut needs_http = false;
        let mut core_types = BTreeSet::new();
        let mut http_types = BTreeSet::new();
        let mut child_imports: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for resource in resources {
            if !body.is_empty() {
                body.push('\n');
            }
            if let Some(doc) = &resource.module_doc {
                body.push_str(&doc_comment(doc, ""));
            }
            body.push_str(&format!("export class {} extends Resource {{\n", self.class(resource)));
            if !resource.children.is_empty() {
                needs_http = true;
                for child in &resource.children {
                    if let Some(doc) = &child.doc {
                        body.push_str(&doc_comment(doc, "  "));
                    }
                    body.push_str(&format!("  readonly {}: {};\n", camel(&child.accessor), self.class(child)));
                    if child.module != module {
                        child_imports.entry(child.module.clone()).or_default().insert(self.class(child));
                    }
                }
                body.push_str("\n  constructor(http: HttpClient) {\n    super(http);\n");
                for child in &resource.children {
                    body.push_str(&format!("    this.{} = new {}(http);\n", camel(&child.accessor), self.class(child)));
                }
                body.push_str("  }\n");
                if !resource.methods.is_empty() {
                    body.push('\n');
                }
            }
            for (i, method) in resource.methods.iter().enumerate() {
                if i > 0 {
                    body.push('\n');
                }
                body.push_str(&self.method(resource, method, module, &mut imports, &mut core_types, &mut http_types));
            }
            body.push_str("}\n");
        }

        let mut out = format!("{}\n", self.header);
        if imports.zod {
            out.push_str("import { z } from \"zod\";\n");
        }
        if needs_http {
            http_types.insert("HttpClient".to_owned());
        }
        out.push_str(&render_import(&BTreeSet::new(), &http_types, "../../core/http"));
        out.push_str("import { Resource } from \"../../core/resource\";\n");
        core_types.extend(imports.core_types.iter().cloned());
        out.push_str(&render_import(&imports.core, &core_types, "../../core/schemas"));
        for (other, classes) in &child_imports {
            out.push_str(&format!(
                "import {{ {} }} from \"../{other}/resource\";\n",
                classes.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        out.push_str(&imports.render_module_imports(module, true));
        out.push('\n');
        out.push_str(&body);
        out
    }

    fn method(
        &self,
        resource: &Resource,
        method: &Method,
        module: &str,
        imports: &mut Imports,
        core_types: &mut BTreeSet<String>,
        http_types: &mut BTreeSet<String>,
    ) -> String {
        let mut out = String::new();
        let mut doc = method.doc.clone().unwrap_or_default();
        if let Some(message) = &method.deprecated {
            if !doc.is_empty() {
                doc.push_str("\n\n");
            }
            doc.push_str(&format!("@deprecated {message}"));
        }
        if !doc.is_empty() {
            out.push_str(&doc_comment(&doc, "  "));
        }
        let mutation = matches!(method.http_method.as_str(), "POST" | "PUT" | "PATCH");
        let options_type = if mutation { "MutationOptions" } else { "RequestOptions" };
        core_types.insert(options_type.to_owned());

        let mut args: Vec<String> =
            method.path_params.iter().map(|p| format!("{}: string", arg_name(&p.name))).collect();
        if let Some(params) = &method.params {
            if let Some(body_type) = &method.body_type {
                // A body that is not an object (a union, an array) comes first; the query params follow it.
                let writer = SchemaWriter::new(self, module);
                args.push(format!("data: {}", writer.ts_type(body_type, imports)));
            }
            imports.use_name(self.api, params, module, true);
            imports.use_name(self.api, &format!("{params}Schema"), module, false);
            let default = if method.params_required { "" } else { " = {}" };
            args.push(format!("params: {params}{default}"));
        } else if let Some(body_type) = &method.body_type {
            let writer = SchemaWriter::new(self, module);
            args.push(format!("params: {}", writer.ts_type(body_type, imports)));
        }
        args.push(format!("options: {options_type} = {{}}"));

        let writer = SchemaWriter::new(self, module);
        let (return_type, call) = match &method.response {
            Response::Void => ("APIPromise<void>".to_owned(), None),
            Response::Raw => {
                imports.zod = true;
                ("APIPromise<unknown>".to_owned(), Some(("data", "z.unknown()".to_owned())))
            }
            Response::Data(ty) => {
                let schema = writer.zod(ty, Role::Output, imports);
                (format!("APIPromise<{}>", writer.ts_type(ty, imports)), Some(("data", schema)))
            }
            Response::Page(ty) => {
                let schema = writer.zod(ty, Role::Output, imports);
                (format!("PagePromise<{}>", writer.ts_type(ty, imports)), Some(("page", schema)))
            }
        };
        if matches!(method.response, Response::Page(_)) {
            http_types.insert("PagePromise".to_owned());
        } else {
            http_types.insert("APIPromise".to_owned());
        }
        if let Some((_, schema)) = &call
            && schema.contains("z.")
        {
            imports.zod = true;
        }
        let name = camel(&method.name);
        let signature = format!("  {name}({}): {return_type} {{\n", args.join(", "));
        if signature.len() > 121 {
            out.push_str(&format!("  {name}(\n"));
            for arg in &args {
                out.push_str(&format!("    {arg},\n"));
            }
            out.push_str(&format!("  ): {return_type} {{\n"));
        } else {
            out.push_str(&signature);
        }

        let path_expr = if method.path_params.is_empty() {
            serde_json::to_string(&method.path).expect("string")
        } else {
            let mut path = method.path.clone();
            for p in &method.path_params {
                let arg = arg_name(&p.name);
                path = path.replace(&format!("{{{}}}", p.wire), &format!("${{this.id({arg}, \"{arg}\")}}"));
            }
            format!("`{path}`")
        };
        out.push_str(&format!("    const path = {path_expr};\n"));

        let mut request = vec![format!("method: \"{}\"", method.http_method), "path".to_owned()];
        let mut has_body = false;
        if let Some(params) = &method.params {
            let label = format!("\"{}.{name} params\"", Self::label(resource));
            let input = format!("this.input({params}Schema, params, {label})");
            let with_query = !method.query_fields.is_empty();
            let with_body = !method.body_fields.is_empty();
            match (with_query, with_body) {
                (true, false) => {
                    out.push_str(&format!("    const query = {input};\n"));
                    request.push("query".into());
                }
                (false, true) => {
                    out.push_str(&format!("    const body = {input};\n"));
                    request.push(self.body_entry(method));
                    has_body = true;
                }
                (true, true) => {
                    let mut picks = Vec::new();
                    let mut entries = Vec::new();
                    for (i, field) in method.query_fields.iter().enumerate() {
                        if is_ident(field) {
                            picks.push(field.clone());
                            entries.push(field.clone());
                        } else {
                            let key = serde_json::to_string(field).expect("string");
                            picks.push(format!("{key}: q{i}"));
                            entries.push(format!("{key}: q{i}"));
                        }
                    }
                    out.push_str(&format!("    const {{ {}, ...body }} = {input};\n", picks.join(", ")));
                    request.push(format!("query: {{ {} }}", entries.join(", ")));
                    request.push(self.body_entry(method));
                    has_body = true;
                }
                (false, false) => {}
            }
        }
        if let Some(body_type) = &method.body_type {
            let label = format!("\"{}.{name} params\"", Self::label(resource));
            let schema = writer.zod(body_type, Role::Input, imports);
            imports.zod |= schema.contains("z.");
            let source = if method.params.is_some() { "data" } else { "params" };
            out.push_str(&format!("    const body = this.input({schema}, {source}, {label});\n"));
            request.push(self.body_entry(method));
            has_body = true;
        }
        if method.empty_body && !has_body {
            request.push("body: {}".into());
        }
        if method.idempotent {
            request.push("idempotent: true".into());
        }
        if !method.retry {
            request.push("retry: false".into());
        }
        if let Some(timeout_ms) = method.timeout_ms {
            request.push(format!("defaultTimeoutMs: {}", ts_number(timeout_ms)));
        }
        request.push("...options".into());
        let request = format!("{{ {} }}", request.join(", "));
        match call {
            None => out.push_str(&format!("    return this.http.data({request});\n")),
            Some((kind, schema)) => {
                let line = format!("    return this.http.{kind}({request}, {schema});\n");
                if line.len() > 121 {
                    out.push_str(&format!("    return this.http.{kind}(\n      {request},\n      {schema},\n    );\n"));
                } else {
                    out.push_str(&line);
                }
            }
        }
        out.push_str("  }\n");
        out
    }

    fn body_entry(&self, method: &Method) -> String {
        match &method.body_wrapper {
            Some(wrapper) if is_ident(wrapper) => format!("body: {{ {wrapper}: body }}"),
            Some(wrapper) => format!("body: {{ {}: body }}", serde_json::to_string(wrapper).expect("string")),
            None => "body".into(),
        }
    }

    // ------------------------------------------------------------ clients and index

    fn client_file(&self, client: &Client) -> String {
        let class = self.client_class(client);
        let mut out = format!("{}\n", self.header);
        let key_kind = client.key.as_ref().map(|k| shouty(k));
        let config_imports = if client.server_only {
            "API_KEY_ENV, assertServerEnvironment, createHttpClient, readEnv, type BaseClientOptions"
        } else {
            "createHttpClient, type BaseClientOptions"
        };
        out.push_str(&format!("import {{ {config_imports} }} from \"./core/config\";\n"));
        if key_kind.is_some() {
            out.push_str("import { KeyKind } from \"./core/key\";\n");
        }
        let mut by_module: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut members = Vec::new();
        for entry in &client.resources {
            let resource = self.api.resource(&entry.resource).expect("resource");
            by_module.entry(resource.module.clone()).or_default().insert(self.class(resource));
            members.push((entry, resource));
        }
        for (module, classes) in &by_module {
            out.push_str(&format!(
                "import {{ {} }} from \"./modules/{module}\";\n",
                classes.iter().cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        out.push('\n');
        out.push_str(&format!("export type {class}Options = BaseClientOptions & {{\n"));
        let key_doc = client.key_doc.as_deref().unwrap_or("API key.");
        if client.server_only {
            let env = &self.api.project.api_key_env;
            out.push_str(&doc_comment(&format!("{key_doc} Default: the `{env}` environment variable."), "  "));
            out.push_str(&format!("  {}?: string;\n", camel(&client.key_option)));
        } else {
            out.push_str(&doc_comment(key_doc, "  "));
            out.push_str(&format!("  {}: string;\n", camel(&client.key_option)));
        }
        if client.server_only {
            out.push_str(
                "  /** The client holds a secret key and refuses to start in a browser unless you opt in. */\n",
            );
            out.push_str("  dangerouslyAllowBrowser?: boolean;\n");
        }
        out.push_str("};\n\n");
        if let Some(doc) = &client.doc {
            out.push_str(&doc_comment(doc, ""));
        }
        out.push_str(&format!("export class {class} {{\n"));
        let mut group: Option<&String> = None;
        for (entry, resource) in &members {
            if entry.group.as_ref() != group {
                group = entry.group.as_ref();
                if let Some(g) = group {
                    out.push_str(&format!("  // {g}\n"));
                }
            }
            if let Some(doc) = &resource.doc {
                out.push_str(&doc_comment(doc, "  "));
            }
            out.push_str(&format!("  readonly {}: {};\n", camel(&entry.accessor), self.class(resource)));
        }
        let option = camel(&client.key_option);
        let kind = key_kind.map(|k| format!("KeyKind.{k}")).unwrap_or_else(|| "undefined".into());
        if client.server_only {
            out.push_str(&format!("\n  constructor(options: {class}Options = {{}}) {{\n"));
            out.push_str(&format!("    assertServerEnvironment(options.dangerouslyAllowBrowser, \"{class}\");\n"));
            out.push_str(&format!("    const key = options.{option} ?? readEnv(API_KEY_ENV);\n"));
            out.push_str(&format!(
                "    const http = createHttpClient(key, {kind}, options, \"{class}\", \"{option}\");\n"
            ));
        } else {
            out.push_str(&format!("\n  constructor(options: {class}Options) {{\n"));
            out.push_str(&format!(
                "    const http = createHttpClient(options.{option}, {kind}, options, \"{class}\", \"{option}\");\n"
            ));
        }
        for (entry, resource) in &members {
            out.push_str(&format!("    this.{} = new {}(http);\n", camel(&entry.accessor), self.class(resource)));
        }
        out.push_str("  }\n}\n");
        out
    }

    fn index_file(&self) -> String {
        let p = &self.prefix;
        let mut out = format!("{}\n", self.header);
        for client in &self.api.clients {
            let class = self.client_class(client);
            out.push_str(&format!("export {{ {class}, type {class}Options }} from \"./{}\";\n", kebab(&client.name)));
        }
        let version = if self.api.api_version.header.is_some() { "API_VERSION, " } else { "" };
        out.push_str(&format!(
            "export {{ {version}DEFAULT_BASE_URL, SDK_VERSION, type BaseClientOptions }} from \"./core/config\";\n"
        ));
        let mut errors: Vec<String> = [
            "AbortError",
            "ApiError",
            "ConnectionError",
            "Error",
            "OutcomeUnknownError",
            "ResponseError",
            "TimeoutError",
            "ValidationError",
        ]
        .iter()
        .chain(self.api.errors.classes.values().map(String::as_str).collect::<Vec<_>>().iter())
        .map(|e| format!("{p}{e}"))
        .collect();
        errors.sort();
        errors.dedup();
        if !self.api.errors.codes.is_empty() {
            errors.push("ErrorCode".into());
        }
        errors.push("makeApiError".into());
        errors.push("type ApiErrorParams".into());
        errors.push("type ValidationIssue".into());
        out.push_str(&format!(
            "export {{\n{}}} from \"./core/errors\";\n",
            errors.iter().map(|e| format!("  {e},\n")).collect::<String>()
        ));
        out.push_str("export {\n  ErrorKind,\n  classifyError,\n  isErrorKind,\n  isRetryableError,\n  type ErrorClassification,\n} from \"./core/classify\";\n");
        let test = if self.api.auth.test_marker.is_some() { ", isTestKey" } else { "" };
        out.push_str(&format!("export {{ KeyKind, detectKeyKind{test} }} from \"./core/key\";\n"));
        out.push_str("export { APIPromise, PagePromise, newIdempotencyKey, type FetchLike, type RawResponse } from \"./core/http\";\n");
        if self.api.webhooks.enabled {
            out.push_str("export {\n  DEFAULT_WEBHOOK_TOLERANCE_SECONDS,\n  WEBHOOK_SIGNATURE_HEADERS,\n  WebhookSignatureError,\n  constructWebhookEvent,\n  verifyWebhookSignature,\n  type VerifyWebhookParams,\n  type WebhookEvent,\n  type WebhookPayload,\n} from \"./core/webhooks\";\n");
        }
        out.push_str("export * from \"./core/schemas\";\n");
        let mut modules: Vec<&str> =
            self.api.modules.iter().map(|m| m.name.as_str()).filter(|m| *m != SHARED_MODULE).collect();
        modules.sort_unstable();
        for module in modules {
            out.push_str(&format!("export * from \"./modules/{module}\";\n"));
        }
        out
    }

    fn package_json(&self) -> Result<String> {
        let project = &self.api.project;
        let mut pkg: serde_json::Map<String, Value> = self
            .ctx
            .existing("package.json")
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let version = self
            .ctx
            .target
            .version
            .clone()
            .or_else(|| pkg.get("version").and_then(Value::as_str).map(str::to_owned))
            .unwrap_or_else(|| "0.1.0".into());
        let mut author = serde_json::Map::new();
        author.insert("name".into(), json!(project.author_name));
        if let Some(email) = &project.author_email {
            author.insert("email".into(), json!(email));
        }
        if let Some(url) = &project.author_url {
            author.insert("url".into(), json!(url));
        }
        let mut o = serde_json::Map::new();
        o.insert("name".into(), json!(self.package_name()));
        o.insert("version".into(), json!(version));
        o.insert("description".into(), json!(project.description));
        if !project.keywords.is_empty() {
            o.insert("keywords".into(), json!(project.keywords));
        }
        o.insert("license".into(), json!(project.license));
        o.insert("author".into(), Value::Object(author));
        if let Some(repo) = &self.ctx.target.repository {
            o.insert("repository".into(), json!({ "type": "git", "url": format!("git+{repo}.git") }));
            o.insert("bugs".into(), json!({ "url": format!("{repo}/issues") }));
        }
        if let Some(homepage) = &project.homepage {
            o.insert("homepage".into(), json!(homepage));
        }
        o.insert("publishConfig".into(), json!({ "access": "public" }));
        o.insert("files".into(), json!(["dist", "README.md", "LICENSE"]));
        o.insert("main".into(), json!("./dist/index.cjs"));
        o.insert("module".into(), json!("./dist/index.js"));
        o.insert("types".into(), json!("./dist/index.d.ts"));
        o.insert(
            "exports".into(),
            json!({
                ".": {
                    "import": { "types": "./dist/index.d.ts", "default": "./dist/index.js" },
                    "require": { "types": "./dist/index.d.cts", "default": "./dist/index.cjs" }
                },
                "./package.json": "./package.json"
            }),
        );
        o.insert("type".into(), json!("module"));
        o.insert("engines".into(), json!({ "node": self.ctx.option("node_engine", ">=20".to_owned())? }));
        // The user owns scripts and devDependencies: they keep their value, defaults only fill a missing key.
        let scripts = pkg.remove("scripts").unwrap_or_else(|| {
            json!({
                "clean": "rm -rf dist",
                "typecheck": "tsc --noEmit -p tsconfig.json",
                "test": "bun test",
                "test:coverage": "bun test --coverage",
                "build": "bun scripts/build.ts && bun scripts/verify-dist.ts",
                "prepublishOnly": "bun run build"
            })
        });
        o.insert("scripts".into(), scripts);
        let dev = pkg.remove("devDependencies").unwrap_or_else(
            || json!({ "@types/bun": "latest", "dts-bundle-generator": "^10.0.0", "typescript": "^5.9.0" }),
        );
        o.insert("devDependencies".into(), dev);
        o.insert("sideEffects".into(), json!(false));
        let mut deps = pkg.remove("dependencies").and_then(|d| d.as_object().cloned()).unwrap_or_default();
        if !deps.contains_key("zod") {
            deps.insert("zod".into(), json!(self.ctx.option("zod_version", "^4.1.0".to_owned())?));
        }
        o.insert("dependencies".into(), Value::Object(deps));
        for (key, value) in pkg {
            o.entry(key).or_insert(value);
        }
        Ok(format!("{}\n", serde_json::to_string_pretty(&Value::Object(o))?))
    }
}

/// An `import` line; values and types from one module, wrapped past 120 columns.
pub(crate) fn render_import(values: &BTreeSet<String>, types: &BTreeSet<String>, from: &str) -> String {
    if values.is_empty() && types.is_empty() {
        return String::new();
    }
    let (keyword, names): (&str, Vec<String>) = if values.is_empty() {
        ("import type", types.iter().cloned().collect())
    } else {
        let mut all: Vec<(String, String)> = values.iter().map(|v| (v.clone(), v.clone())).collect();
        all.extend(types.iter().filter(|t| !values.contains(*t)).map(|t| (t.clone(), format!("type {t}"))));
        all.sort_by(|a, b| a.0.cmp(&b.0));
        ("import", all.into_iter().map(|(_, n)| n).collect())
    };
    let line = format!("{keyword} {{ {} }} from \"{from}\";\n", names.join(", "));
    if line.len() <= 121 {
        return line;
    }
    let mut out = format!("{keyword} {{\n");
    for name in names {
        out.push_str(&format!("  {name},\n"));
    }
    out.push_str(&format!("}} from \"{from}\";\n"));
    out
}

/// A JSDoc block.
pub(crate) fn doc_comment(text: &str, indent: &str) -> String {
    let text = text.trim().replace("*/", "*\\/");
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() == 1 && lines[0].len() + indent.len() + 7 <= 120 {
        return format!("{indent}/** {} */\n", lines[0]);
    }
    let mut out = format!("{indent}/**\n");
    for line in lines {
        if line.trim().is_empty() {
            out.push_str(&format!("{indent} *\n"));
        } else {
            out.push_str(&format!("{indent} * {line}\n"));
        }
    }
    out.push_str(&format!("{indent} */\n"));
    out
}

/// Argument name of a path parameter; avoids the local names the method body uses.
fn arg_name(name: &str) -> String {
    let arg = camel(name);
    if matches!(arg.as_str(), "path" | "query" | "body" | "params" | "options" | "input") {
        format!("{arg}Value")
    } else {
        arg
    }
}

pub(crate) fn is_ident(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn collapse_blank_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = 0;
    for line in text.split_inclusive('\n') {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(line);
    }
    out
}

fn ts_number(n: u64) -> String {
    let s = n.to_string();
    if n < 10_000 {
        return s;
    }
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('_');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        assert_eq!(ts_number(30_000), "30_000");
        assert_eq!(ts_number(500), "500");
        assert!(is_ident("account_id"));
        assert!(!is_ident("content-type"));
        assert_eq!(doc_comment("Hello.", "  "), "  /** Hello. */\n");
        assert_eq!(collapse_blank_lines("a\n\n\n\nb\n"), "a\n\nb\n");
    }
}
