//! Builds the [`Api`] IR from an OpenAPI document and a configuration.

use std::collections::{HashMap, HashSet};

use anyhow::{Result, bail};
use indexmap::IndexMap;
use serde_json::Value;

use crate::config::{Config, MethodDef, ResourceDef, ResponseMode};
use crate::ir::*;
use crate::naming::{camel, pascal, plural, sanitize, singular, snake};
use crate::spec::{Operation, Spec};

/// Name of the module that holds shared types.
pub const SHARED_MODULE: &str = "shared";

/// Builds the IR. Fails on configuration errors (unknown operations, duplicate names); softer problems become
/// [`Api::warnings`].
pub fn build(spec: &Spec, config: &Config) -> Result<Api> {
    let mut builder = Builder::new(spec, config);
    builder.run()
}

struct PlannedResource {
    key: String,
    id: String,
    accessor: String,
    class_name: String,
    singular: String,
    module: String,
    doc: Option<String>,
    module_doc: Option<String>,
    methods: Vec<(String, MethodDef, Operation)>,
    children: Vec<PlannedResource>,
    variant: Option<String>,
}

struct Builder<'a> {
    spec: &'a Spec,
    config: &'a Config,
    ops: Vec<Operation>,
    models: IndexMap<String, Model>,
    enums: IndexMap<String, EnumDef>,
    model_by_hash: HashMap<String, String>,
    enum_by_values: HashMap<String, String>,
    ref_cache: HashMap<(String, Role), TypeRef>,
    module_order: Vec<String>,
    current_module: String,
    warnings: Vec<String>,
}

impl<'a> Builder<'a> {
    fn new(spec: &'a Spec, config: &'a Config) -> Self {
        Self {
            spec,
            config,
            ops: Vec::new(),
            models: IndexMap::new(),
            enums: IndexMap::new(),
            model_by_hash: HashMap::new(),
            enum_by_values: HashMap::new(),
            ref_cache: HashMap::new(),
            module_order: Vec::new(),
            current_module: SHARED_MODULE.into(),
            warnings: Vec::new(),
        }
    }

    fn run(&mut self) -> Result<Api> {
        let t = &self.config.transform;
        self.ops = self
            .spec
            .operations(t.trim_trailing_slash)
            .into_iter()
            .filter(|op| {
                let tags = op.tags();
                (t.include_tags.is_empty() || tags.iter().any(|tag| t.include_tags.contains(tag)))
                    && !tags.iter().any(|tag| t.exclude_tags.contains(tag))
                    && (t.include_paths.is_empty() || t.include_paths.iter().any(|p| op.path.starts_with(p.as_str())))
                    && !t.exclude_paths.iter().any(|p| op.path.starts_with(p.as_str()))
                    && !t
                        .exclude_operations
                        .iter()
                        .any(|x| *x == op.id || normalize_signature(x, t.trim_trailing_slash) == op.signature())
            })
            .collect();

        let mut used = HashSet::new();
        let mut planned = Vec::new();
        for (key, def) in &self.config.resources {
            planned.push(self.plan_configured(key, def, None, None, &mut used)?);
            for (variant, vdef) in &def.variants {
                planned.push(self.plan_configured(key, vdef, None, Some(variant), &mut used)?);
            }
        }
        let unmapped: Vec<Operation> = self.ops.iter().filter(|op| !used.contains(&op.id)).cloned().collect();
        if self.config.resources.is_empty() || self.config.transform.include_unmapped {
            let taken: HashSet<String> = planned.iter().map(|p| p.key.clone()).collect();
            for auto in self.plan_auto(&unmapped) {
                if taken.contains(&auto.key) {
                    for (name, _, op) in &auto.methods {
                        self.warnings.push(format!(
                            "{} ({}) not added: resource `{}` is configured (map it as `{name}`)",
                            op.id,
                            op.signature(),
                            auto.key
                        ));
                    }
                } else {
                    planned.push(auto);
                }
            }
        } else {
            for op in &unmapped {
                self.warnings.push(format!("operation {} ({}) is not mapped to a resource", op.id, op.signature()));
            }
        }

        let mut resources = Vec::new();
        for plan in &planned {
            resources.push(self.convert_resource(plan, &[])?);
        }

        let clients = self.build_clients(&resources)?;

        // Shared models and enums move to the shared module.
        for name in &self.config.models.shared {
            if let Some(model) = self.models.get_mut(name) {
                model.module = SHARED_MODULE.into();
            } else if let Some(def) = self.enums.get_mut(name) {
                def.module = SHARED_MODULE.into();
            } else {
                self.warnings.push(format!("models.shared names {name}, which no operation uses"));
            }
        }

        let mut module_names = vec![SHARED_MODULE.to_owned()];
        for name in &self.module_order {
            if !module_names.contains(name) {
                module_names.push(name.clone());
            }
        }
        let modules = module_names
            .into_iter()
            .map(|name| Module {
                models: self.models.values().filter(|m| m.module == name).map(|m| m.name.clone()).collect(),
                enums: self.enums.values().filter(|e| e.module == name).map(|e| e.name.clone()).collect(),
                name,
            })
            .collect();

        let p = &self.config.project;
        let slug = if p.slug.is_empty() { snake(&p.name).replace('_', "") } else { p.slug.clone() };
        let prefix = if p.prefix.is_empty() { pascal(&p.name) } else { p.prefix.clone() };
        let base_url = p
            .base_url
            .clone()
            .or_else(|| self.spec.first_server().map(str::to_owned))
            .unwrap_or_else(|| "http://localhost".into());
        let project = ProjectInfo {
            name: p.name.clone(),
            prefix,
            api_key_env: p.api_key_env.clone().unwrap_or_else(|| format!("{}_API_KEY", slug.to_ascii_uppercase())),
            slug,
            description: if p.description.is_empty() {
                format!("Official SDK for the {} API.", p.name)
            } else {
                p.description.clone()
            },
            base_url,
            homepage: p.homepage.clone(),
            docs_url: p.docs_url.clone(),
            license: p.license.clone(),
            author_name: p.author.name.clone(),
            author_email: p.author.email.clone(),
            author_url: p.author.url.clone(),
            keywords: p.keywords.clone(),
            api_version: self.spec.doc.pointer("/info/version").and_then(Value::as_str).unwrap_or("1.0.0").to_owned(),
        };

        let envelope = &self.config.transform.envelope;
        Ok(Api {
            ir_version: IR_VERSION,
            project,
            auth: self.config.auth.clone(),
            http: self.config.http.clone(),
            api_version: self.config.api_version.clone(),
            idempotency: self.config.idempotency.clone(),
            errors: self.config.errors.clone(),
            webhooks: self.config.webhooks.clone(),
            data_field: envelope.data_field.clone(),
            page_items: envelope.page.items.clone(),
            page_fields: envelope.page.markers.clone(),
            page_params: envelope.page.params.clone(),
            clients,
            resources,
            modules,
            models: std::mem::take(&mut self.models),
            enums: std::mem::take(&mut self.enums),
            warnings: std::mem::take(&mut self.warnings),
        })
    }

    // ---------------------------------------------------------------- planning

    fn find_op(&self, reference: &str) -> Option<Operation> {
        let signature = normalize_signature(reference, self.config.transform.trim_trailing_slash);
        self.ops.iter().find(|op| op.id == reference || op.signature() == signature).cloned()
    }

    fn plan_configured(
        &self,
        key: &str,
        def: &ResourceDef,
        parent: Option<&PlannedResource>,
        variant: Option<&String>,
        used: &mut HashSet<String>,
    ) -> Result<PlannedResource> {
        let irregular = &self.config.naming.singular;
        let own_singular = def.singular.clone().unwrap_or_else(|| pascal(&singular(key, irregular)));
        let singular_name = match (parent, &def.singular) {
            (Some(parent), None) if !own_singular.starts_with(&parent.singular) => {
                format!("{}{}", parent.singular, own_singular)
            }
            _ => own_singular,
        };
        let id = match parent {
            Some(parent) => format!("{}.{}", parent.id, snake(key)),
            None => match variant {
                Some(v) => format!("{}@{}", snake(key), v),
                None => snake(key),
            },
        };
        let module =
            def.module.clone().unwrap_or_else(|| parent.map(|p| p.module.clone()).unwrap_or_else(|| kebab_key(key)));
        let base_class = def.class_name.clone().unwrap_or_else(|| match parent {
            Some(_) => plural(&singular_name),
            None => pascal(key),
        });
        let class_name = match variant {
            Some(v) if def.class_name.is_none() => format!("{}{}", pascal(v), base_class),
            _ => base_class,
        };
        let mut plan = PlannedResource {
            key: key.to_owned(),
            id,
            accessor: snake(key),
            class_name,
            singular: singular_name,
            module,
            doc: def.doc.clone(),
            module_doc: def.module_doc.clone(),
            methods: Vec::new(),
            children: Vec::new(),
            variant: variant.cloned(),
        };
        for (name, method) in &def.methods {
            let Some(op) = self.find_op(&method.operation) else {
                bail!(
                    "resource `{}` method `{name}`: operation {:?} is not in the document (or was filtered out)",
                    plan.id,
                    method.operation
                );
            };
            used.insert(op.id.clone());
            plan.methods.push((snake(name), method.clone(), op));
        }
        for (child_key, child) in &def.resources {
            let child_plan = self.plan_configured(child_key, child, Some(&plan), None, used)?;
            plan.children.push(child_plan);
        }
        Ok(plan)
    }

    /// `x-<prefix>-<name>` of an operation, falling back to `x-sdkgen-<name>`.
    fn extension<'o>(&self, op: &'o Operation, name: &str) -> Option<&'o Value> {
        let prefix = &self.config.extensions.prefix;
        op.op.get(format!("{prefix}{name}")).or_else(|| op.op.get(format!("x-sdkgen-{name}")))
    }

    fn path_prefix(&self) -> String {
        if let Some(prefix) = &self.config.transform.path_prefix {
            return prefix.trim_end_matches('/').to_owned();
        }
        // The most common first segment that looks like a version (`v1`, `v2`).
        let mut counts: IndexMap<&str, usize> = IndexMap::new();
        for op in &self.ops {
            if let Some(first) = op.path.split('/').nth(1)
                && first.len() >= 2
                && first.starts_with('v')
                && first[1..].chars().all(|c| c.is_ascii_digit())
            {
                *counts.entry(first).or_default() += 1;
            }
        }
        counts.into_iter().max_by_key(|(_, n)| *n).map(|(first, _)| format!("/{first}")).unwrap_or_default()
    }

    fn plan_auto(&self, ops: &[Operation]) -> Vec<PlannedResource> {
        let prefix = self.path_prefix();
        let segments = |op: &Operation| -> Vec<String> {
            op.path
                .strip_prefix(prefix.as_str())
                .unwrap_or(&op.path)
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        };
        let is_param = |s: &str| s.starts_with('{');
        // Literal chains followed by a parameter somewhere: those literals are collections.
        let mut collections = HashSet::new();
        for op in ops {
            let segs = segments(op);
            for i in 0..segs.len().saturating_sub(1) {
                if !is_param(&segs[i]) && is_param(&segs[i + 1]) {
                    collections.insert(chain_key(&segs[..=i]));
                }
            }
        }

        let n = &self.config.naming;
        let mut roots: Vec<PlannedResource> = Vec::new();
        for op in ops {
            let segs = segments(op);
            let Some(first) = segs.first().filter(|s| !is_param(s)) else {
                // A path without a literal first segment cannot be grouped.
                continue;
            };
            let mut chain = vec![first.clone()];
            let mut last_resource_end = 0;
            let mut i = 1;
            while i < segs.len() {
                let seg = &segs[i];
                if !is_param(seg)
                    && i == last_resource_end + 2
                    && is_param(&segs[i - 1])
                    && collections.contains(&chain_key(&segs[..=i]))
                {
                    chain.push(seg.clone());
                    last_resource_end = i;
                }
                i += 1;
            }
            let after: Vec<&String> = segs[last_resource_end + 1..].iter().collect();
            let has_item = after.first().is_some_and(|s| is_param(s));
            let rest: Vec<&String> = after.iter().copied().filter(|s| !is_param(s)).collect();
            let method = op.method.as_str();
            let name = if rest.is_empty() {
                match (method, has_item) {
                    ("get", false) => n.list.clone(),
                    ("post", false) => n.create.clone(),
                    ("get", true) => n.retrieve.clone(),
                    ("patch" | "put", _) => n.update.clone(),
                    ("delete", _) => n.delete.clone(),
                    ("post", true) => n.update.clone(),
                    (other, _) => other.to_owned(),
                }
            } else {
                camel(&rest.iter().map(|s| sanitize(s)).collect::<Vec<_>>().join(" "))
            };

            // Walk/insert the chain.
            let top_key = kebab_key(first);
            let pos = roots.iter().position(|r| r.key == top_key).unwrap_or_else(|| {
                roots.push(self.auto_resource(&top_key, None));
                roots.len() - 1
            });
            let mut node = &mut roots[pos];
            for key in chain.iter().skip(1) {
                let key = kebab_key(key);
                let idx = match node.children.iter().position(|c| c.key == key) {
                    Some(idx) => idx,
                    None => {
                        let child = self.auto_resource(&key, Some(node));
                        node.children.push(child);
                        node.children.len() - 1
                    }
                };
                node = &mut node.children[idx];
            }
            let name = self
                .extension(op, "sdk-name")
                .and_then(Value::as_str)
                .map(|n| n.rsplit('.').next().unwrap_or(n).to_owned())
                .unwrap_or(name);
            let mut method_name = snake(&name);
            if node.methods.iter().any(|(existing, _, _)| *existing == method_name) {
                method_name = format!("{method_name}_{method}");
            }
            node.methods.push((
                method_name,
                MethodDef { operation: op.id.clone(), ..MethodDef::default() },
                op.clone(),
            ));
        }
        roots
    }

    fn auto_resource(&self, key: &str, parent: Option<&PlannedResource>) -> PlannedResource {
        let own = pascal(&singular(key, &self.config.naming.singular));
        let singular_name = match parent {
            Some(p) if !own.starts_with(&p.singular) => format!("{}{}", p.singular, own),
            _ => own,
        };
        PlannedResource {
            key: key.to_owned(),
            id: match parent {
                Some(p) => format!("{}.{}", p.id, snake(key)),
                None => snake(key),
            },
            accessor: snake(key),
            class_name: match parent {
                Some(_) => plural(&singular_name),
                None => pascal(key),
            },
            singular: singular_name,
            module: parent.map(|p| p.module.clone()).unwrap_or_else(|| key.to_owned()),
            doc: None,
            module_doc: None,
            methods: Vec::new(),
            children: Vec::new(),
            variant: None,
        }
    }

    // ---------------------------------------------------------------- resources and methods

    fn convert_resource(&mut self, plan: &PlannedResource, _parents: &[&str]) -> Result<Resource> {
        if !self.module_order.contains(&plan.module) {
            self.module_order.push(plan.module.clone());
        }
        // Name responses in a stable priority so the canonical model gets the resource name.
        let n = &self.config.naming;
        let priority = |name: &str| -> usize {
            if name == snake(&n.retrieve) {
                0
            } else if name == snake(&n.list) {
                1
            } else if name == snake(&n.create) {
                2
            } else if name == snake(&n.update) {
                3
            } else {
                4
            }
        };
        let mut order: Vec<usize> = (0..plan.methods.len()).collect();
        order.sort_by_key(|&i| priority(&plan.methods[i].0));
        let mut converted: Vec<Option<Method>> = vec![None; plan.methods.len()];
        for i in order {
            let (name, def, op) = &plan.methods[i];
            self.current_module = plan.module.clone();
            converted[i] = Some(self.convert_method(plan, name, def, op)?);
        }
        let mut children = Vec::new();
        for child in &plan.children {
            children.push(self.convert_resource(child, &[])?);
        }
        Ok(Resource {
            id: plan.id.clone(),
            accessor: plan.accessor.clone(),
            class_name: plan.class_name.clone(),
            singular: plan.singular.clone(),
            module: plan.module.clone(),
            doc: plan.doc.clone(),
            module_doc: plan.module_doc.clone(),
            methods: converted.into_iter().flatten().collect(),
            children,
            variant: plan.variant.clone(),
        })
    }

    fn convert_method(
        &mut self,
        plan: &PlannedResource,
        name: &str,
        def: &MethodDef,
        op: &Operation,
    ) -> Result<Method> {
        let origin = op.id.clone();
        // Path parameters.
        let mut path_params = Vec::new();
        let segments: Vec<&str> = op.path.split('/').collect();
        for (i, seg) in segments.iter().enumerate() {
            let Some(wire) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
                continue;
            };
            let name = if let Some(renamed) = def.path_params.get(wire) {
                snake(renamed)
            } else if wire == "id" && self.config.naming.qualify_id_params && i > 0 {
                let owner = segments[i - 1];
                format!("{}_id", snake(&singular(owner, &self.config.naming.singular)))
            } else {
                snake(wire)
            };
            path_params.push(PathParam { wire: wire.to_owned(), name });
        }

        // Params model.
        let verb = pascal(name);
        let is_list = name == snake(&self.config.naming.list);
        let resource_word = if is_list { plural(&plan.singular) } else { plan.singular.clone() };
        let params_name = def.params.clone().unwrap_or_else(|| {
            self.config
                .naming
                .params_model
                .replace("{Verb}", &verb)
                .replace("{Resources}", &plural(&plan.singular))
                .replace("{Resource}", &resource_word)
        });
        let mut fields = Vec::new();
        let mut header_idempotent = false;
        let mut body_type: Option<TypeRef> = None;
        for param in &op.parameters {
            let location = param.get("in").and_then(Value::as_str).unwrap_or_default();
            if location != "query" {
                let param_name = param.get("name").and_then(Value::as_str).unwrap_or_default();
                if location == "header" && param_name.eq_ignore_ascii_case(&self.config.http.idempotency_header) {
                    // The operation documents the idempotency header: the runtime sends it.
                    header_idempotent = true;
                } else if location == "header"
                    && self.config.api_version.header.as_deref().is_some_and(|h| param_name.eq_ignore_ascii_case(h))
                {
                    // The API version header: the runtime sends it on every request.
                } else if location != "path" {
                    self.warnings.push(format!(
                        "{}: {location} parameter {:?} is not supported and was skipped",
                        op.id,
                        param.get("name")
                    ));
                }
                continue;
            }
            let Some(field_name) = param.get("name").and_then(Value::as_str) else {
                continue;
            };
            let schema = query_param_schema(param.get("schema"));
            let mut field = self.field(
                &params_name,
                field_name,
                &schema,
                param.get("required").and_then(Value::as_bool).unwrap_or(false),
                Role::Input,
                &format!("{origin}.query.{field_name}"),
            );
            if field.doc.is_none() {
                field.doc = param.get("description").and_then(Value::as_str).map(str::to_owned);
            }
            field.location = Some(Location::Query);
            fields.push(field);
        }
        if let Some(body) = request_schema(self.spec, &op.op) {
            let body = self.spec.resolve(&body).clone();
            let properties = body.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
            let is_union = body.get("anyOf").or_else(|| body.get("oneOf")).is_some();
            if properties.is_empty()
                && (is_union || body.get("type").and_then(Value::as_str).is_some_and(|t| t != "object"))
            {
                let names = vec![params_name.clone()];
                let (ty, _) = self.convert(&body, &names, Role::Input, &format!("{origin}.request"), false);
                body_type = Some(ty);
            } else {
                let required = string_list(body.get("required"));
                for (field_name, schema) in properties {
                    if fields.iter().any(|f: &Field| f.name == field_name) {
                        self.warnings.push(format!(
                            "{}: `{field_name}` is both a query and a body field; the query one is kept",
                            op.id
                        ));
                        continue;
                    }
                    let mut field = self.field(
                        &params_name,
                        &field_name,
                        &schema,
                        required.contains(&field_name),
                        Role::Input,
                        &format!("{origin}.request.{field_name}"),
                    );
                    field.location = Some(Location::Body);
                    fields.push(field);
                }
            }
        }
        fields.retain(|f| !def.omit_fields.contains(&f.name));
        let params = if fields.is_empty() {
            None
        } else {
            let params_required = fields.iter().any(|f| f.required);
            let query_fields = fields
                .iter()
                .filter(|f| f.location == Some(Location::Query))
                .map(|f| f.name.clone())
                .collect::<Vec<_>>();
            let body_fields = fields
                .iter()
                .filter(|f| f.location == Some(Location::Body))
                .map(|f| f.name.clone())
                .collect::<Vec<_>>();
            // The same params (a client variant of a method) reuse one model.
            let shape = serde_json::to_string(&fields).unwrap_or_default();
            let reuse = self
                .models
                .get(&params_name)
                .is_some_and(|m| m.is_params && serde_json::to_string(&m.fields).unwrap_or_default() == shape);
            let mut unique = params_name.clone();
            let mut n = 2;
            while !reuse && (self.models.contains_key(&unique) || self.enums.contains_key(&unique)) {
                unique = format!("{params_name}{n}");
                n += 1;
            }
            if unique != params_name {
                self.warnings.push(format!(
                    "{}: params name {params_name} is taken; using {unique} (set `params:` to choose)",
                    op.id
                ));
            }
            let doc = self.config.models.docs.get(&unique).cloned();
            if !reuse {
                self.models.insert(
                    unique.clone(),
                    Model {
                        name: unique.clone(),
                        module: self.current_module.clone(),
                        doc,
                        role: Role::Input,
                        is_params: true,
                        fields,
                        open: false,
                        origin: format!("{origin}.params"),
                    },
                );
            }
            Some((unique, params_required, query_fields, body_fields))
        };

        // Response.
        let response = self.response(plan, name, def, op)?;
        let doc = def.doc.clone().or_else(|| op.description()).or_else(|| op.summary());
        let deprecated = def.deprecated.clone().or_else(|| {
            op.op.get("deprecated").and_then(Value::as_bool).filter(|d| *d).map(|_| "Deprecated by the API.".to_owned())
        });
        let (params, params_required, query_fields, body_fields) = match params {
            Some((name, required, query, body)) => (Some(name), required, query, body),
            None => (None, false, Vec::new(), Vec::new()),
        };
        let http_method = op.method.to_ascii_uppercase();
        let ext_idempotent = self.extension(op, "idempotent").and_then(Value::as_bool).unwrap_or(false);
        let auto = self.config.idempotency.auto
            && self.config.idempotency.methods.iter().any(|m| m.eq_ignore_ascii_case(&http_method));
        let idempotent = def.idempotent || ext_idempotent || header_idempotent || auto;
        let safe = matches!(http_method.as_str(), "GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE");
        let retry =
            def.retry.or_else(|| self.extension(op, "retry").and_then(Value::as_bool)).unwrap_or(safe || idempotent);
        let timeout_ms = def.timeout_ms.or_else(|| self.extension(op, "timeout-ms").and_then(Value::as_u64));
        Ok(Method {
            name: name.to_owned(),
            doc,
            operation_id: op.id.clone(),
            http_method,
            path: op.path.clone(),
            path_params,
            params,
            params_required,
            query_fields,
            body_fields,
            body_wrapper: def.body_wrapper.clone(),
            body_type,
            empty_body: def.empty_body,
            response,
            idempotent,
            retry,
            timeout_ms,
            deprecated,
        })
    }

    fn response(&mut self, plan: &PlannedResource, name: &str, def: &MethodDef, op: &Operation) -> Result<Response> {
        let origin = format!("{}.response", op.id);
        if def.response == ResponseMode::Raw {
            return Ok(Response::Raw);
        }
        if def.response == ResponseMode::Void {
            return Ok(Response::Void);
        }
        let Some(schema) = response_schema(self.spec, &op.op) else {
            return Ok(Response::Void);
        };
        let schema = self.spec.resolve(&schema).clone();
        let envelope = &self.config.transform.envelope;
        let props = schema.get("properties").and_then(Value::as_object);
        let items_field = &envelope.page.items;
        let looks_like_page = props.is_some_and(|p| {
            p.get(items_field).map(|v| self.spec.resolve(v)).and_then(|v| v.get("type")).and_then(Value::as_str)
                == Some("array")
                && envelope.page.markers.iter().all(|m| p.contains_key(m))
        });
        let n = &self.config.naming;
        let mut candidates: Vec<String> = Vec::new();
        if let Some(returns) = &def.returns {
            candidates.push(returns.clone());
        }
        let is_crud = [&n.retrieve, &n.create, &n.update, &n.delete, &n.list].iter().any(|v| snake(v) == name);
        candidates.push(plan.singular.clone());
        candidates.push(format!("{}{}Result", plan.singular, pascal(name)));
        let _ = is_crud;
        let forced = def.returns.is_some();

        let ext_page = self
            .extension(op, "paginated")
            .is_some_and(|v| v.as_str().is_some_and(|s| s != "none") || v.as_bool() == Some(true));
        if (def.response == ResponseMode::Auto && (looks_like_page || ext_page)) || def.response == ResponseMode::Page {
            let item = props
                .and_then(|p| p.get(items_field))
                .map(|v| self.spec.resolve(v).clone())
                .and_then(|v| v.get("items").cloned())
                .unwrap_or(Value::Object(Default::default()));
            let (ty, _) = self.convert(&item, &candidates, Role::Output, &format!("{origin}.{items_field}[]"), forced);
            return Ok(Response::Page(ty));
        }

        let payload = match &envelope.data_field {
            Some(field) => match props.and_then(|p| p.get(field)) {
                Some(payload) => payload.clone(),
                None => return Ok(Response::Void),
            },
            None => schema.clone(),
        };
        let resolved = self.spec.resolve(&payload).clone();
        let is_array = resolved.get("type").and_then(Value::as_str) == Some("array");
        if is_array {
            let item = resolved.get("items").cloned().unwrap_or(Value::Object(Default::default()));
            let (item_ty, _) = self.convert(&item, &candidates, Role::Output, &format!("{origin}.data[]"), forced);
            return Ok(Response::Data(TypeRef::Array { items: Box::new(item_ty) }));
        }
        let (ty, _) = self.convert(&payload, &candidates, Role::Output, &format!("{origin}.data"), forced);
        Ok(Response::Data(ty))
    }

    fn build_clients(&mut self, resources: &[Resource]) -> Result<Vec<Client>> {
        let defs = if self.config.clients.is_empty() {
            vec![crate::config::ClientDef { name: "Client".into(), ..Default::default() }]
        } else {
            self.config.clients.clone()
        };
        let mut clients = Vec::new();
        for def in defs {
            if let Some(key) = &def.key
                && !self.config.auth.keys.contains_key(key)
            {
                bail!("client {} uses key kind `{key}`, which `auth.keys` does not define", def.name);
            }
            let mut entries = Vec::new();
            let mut group_of: HashMap<String, String> = HashMap::new();
            for (group, names) in &def.groups {
                for name in names {
                    group_of.insert(name.clone(), group.clone());
                }
            }
            let names: Vec<String> = if def.resources.is_empty() && def.groups.is_empty() {
                resources.iter().filter(|r| r.variant.is_none()).map(|r| r.id.clone()).collect()
            } else if def.resources.is_empty() {
                def.groups.values().flatten().cloned().collect()
            } else {
                def.resources.clone()
            };
            for name in names {
                let id = match name.split_once('@') {
                    Some((base, variant)) => format!("{}@{variant}", snake(base)),
                    None => snake(&name),
                };
                let Some(resource) = resources.iter().find(|r| r.id == id) else {
                    bail!("client {} lists resource `{name}`, which is not defined", def.name);
                };
                entries.push(ClientResource {
                    accessor: resource.accessor.clone(),
                    resource: resource.id.clone(),
                    group: group_of.get(&name).cloned(),
                });
            }
            clients.push(Client {
                name: def.name.clone(),
                doc: def.doc.clone(),
                key: def.key.clone(),
                key_option: snake(def.key_option.as_deref().unwrap_or("api_key")),
                key_doc: def.key_doc.clone(),
                server_only: def.server_only,
                resources: entries,
            });
        }
        Ok(clients)
    }

    // ---------------------------------------------------------------- schemas

    fn field(&mut self, parent: &str, name: &str, schema: &Value, required: bool, role: Role, origin: &str) -> Field {
        let resolved = self.spec.resolve(schema).clone();
        let has_default = resolved.get("default").is_some();
        let required = required && !(role == Role::Input && self.config.transform.defaults_are_optional && has_default);
        let field_name = sanitize(name);
        let hint = format!("{parent}{}", pascal(&field_name));
        let mut candidates = vec![hint];
        if let Some(r) = Spec::ref_name(schema) {
            candidates.insert(0, pascal(r));
        }
        // A field type rule (`*_at: Instant`) names one value: an array named like it (`warn_at: [...]`) keeps its shape.
        let array = resolved.get("type").and_then(Value::as_str) == Some("array") || resolved.get("items").is_some();
        let rule = if array { None } else { self.field_type_override(name) };
        let (ty, nullable) = match rule {
            Some(ty) => (ty, is_nullable(&resolved)),
            None => self.convert(schema, &candidates, role, origin, false),
        };
        let doc = self
            .config
            .models
            .docs
            .get(&format!("{parent}.{name}"))
            .cloned()
            .or_else(|| resolved.get("description").and_then(Value::as_str).map(str::to_owned));
        Field {
            name: name.to_owned(),
            doc,
            ty,
            required,
            nullable,
            default: resolved.get("default").cloned(),
            constraints: constraints(&resolved),
            location: None,
        }
    }

    fn field_type_override(&self, field: &str) -> Option<TypeRef> {
        for (pattern, ty) in &self.config.models.field_types {
            let matches = match (pattern.strip_prefix('*'), pattern.strip_suffix('*')) {
                (Some(suffix), _) => field.ends_with(suffix),
                (_, Some(prefix)) => field.starts_with(prefix),
                _ => field == pattern,
            };
            if matches {
                return Some(match ty.as_str() {
                    "string" => TypeRef::String { format: None },
                    "integer" => TypeRef::Integer,
                    "number" => TypeRef::Number,
                    "boolean" => TypeRef::Boolean,
                    "any" => TypeRef::Any,
                    other if self.models.contains_key(other) => TypeRef::Model { name: other.to_owned() },
                    other if self.enums.contains_key(other) => TypeRef::Enum { name: other.to_owned() },
                    other => TypeRef::Shared { name: other.to_owned() },
                });
            }
        }
        None
    }

    /// Converts a schema to a type. `names` are candidate names for a model or enum, best first. Returns the type
    /// and whether `null` is allowed.
    fn convert(&mut self, schema: &Value, names: &[String], role: Role, origin: &str, forced: bool) -> (TypeRef, bool) {
        if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
            let key = (reference.to_owned(), role);
            if let Some(cached) = self.ref_cache.get(&key) {
                return (cached.clone(), false);
            }
            let target = self.spec.resolve(schema).clone();
            let mut names = names.to_vec();
            if let Some(name) = Spec::ref_name(schema) {
                names.insert(0, pascal(name));
            }
            let (ty, nullable) = self.convert(&target, &names, role, origin, forced);
            self.ref_cache.insert(key, ty.clone());
            return (ty, nullable);
        }

        let mut nullable = is_nullable(schema);
        for key in ["anyOf", "oneOf"] {
            if let Some(variants) = schema.get(key).and_then(Value::as_array) {
                let non_null: Vec<Value> =
                    variants.iter().map(|v| self.spec.resolve(v).clone()).filter(|v| !is_null_schema(v)).collect();
                if non_null.len() < variants.len() {
                    nullable = true;
                }
                return (self.convert_union(&non_null, names, role, origin, forced), nullable);
            }
        }
        if let Some(parts) = schema.get("allOf").and_then(Value::as_array) {
            let mut merged = serde_json::Map::new();
            let mut properties = serde_json::Map::new();
            let mut required: Vec<Value> = Vec::new();
            for part in parts {
                let part = self.spec.resolve(part);
                if let Some(p) = part.get("properties").and_then(Value::as_object) {
                    properties.extend(p.clone());
                }
                if let Some(r) = part.get("required").and_then(Value::as_array) {
                    required.extend(r.iter().cloned());
                }
                if let Some(d) = part.get("description") {
                    merged.insert("description".into(), d.clone());
                }
            }
            merged.insert("type".into(), Value::String("object".into()));
            merged.insert("properties".into(), Value::Object(properties));
            merged.insert("required".into(), Value::Array(required));
            return (self.convert(&Value::Object(merged), names, role, origin, forced).0, nullable);
        }

        if let Some(values) = schema.get("enum").and_then(Value::as_array) {
            let strings: Vec<String> = values.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
            if values.iter().any(Value::is_null) {
                nullable = true;
            }
            let non_null: Vec<&Value> = values.iter().filter(|v| !v.is_null()).collect();
            if non_null.len() == 1 {
                return (TypeRef::Literal { value: non_null[0].clone() }, nullable);
            }
            if strings.len() == non_null.len() && !strings.is_empty() {
                let doc = schema.get("description").and_then(Value::as_str).map(str::to_owned);
                return (self.enum_type(strings, names, doc), nullable);
            }
        }

        let ty = match schema_type(schema).as_deref() {
            Some("string") => {
                TypeRef::String { format: schema.get("format").and_then(Value::as_str).map(str::to_owned) }
            }
            Some("integer") => TypeRef::Integer,
            Some("number") => {
                if schema.get("multipleOf").and_then(Value::as_f64) == Some(1.0) {
                    TypeRef::Integer
                } else {
                    TypeRef::Number
                }
            }
            Some("boolean") => TypeRef::Boolean,
            Some("array") => {
                let item = schema.get("items").cloned().unwrap_or(Value::Object(Default::default()));
                let item_names: Vec<String> = names.iter().map(|n| singular(n, &self.config.naming.singular)).collect();
                let (items, _) = self.convert(&item, &item_names, role, &format!("{origin}[]"), false);
                TypeRef::Array { items: Box::new(items) }
            }
            Some("object") | None
                if schema.get("properties").and_then(Value::as_object).is_some_and(|p| !p.is_empty()) =>
            {
                self.model(schema, names, role, origin, forced)
            }
            Some("object") => match schema.get("additionalProperties") {
                Some(Value::Object(inner)) if !inner.is_empty() => {
                    let value_names: Vec<String> = names.iter().map(|n| format!("{n}Value")).collect();
                    let (values, _) = self.convert(
                        &Value::Object(inner.clone()),
                        &value_names,
                        role,
                        &format!("{origin}{{}}"),
                        false,
                    );
                    TypeRef::Map { values: Box::new(values) }
                }
                _ => TypeRef::Map { values: Box::new(TypeRef::Any) },
            },
            _ => TypeRef::Any,
        };
        (ty, nullable)
    }

    fn convert_union(
        &mut self,
        variants: &[Value],
        names: &[String],
        role: Role,
        origin: &str,
        forced: bool,
    ) -> TypeRef {
        if variants.is_empty() {
            return TypeRef::Any;
        }
        if variants.len() == 1 {
            return self.convert(&variants[0], names, role, origin, forced).0;
        }
        // All string enums / literals: one enum.
        if variants
            .iter()
            .all(|v| v.get("enum").and_then(Value::as_array).is_some_and(|e| e.iter().all(Value::is_string)))
        {
            let mut values: Vec<String> = Vec::new();
            for v in variants {
                for value in v["enum"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    if !values.iter().any(|x| x == value) {
                        values.push(value.to_owned());
                    }
                }
            }
            return self.enum_type(values, names, None);
        }
        // Objects sharing a single-value enum property: a discriminated union.
        let base = names.first().cloned().unwrap_or_else(|| "Variant".into());
        if variants.iter().all(|v| v.get("properties").and_then(Value::as_object).is_some()) {
            let first_props = variants[0]["properties"].as_object().cloned().unwrap_or_default();
            let discriminator = first_props.keys().find(|key| {
                let mut seen = HashSet::new();
                variants.iter().all(|v| {
                    v.pointer(&format!("/properties/{key}/enum"))
                        .and_then(Value::as_array)
                        .is_some_and(|e| e.len() == 1 && e[0].is_string())
                        && seen.insert(v.pointer(&format!("/properties/{key}/enum/0")).cloned().unwrap_or_default())
                        && string_list(v.get("required")).contains(*key)
                })
            });
            if let Some(discriminator) = discriminator.cloned() {
                let mut out = Vec::new();
                for v in variants {
                    let tag = v
                        .pointer(&format!("/properties/{discriminator}/enum/0"))
                        .and_then(Value::as_str)
                        .unwrap_or("Variant");
                    let variant_names = vec![format!("{base}{}", pascal(&sanitize(tag)))];
                    out.push(self.convert(v, &variant_names, role, &format!("{origin}<{tag}>"), false).0);
                }
                return TypeRef::Union { variants: out, discriminator: Some(discriminator) };
            }
        }
        let mut out: Vec<TypeRef> = Vec::new();
        for (i, v) in variants.iter().enumerate() {
            let variant_names = vec![format!("{base}{}", i + 1)];
            let ty = self.convert(v, &variant_names, role, &format!("{origin}<{i}>"), false).0;
            if !out.contains(&ty) {
                out.push(ty);
            }
        }
        if out.len() == 1 { out.remove(0) } else { TypeRef::Union { variants: out, discriminator: None } }
    }

    fn enum_type(&mut self, values: Vec<String>, names: &[String], doc: Option<String>) -> TypeRef {
        let mut sorted = values.clone();
        sorted.sort();
        let key = sorted.join("\u{1}");
        if let Some(existing) = self.enum_by_values.get(&key) {
            return TypeRef::Enum { name: existing.clone() };
        }
        let signature = format!("enum:{}", values.join("|"));
        let renames = &self.config.models.rename;
        let mut name = renames.get(&signature).cloned();
        if name.is_none() {
            for candidate in names {
                if let Some(renamed) = renames.get(candidate) {
                    if !self.taken(renamed) {
                        name = Some(renamed.clone());
                        break;
                    }
                } else if !self.taken(candidate) {
                    name = Some(candidate.clone());
                    break;
                }
            }
        }
        let name = name.unwrap_or_else(|| self.unique(names.first().map(String::as_str).unwrap_or("Enum")));
        if let Some(shared) = self.config.models.shared.iter().find(|s| **s == name)
            && self.enums.contains_key(shared)
        {
            return TypeRef::Enum { name };
        }
        self.enum_by_values.insert(key, name.clone());
        let doc = self.config.models.docs.get(&name).cloned().or(doc);
        self.enums.insert(
            name.clone(),
            EnumDef {
                name: name.clone(),
                module: self.current_module.clone(),
                doc,
                values,
                value_docs: IndexMap::new(),
            },
        );
        TypeRef::Enum { name }
    }

    fn model(&mut self, schema: &Value, names: &[String], role: Role, origin: &str, forced: bool) -> TypeRef {
        let hash = format!("{role:?}:{}", canonical(schema));
        if !self.config.models.no_dedupe
            && let Some(existing) = self.model_by_hash.get(&hash)
            && (!forced || names.first() == Some(existing))
        {
            return TypeRef::Model { name: existing.clone() };
        }
        let renames = &self.config.models.rename;
        let mut name = renames.get(origin).cloned();
        if name.is_none() {
            for candidate in names {
                let candidate = renames.get(candidate).cloned().unwrap_or_else(|| candidate.clone());
                if !self.taken(&candidate) {
                    name = Some(candidate);
                    break;
                }
            }
        }
        let name = match name {
            Some(name) if !self.taken(&name) => name,
            Some(name) => self.unique(&name),
            None => self.unique(names.first().map(String::as_str).unwrap_or("Model")),
        };
        self.model_by_hash.insert(hash, name.clone());
        // Reserve the name before the fields so recursive schemas terminate.
        let doc = self
            .config
            .models
            .docs
            .get(&name)
            .cloned()
            .or_else(|| schema.get("description").and_then(Value::as_str).map(str::to_owned));
        self.models.insert(
            name.clone(),
            Model {
                name: name.clone(),
                module: self.current_module.clone(),
                doc,
                role,
                is_params: false,
                fields: Vec::new(),
                open: false,
                origin: origin.to_owned(),
            },
        );
        let required = string_list(schema.get("required"));
        let mut fields = Vec::new();
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (field_name, sub) in properties {
                fields.push(self.field(
                    &name,
                    field_name,
                    sub,
                    required.contains(field_name),
                    role,
                    &format!("{origin}.{field_name}"),
                ));
            }
        }
        let open = match schema.get("additionalProperties") {
            Some(Value::Bool(false)) => false,
            Some(_) => true,
            None => role == Role::Output,
        };
        let model = self.models.get_mut(&name).expect("reserved");
        model.fields = fields;
        model.open = open;
        TypeRef::Model { name }
    }

    fn taken(&self, name: &str) -> bool {
        self.models.contains_key(name) || self.enums.contains_key(name)
    }

    fn unique(&self, base: &str) -> String {
        if !self.taken(base) {
            return base.to_owned();
        }
        (2..).map(|n| format!("{base}{n}")).find(|candidate| !self.taken(candidate)).expect("infinite")
    }
}

// -------------------------------------------------------------------- helpers

fn kebab_key(text: &str) -> String {
    crate::naming::kebab(text)
}

fn chain_key(segments: &[String]) -> String {
    segments.iter().map(|s| if s.starts_with('{') { "{}" } else { s.as_str() }).collect::<Vec<_>>().join("/")
}

/// `post /v1/customers/` → `POST /v1/customers`.
fn normalize_signature(reference: &str, trim: bool) -> String {
    match reference.split_once(' ') {
        Some((method, path)) => {
            let path = path.trim();
            let path = if trim && path.len() > 1 { path.trim_end_matches('/') } else { path };
            format!("{} {}", method.to_ascii_uppercase(), path)
        }
        None => reference.to_owned(),
    }
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

fn schema_type(schema: &Value) -> Option<String> {
    match schema.get("type") {
        Some(Value::String(t)) => Some(t.clone()),
        Some(Value::Array(types)) => types.iter().filter_map(Value::as_str).find(|t| *t != "null").map(str::to_owned),
        _ => {
            if schema.get("properties").is_some() {
                Some("object".into())
            } else if schema.get("items").is_some() {
                Some("array".into())
            } else {
                None
            }
        }
    }
}

fn is_null_schema(schema: &Value) -> bool {
    schema.get("type").and_then(Value::as_str) == Some("null")
        || schema.get("enum").and_then(Value::as_array).is_some_and(|e| e.len() == 1 && e[0].is_null())
}

fn is_nullable(schema: &Value) -> bool {
    schema.get("nullable").and_then(Value::as_bool).unwrap_or(false)
        || schema.get("type").and_then(Value::as_array).is_some_and(|t| t.iter().any(|x| x == "null"))
}

fn constraints(schema: &Value) -> Constraints {
    let u = |key: &str| schema.get(key).and_then(Value::as_u64);
    let f = |key: &str| schema.get(key).and_then(Value::as_f64);
    let (minimum, exclusive_minimum) = match schema.get("exclusiveMinimum") {
        Some(Value::Bool(true)) => (f("minimum"), true),
        Some(Value::Number(n)) => (n.as_f64(), true),
        _ => (f("minimum"), false),
    };
    let maximum = match schema.get("exclusiveMaximum") {
        Some(Value::Number(n)) => n.as_f64(),
        _ => f("maximum"),
    };
    Constraints {
        min_length: u("minLength"),
        max_length: u("maxLength"),
        minimum,
        maximum,
        exclusive_minimum,
        min_items: u("minItems"),
        max_items: u("maxItems"),
        pattern: schema.get("pattern").and_then(Value::as_str).map(str::to_owned),
    }
}

/// JSON of a schema without docs, for structural comparison.
fn canonical(schema: &Value) -> String {
    fn strip(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                let mut entries: Vec<(&String, &Value)> = map
                    .iter()
                    .filter(|(k, _)| {
                        !matches!(k.as_str(), "description" | "title" | "example" | "examples" | "default" | "$comment")
                    })
                    .collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                Value::Object(entries.into_iter().map(|(k, v)| (k.clone(), strip(v))).collect())
            }
            Value::Array(items) => Value::Array(items.iter().map(strip).collect()),
            other => other.clone(),
        }
    }
    strip(schema).to_string()
}

fn request_schema(spec: &Spec, op: &Value) -> Option<Value> {
    let body = spec.resolve(op.get("requestBody")?);
    json_content(body.get("content")?)
}

fn response_schema(spec: &Spec, op: &Value) -> Option<Value> {
    let responses = op.get("responses")?.as_object()?;
    let mut codes: Vec<&String> = responses.keys().filter(|code| code.starts_with('2')).collect();
    codes.sort();
    let code = codes.first()?;
    if code.as_str() == "204" {
        return None;
    }
    let response = spec.resolve(&responses[code.as_str()]);
    json_content(response.get("content")?)
}

fn json_content(content: &Value) -> Option<Value> {
    let content = content.as_object()?;
    let entry =
        content.get("application/json").or_else(|| content.iter().find(|(k, _)| k.contains("json")).map(|(_, v)| v))?;
    entry.get("schema").cloned()
}

/// Schema of a query parameter. A query value is text on the wire, so a schema that names no type (only a title or
/// a description) is read as a string instead of an unknown value.
fn query_param_schema(schema: Option<&Value>) -> Value {
    let mut schema = schema.cloned().unwrap_or_else(|| Value::Object(Default::default()));
    if let Some(map) = schema.as_object_mut() {
        const TYPED: &[&str] = &["type", "$ref", "enum", "const", "anyOf", "oneOf", "allOf", "items", "properties"];
        if !TYPED.iter().any(|key| map.contains_key(*key)) {
            map.insert("type".to_owned(), Value::String("string".to_owned()));
        }
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn petstore() -> Spec {
        Spec {
            doc: json!({
                "openapi": "3.0.3",
                "info": {"title": "Pets", "version": "2.1.0"},
                "servers": [{"url": "https://api.pets.test"}],
                "paths": {
                    "/v1/pets/": {
                        "get": {"operationId": "listPets", "parameters": [
                            {"name": "page", "in": "query", "schema": {"type": "integer"}},
                            {"name": "kind", "in": "query", "schema": {"type": "string", "enum": ["dog", "cat"]}}
                        ], "responses": {"200": {"content": {"application/json": {"schema": {
                            "type": "object", "properties": {
                                "data": {"type": "array", "items": {"$ref": "#/components/schemas/Pet"}},
                                "total": {"type": "integer"}, "page": {"type": "integer"}, "limit": {"type": "integer"}, "pages": {"type": "integer"}
                            }}}}}}},
                        "post": {"operationId": "createPet", "requestBody": {"content": {"application/json": {"schema": {
                            "type": "object", "required": ["name", "tags"], "properties": {
                                "name": {"type": "string", "minLength": 1},
                                "tags": {"type": "array", "default": [], "items": {"type": "string"}},
                                "owner": {"type": "object", "properties": {"email": {"type": "string", "format": "email"}}}
                            }}}}}, "responses": {"201": {"content": {"application/json": {"schema": {
                                "type": "object", "properties": {"data": {"$ref": "#/components/schemas/Pet"}}}}}}}}
                    },
                    "/v1/pets/{id}": {
                        "get": {"operationId": "getPet", "responses": {"200": {"content": {"application/json": {"schema": {
                            "type": "object", "properties": {"data": {"$ref": "#/components/schemas/Pet"}}}}}}}},
                        "delete": {"operationId": "deletePet", "responses": {"204": {}}}
                    },
                    "/v1/pets/{id}/vaccinations/{vaccination_id}": {
                        "delete": {"operationId": "deleteVaccination", "responses": {"204": {}}}
                    },
                    "/v1/pets/{id}/adopt": {
                        "post": {"operationId": "adoptPet", "responses": {"200": {"content": {"application/json": {"schema": {
                            "type": "object", "properties": {"data": {"$ref": "#/components/schemas/Pet"}}}}}}}}
                    }
                },
                "components": {"schemas": {"Pet": {"type": "object", "required": ["id", "kind"], "properties": {
                    "id": {"type": "string"},
                    "kind": {"type": "string", "enum": ["dog", "cat"]},
                    "nickname": {"type": "string", "nullable": true}
                }}}}
            }),
        }
    }

    #[test]
    fn auto_mode_derives_resources_methods_and_models() {
        let api = build(&petstore(), &Config::default()).unwrap();
        assert_eq!(api.project.base_url, "https://api.pets.test");
        let pets = &api.resources[0];
        assert_eq!(pets.id, "pets");
        assert_eq!(pets.singular, "Pet");
        let names: Vec<&str> = pets.methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["list", "create", "retrieve", "delete", "adopt"]);
        assert!(matches!(&pets.methods[0].response, Response::Page(TypeRef::Model { name }) if name == "Pet"));
        assert_eq!(pets.methods[2].path_params[0].name, "pet_id");
        assert_eq!(pets.methods[3].response, Response::Void);
        assert_eq!(pets.children[0].id, "pets.vaccinations");
        assert_eq!(pets.children[0].methods[0].path_params[1].name, "vaccination_id");

        let create = api.models.get("CreatePetParams").unwrap();
        assert!(create.fields.iter().find(|f| f.name == "name").unwrap().required);
        // `tags` has a default, so it is optional in a request although `required` lists it.
        assert!(!create.fields.iter().find(|f| f.name == "tags").unwrap().required);
        assert!(api.models.contains_key("CreatePetParamsOwner"));
        assert!(api.models.contains_key("ListPetsParams"));
        // The `kind` enum is shared between the query filter and the model.
        assert_eq!(api.enums.len(), 1);
        let pet = &api.models["Pet"];
        assert!(pet.fields.iter().find(|f| f.name == "nickname").unwrap().nullable);
    }

    #[test]
    fn configured_resources_and_renames() {
        let config: Config = serde_yaml::from_str(
            r#"
resources:
  pets:
    methods:
      list: listPets
      create: { operation: "POST /v1/pets/", params: NewPet }
      get: getPet
    resources:
      vaccinations:
        methods:
          remove: deleteVaccination
models:
  rename:
    "enum:dog|cat": PetKind
    createPet.request.owner: Owner
"#,
        )
        .unwrap();
        let api = build(&petstore(), &config).unwrap();
        assert!(api.enums.contains_key("PetKind"));
        assert!(api.models.contains_key("NewPet"));
        assert!(api.models.contains_key("Owner"));
        assert_eq!(api.resources[0].children[0].class_name, "PetVaccinations");
        assert!(api.warnings.iter().any(|w| w.contains("adoptPet")));
    }

    #[test]
    fn untyped_query_params_are_strings() {
        let schema = query_param_schema(Some(&json!({"title": "Created from", "description": "ISO-8601 instant."})));
        assert_eq!(schema["type"], "string");
        let typed = query_param_schema(Some(&json!({"type": "integer"})));
        assert_eq!(typed["type"], "integer");
        let reference = query_param_schema(Some(&json!({"$ref": "#/components/schemas/Status"})));
        assert!(reference.get("type").is_none());
    }
}
