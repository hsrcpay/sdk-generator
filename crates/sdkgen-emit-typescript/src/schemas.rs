//! zod schemas and TypeScript types for models and enums.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use sdkgen_core::builder::SHARED_MODULE;
use sdkgen_core::ir::{Api, Field, Model, Role, TypeRef};
use sdkgen_core::naming::enum_member;

use crate::{Generator, doc_comment, is_ident, render_import};

/// What a generated file imports.
#[derive(Default)]
pub(crate) struct Imports {
    /// `import { z } from "zod"` is needed.
    pub zod: bool,
    /// Values from `core/schemas`.
    pub core: BTreeSet<String>,
    /// Types from `core/schemas`.
    pub core_types: BTreeSet<String>,
    /// Values and types from module schemas, by module.
    pub modules: BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>,
}

impl Imports {
    /// Records the use of a schema const (`XSchema`) or a type (`X`).
    pub fn use_name(&mut self, api: &Api, name: &str, _current: &str, is_type: bool) {
        let base = if is_type { name } else { name.strip_suffix("Schema").unwrap_or(name) };
        let Some(module) = api.module_of(base) else {
            return;
        };
        if module == SHARED_MODULE {
            if is_type {
                self.core_types.insert(name.to_owned());
            } else {
                self.core.insert(name.to_owned());
            }
            return;
        }
        let entry = self.modules.entry(module.to_owned()).or_default();
        if is_type {
            entry.1.insert(name.to_owned());
        } else {
            entry.0.insert(name.to_owned());
        }
    }

    /// Import lines for module schemas. In a module's own `schemas.ts` its own names are local, so they are skipped;
    /// elsewhere (`resource.ts`) they come from `./schemas`.
    pub fn render_module_imports(&self, current: &str, include_self: bool) -> String {
        let mut out = String::new();
        for (module, (values, types)) in &self.modules {
            if module == current {
                if include_self {
                    out.push_str(&render_import(values, types, "./schemas"));
                }
                continue;
            }
            out.push_str(&render_import(values, types, &format!("../{module}/schemas")));
        }
        out
    }
}

pub(crate) struct SchemaWriter<'g> {
    g: &'g Generator<'g>,
    module: &'g str,
}

/// Shared runtime types: name → (schema const, TS type).
fn shared(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "Instant" => ("InstantSchema", "string"),
        "Metadata" => ("MetadataSchema", "Metadata"),
        "Id" => ("IdSchema", "string"),
        "MinorAmount" => ("MinorAmountSchema", "number"),
        _ => return None,
    })
}

impl<'g> SchemaWriter<'g> {
    pub fn new(g: &'g Generator<'g>, module: &'g str) -> Self {
        Self { g, module }
    }

    fn api(&self) -> &Api {
        self.g.api
    }

    /// Enums, then models in dependency order.
    pub fn write(&self, enums: &[String], models: &[String], imports: &mut Imports) -> String {
        let mut out = String::new();
        for name in enums {
            let def = &self.api().enums[name];
            if let Some(doc) = &def.doc {
                out.push_str(&doc_comment(doc, ""));
            }
            let members: Vec<String> = def
                .values
                .iter()
                .map(|v| {
                    let key = enum_member(v);
                    let doc = def.value_docs.get(v).map(|d| doc_comment(d, "  ")).unwrap_or_default();
                    (doc, format!("{key}: {}", serde_json::to_string(v).expect("string")))
                })
                .map(|(doc, entry)| if doc.is_empty() { entry } else { format!("{doc}{entry}") })
                .collect();
            let inline = format!("export const {name} = {{ {} }} as const;\n", members.join(", "));
            if inline.len() <= 121 && !members.iter().any(|m| m.contains('\n')) {
                out.push_str(&inline);
            } else {
                out.push_str(&format!("export const {name} = {{\n"));
                for member in &members {
                    if member.contains('\n') {
                        let (doc, entry) = member.rsplit_once('\n').expect("newline");
                        out.push_str(&format!("{doc}\n  {entry},\n"));
                    } else {
                        out.push_str(&format!("  {member},\n"));
                    }
                }
                out.push_str("} as const;\n");
            }
            out.push_str(&format!("export const {name}Schema = z.enum({name});\n"));
            out.push_str(&format!("export type {name} = z.infer<typeof {name}Schema>;\n\n"));
        }

        // Topological order: a model's same-module dependencies come first.
        let local: HashSet<&str> = models.iter().map(String::as_str).collect();
        let mut done: HashSet<String> = HashSet::new();
        let mut visiting: HashSet<String> = HashSet::new();
        let mut order: Vec<String> = Vec::new();
        for name in models {
            self.visit(name, &local, &mut done, &mut visiting, &mut order);
        }
        let mut declared: HashSet<String> = HashSet::new();
        for name in &order {
            out.push_str(&self.model(&self.api().models[name], imports, &declared));
            out.push('\n');
            declared.insert(name.clone());
        }
        while out.ends_with("\n\n") {
            out.pop();
        }
        out
    }

    fn visit(
        &self,
        name: &str,
        local: &HashSet<&str>,
        done: &mut HashSet<String>,
        visiting: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) {
        if done.contains(name) || visiting.contains(name) {
            return;
        }
        visiting.insert(name.to_owned());
        let model = &self.api().models[name];
        for field in &model.fields {
            for dep in field.ty.named() {
                if local.contains(dep) && self.api().models.contains_key(dep) {
                    self.visit(dep, local, done, visiting, order);
                }
            }
        }
        visiting.remove(name);
        done.insert(name.to_owned());
        order.push(name.to_owned());
    }

    fn model(&self, model: &Model, imports: &mut Imports, declared: &HashSet<String>) -> String {
        let mut out = String::new();
        if let Some(doc) = &model.doc {
            out.push_str(&doc_comment(doc, ""));
        }
        let page_params = &self.api().page_params;
        let extends_page = model.is_params
            && !page_params.is_empty()
            && page_params.iter().all(|p| {
                model.fields.iter().any(|f| f.name == *p && f.location == Some(sdkgen_core::ir::Location::Query))
            });
        let fields: Vec<&Field> =
            model.fields.iter().filter(|f| !(extends_page && page_params.contains(&f.name))).collect();
        let constructor = if extends_page {
            imports.core.insert("PageParamsSchema".into());
            "PageParamsSchema.extend".to_owned()
        } else {
            match model.role {
                Role::Input if model.open => "z.looseObject".into(),
                Role::Input => "z.strictObject".into(),
                Role::Output if self.g.strict_responses && !model.open => "z.object".into(),
                Role::Output => "z.looseObject".into(),
            }
        };
        let mut body = String::new();
        for field in fields {
            if let Some(doc) = &field.doc {
                body.push_str(&doc_comment(doc, "  "));
            }
            let key = if is_ident(&field.name) {
                field.name.clone()
            } else {
                serde_json::to_string(&field.name).expect("string")
            };
            let expr = self.field_expr(field, model.role, imports, declared, &model.name);
            body.push_str(&format!("  {key}: {expr},\n"));
        }
        if body.is_empty() {
            out.push_str(&format!("export const {}Schema = {constructor}({{}});\n", model.name));
        } else {
            out.push_str(&format!("export const {}Schema = {constructor}({{\n{body}}});\n", model.name));
        }
        let infer = if model.role == Role::Input { "z.input" } else { "z.infer" };
        out.push_str(&format!("export type {} = {infer}<typeof {}Schema>;\n", model.name, model.name));
        out
    }

    fn field_expr(
        &self,
        field: &Field,
        role: Role,
        imports: &mut Imports,
        declared: &HashSet<String>,
        owner: &str,
    ) -> String {
        let mut expr = self.zod_with(&field.ty, role, imports, Some((declared, owner)));
        if role == Role::Input {
            expr = apply_constraints(expr, &field.ty, field);
        }
        if field.nullable {
            expr.push_str(".nullable()");
        }
        if !field.required {
            expr.push_str(".optional()");
        }
        expr
    }

    /// The zod expression of a type.
    pub fn zod(&self, ty: &TypeRef, role: Role, imports: &mut Imports) -> String {
        self.zod_with(ty, role, imports, None)
    }

    fn zod_with(
        &self,
        ty: &TypeRef,
        role: Role,
        imports: &mut Imports,
        order: Option<(&HashSet<String>, &str)>,
    ) -> String {
        match ty {
            TypeRef::String { format } => match (role, format.as_deref()) {
                (Role::Input, Some("email")) => "z.email()".into(),
                (Role::Input, Some("uri" | "url")) => "z.url()".into(),
                (Role::Input, Some("uuid")) => "z.uuid()".into(),
                _ => "z.string()".into(),
            },
            TypeRef::Integer => "z.number().int()".into(),
            TypeRef::Number => "z.number()".into(),
            TypeRef::Boolean => "z.boolean()".into(),
            TypeRef::Any => "z.unknown()".into(),
            TypeRef::Literal { value } => format!("z.literal({value})"),
            TypeRef::Array { items } => {
                format!("z.array({})", self.zod_with(items, role, imports, order))
            }
            TypeRef::Map { values } => format!("z.record(z.string(), {})", self.zod_with(values, role, imports, order)),
            TypeRef::Enum { name } => {
                imports.use_name(self.api(), &format!("{name}Schema"), self.module, false);
                format!("{name}Schema")
            }
            TypeRef::Model { name } => {
                imports.use_name(self.api(), &format!("{name}Schema"), self.module, false);
                let local = self.api().module_of(name) == Some(self.module);
                match order {
                    Some((declared, owner)) if local && (name == owner || !declared.contains(name)) => {
                        format!("z.lazy(() => {name}Schema)")
                    }
                    _ => format!("{name}Schema"),
                }
            }
            TypeRef::Shared { name } => match shared(name) {
                Some((schema, _)) => {
                    if self.module != SHARED_MODULE {
                        imports.core.insert(schema.to_owned());
                    }
                    schema.to_owned()
                }
                None => {
                    if self.module != SHARED_MODULE {
                        imports.core.insert(format!("{name}Schema"));
                    }
                    format!("{name}Schema")
                }
            },
            TypeRef::Union { variants, discriminator } => {
                let items: Vec<String> = variants.iter().map(|v| self.zod_with(v, role, imports, order)).collect();
                match discriminator {
                    Some(d) if items.iter().all(|i| !i.starts_with("z.lazy")) => format!(
                        "z.discriminatedUnion({}, [{}])",
                        serde_json::to_string(d).expect("string"),
                        items.join(", ")
                    ),
                    _ => format!("z.union([{}])", items.join(", ")),
                }
            }
        }
    }

    /// The TypeScript type of a response.
    pub fn ts_type(&self, ty: &TypeRef, imports: &mut Imports) -> String {
        match ty {
            TypeRef::String { .. } => "string".into(),
            TypeRef::Integer | TypeRef::Number => "number".into(),
            TypeRef::Boolean => "boolean".into(),
            TypeRef::Any => "unknown".into(),
            TypeRef::Literal { value } => value.to_string(),
            TypeRef::Array { items } => {
                let inner = self.ts_type(items, imports);
                if inner.contains(' ') { format!("({inner})[]") } else { format!("{inner}[]") }
            }
            TypeRef::Map { values } => format!("Record<string, {}>", self.ts_type(values, imports)),
            TypeRef::Model { name } | TypeRef::Enum { name } => {
                imports.use_name(self.api(), name, self.module, true);
                name.clone()
            }
            TypeRef::Shared { name } => match shared(name) {
                Some((_, "Metadata")) => {
                    imports.core_types.insert("Metadata".into());
                    "Metadata".into()
                }
                Some((_, ts)) => ts.to_owned(),
                None => {
                    imports.core_types.insert(name.clone());
                    name.clone()
                }
            },
            TypeRef::Union { variants, .. } => {
                variants.iter().map(|v| self.ts_type(v, imports)).collect::<Vec<_>>().join(" | ")
            }
        }
    }
}

const MAX_SAFE: f64 = 9_007_199_254_740_991.0;

fn number(n: f64) -> String {
    if n.fract() == 0.0 { format!("{}", n as i64) } else { n.to_string() }
}

fn apply_constraints(mut expr: String, ty: &TypeRef, field: &Field) -> String {
    let c = &field.constraints;
    match ty {
        TypeRef::String { .. } => {
            if let Some(min) = c.min_length {
                expr.push_str(&format!(".min({min})"));
            }
            if let Some(max) = c.max_length {
                expr.push_str(&format!(".max({max})"));
            }
        }
        TypeRef::Integer | TypeRef::Number => {
            match (c.minimum, c.exclusive_minimum) {
                (Some(0.0), true) => expr.push_str(".positive()"),
                (Some(min), true) => expr.push_str(&format!(".gt({})", number(min))),
                (Some(0.0), false) => expr.push_str(".nonnegative()"),
                (Some(min), false) if min > -MAX_SAFE => expr.push_str(&format!(".min({})", number(min))),
                _ => {}
            }
            if let Some(max) = c.maximum
                && max < MAX_SAFE
            {
                expr.push_str(&format!(".max({})", number(max)));
            }
        }
        TypeRef::Array { .. } => {
            if let Some(min) = c.min_items {
                expr.push_str(&format!(".min({min})"));
            }
            if let Some(max) = c.max_items {
                expr.push_str(&format!(".max({max})"));
            }
        }
        _ => {}
    }
    if let Some(pattern) = &c.pattern
        && ty.is_text()
    {
        // zod's message names the pattern, never the value: a card number can end up in the wrong field.
        expr.push_str(&format!(".regex(new RegExp({}))", serde_json::to_string(pattern).expect("string")));
    }
    expr
}
