//! The intermediate representation every emitter reads.
//!
//! The IR is language neutral and fully resolved: every name is final (in its neutral form), every schema is a
//! named model, enum or a structural [`TypeRef`]. It serializes to JSON (`sdkgen inspect`), which is also what an
//! external plugin receives on stdin.

use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use crate::config::{ApiVersion, Auth, Errors, HttpDefaults, Idempotency, Webhooks};

/// Version of the IR JSON shape sent to plugins.
pub const IR_VERSION: u32 = 1;

/// The whole SDK surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Api {
    /// [`IR_VERSION`].
    pub ir_version: u32,
    /// Product identity, with defaults filled in.
    pub project: ProjectInfo,
    /// Authentication.
    pub auth: Auth,
    /// HTTP defaults.
    pub http: HttpDefaults,
    /// Pinned API version.
    pub api_version: ApiVersion,
    /// Idempotency keys.
    pub idempotency: Idempotency,
    /// Typed errors.
    pub errors: Errors,
    /// Webhook helpers.
    pub webhooks: Webhooks,
    /// Envelope field of single-object responses.
    pub data_field: Option<String>,
    /// Page envelope: the items field.
    pub page_items: String,
    /// Page envelope: the other fields.
    pub page_fields: Vec<String>,
    /// Query parameters that select a page.
    pub page_params: Vec<String>,
    /// Client entry points.
    pub clients: Vec<Client>,
    /// Top-level resources, each with its nested resources.
    pub resources: Vec<Resource>,
    /// Type modules in output order (`customers`, `payments`, ...). `shared` holds the shared types.
    pub modules: Vec<Module>,
    /// Every model, by name.
    pub models: IndexMap<String, Model>,
    /// Every enum, by name.
    pub enums: IndexMap<String, EnumDef>,
    /// Problems found while building, for `sdkgen validate`.
    pub warnings: Vec<String>,
}

/// Product identity, resolved.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectInfo {
    /// `HSRCPay`.
    pub name: String,
    /// `Hsrcpay`.
    pub prefix: String,
    /// `hsrcpay`.
    pub slug: String,
    /// Package description.
    pub description: String,
    /// Default base URL.
    pub base_url: String,
    /// `HSRCPAY_API_KEY`.
    pub api_key_env: String,
    /// Home page.
    pub homepage: Option<String>,
    /// Docs site.
    pub docs_url: Option<String>,
    /// License.
    pub license: String,
    /// Author name.
    pub author_name: String,
    /// Author email.
    pub author_email: Option<String>,
    /// Author URL.
    pub author_url: Option<String>,
    /// Registry keywords.
    pub keywords: Vec<String>,
    /// API version from `info.version`.
    pub api_version: String,
}

/// A client entry point.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Client {
    /// Neutral base name (`Client`, `PublicClient`).
    pub name: String,
    /// Doc comment.
    pub doc: Option<String>,
    /// Key kind name from `auth.keys`.
    pub key: Option<String>,
    /// Name of the key option (`api_key`), snake case.
    pub key_option: String,
    /// Doc of the key option.
    pub key_doc: Option<String>,
    /// Refuses browsers unless opted in.
    pub server_only: bool,
    /// Resources the client exposes.
    pub resources: Vec<ClientResource>,
}

/// One accessor of a client.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientResource {
    /// Accessor name, snake case (`payment_links`).
    pub accessor: String,
    /// [`Resource::id`] of the resource.
    pub resource: String,
    /// Group heading, when the client groups its accessors.
    pub group: Option<String>,
}

/// A group of methods.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Resource {
    /// Unique id: dotted accessor path, with `@variant` for client variants (`customers.addresses`, `payments@public`).
    pub id: String,
    /// Accessor name, snake case (`addresses`).
    pub accessor: String,
    /// Class name stem, PascalCase, without prefix or `Resource` suffix (`CustomerAddresses`, `PublicPayments`).
    pub class_name: String,
    /// Singular model stem, PascalCase (`CustomerAddress`).
    pub singular: String,
    /// Module that holds the resource and its types, kebab case (`customers`).
    pub module: String,
    /// Doc of the accessor.
    pub doc: Option<String>,
    /// Doc of the module.
    pub module_doc: Option<String>,
    /// Methods.
    pub methods: Vec<Method>,
    /// Nested resources.
    pub children: Vec<Resource>,
    /// Client variant name (`public`), if this is a variant.
    pub variant: Option<String>,
}

impl Resource {
    /// This resource and every nested one, depth first.
    pub fn walk(&self) -> Vec<&Resource> {
        let mut out = vec![self];
        for child in &self.children {
            out.extend(child.walk());
        }
        out
    }
}

/// One API call.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Method {
    /// Name, snake case (`mark_primary`).
    pub name: String,
    /// Doc comment.
    pub doc: Option<String>,
    /// operationId.
    pub operation_id: String,
    /// Uppercase HTTP method.
    pub http_method: String,
    /// Path template with `{wire_name}` placeholders.
    pub path: String,
    /// Path parameters in path order.
    pub path_params: Vec<PathParam>,
    /// Params model, if the call takes any field.
    pub params: Option<String>,
    /// The params model has a required field.
    pub params_required: bool,
    /// Wire names of params fields sent in the query string.
    pub query_fields: Vec<String>,
    /// Wire names of params fields sent in the body.
    pub body_fields: Vec<String>,
    /// Body fields are wrapped in an object under this key.
    pub body_wrapper: Option<String>,
    /// The body is one value of this type (a union of objects, an array), passed as the params argument as is.
    pub body_type: Option<TypeRef>,
    /// Send `{}` when there are no body fields.
    pub empty_body: bool,
    /// Response handling.
    pub response: Response,
    /// The API honors the idempotency key on this call (configured, or `x-*-idempotent`, or automatic keys).
    pub idempotent: bool,
    /// The call may be retried (safe method, or idempotent). `false` when the operation opts out.
    pub retry: bool,
    /// Default timeout of each attempt in milliseconds, when this call needs another one than `http.timeout_ms`.
    pub timeout_ms: Option<u64>,
    /// Deprecation message.
    pub deprecated: Option<String>,
}

impl Method {
    /// `POST /v1/customers`.
    pub fn signature(&self) -> String {
        format!("{} {}", self.http_method, self.path)
    }

    /// Whether the request has a JSON body made of fields: `{}` when none is given.
    pub fn has_body(&self) -> bool {
        !self.body_fields.is_empty() || self.empty_body
    }
}

/// A path parameter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PathParam {
    /// Name in the path template.
    pub wire: String,
    /// Argument name, snake case (`customer_id`).
    pub name: String,
}

/// What a call returns.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", content = "type", rename_all = "snake_case")]
pub enum Response {
    /// Nothing.
    Void,
    /// The envelope payload.
    Data(TypeRef),
    /// A page of items.
    Page(TypeRef),
    /// The whole body, untyped.
    Raw,
}

/// A type.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TypeRef {
    /// Text.
    String {
        /// `format` (`email`, `date-time`, `uri`, ...).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
    },
    /// Whole number.
    Integer,
    /// Any number.
    Number,
    /// Boolean.
    Boolean,
    /// Any JSON value.
    Any,
    /// A single constant value.
    Literal {
        /// The value.
        value: serde_json::Value,
    },
    /// Array.
    Array {
        /// Item type.
        items: Box<TypeRef>,
    },
    /// String-keyed map.
    Map {
        /// Value type.
        values: Box<TypeRef>,
    },
    /// A named model.
    Model {
        /// Model name.
        name: String,
    },
    /// A named enum.
    Enum {
        /// Enum name.
        name: String,
    },
    /// A shared type of the SDK runtime (`Metadata`, `Currency`, `Instant`).
    Shared {
        /// Shared type name.
        name: String,
    },
    /// One of several types.
    Union {
        /// Variants.
        variants: Vec<TypeRef>,
        /// Property that tells object variants apart.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        discriminator: Option<String>,
    },
}

/// A type module: the models and enums that belong to one top-level resource.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Module {
    /// Kebab-case name (`payment-links`); `shared` for the shared module.
    pub name: String,
    /// Model names, in declaration order.
    pub models: Vec<String>,
    /// Enum names, in declaration order.
    pub enums: Vec<String>,
}

/// Whether a model is read from responses or written in requests.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Response data: tolerant of unknown fields.
    Output,
    /// Request data: strict.
    Input,
}

/// An object type.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Model {
    /// PascalCase name.
    pub name: String,
    /// Owning module.
    pub module: String,
    /// Doc comment.
    pub doc: Option<String>,
    /// Response or request data.
    pub role: Role,
    /// This model is the params of a method (fields may be query, body or path).
    pub is_params: bool,
    /// Fields in declaration order.
    pub fields: Vec<Field>,
    /// The object allows properties beyond `fields`.
    pub open: bool,
    /// Where the model was first seen (`createCustomer.request.addresses[]`).
    pub origin: String,
}

/// A field of a model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Field {
    /// Name on the wire.
    pub name: String,
    /// Doc comment.
    pub doc: Option<String>,
    /// Type.
    #[serde(rename = "type")]
    pub ty: TypeRef,
    /// Must be present (requests) / always present (responses).
    pub required: bool,
    /// May be `null`.
    pub nullable: bool,
    /// Default value from the document.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    /// Validation rules.
    #[serde(default, skip_serializing_if = "Constraints::is_empty")]
    pub constraints: Constraints,
    /// Query or body, for params models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
}

/// Where a params field is sent.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Location {
    /// Query string.
    Query,
    /// JSON body.
    Body,
}

/// Validation rules of a field.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Constraints {
    /// Minimum string length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_length: Option<u64>,
    /// Maximum string length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<u64>,
    /// Minimum value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<f64>,
    /// Maximum value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maximum: Option<f64>,
    /// The minimum itself is not allowed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclusive_minimum: bool,
    /// Minimum array length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_items: Option<u64>,
    /// Maximum array length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_items: Option<u64>,
    /// Regular expression.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

impl Constraints {
    /// No rule set.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A string enum.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnumDef {
    /// PascalCase name.
    pub name: String,
    /// Owning module.
    pub module: String,
    /// Doc comment.
    pub doc: Option<String>,
    /// Wire values in order.
    pub values: Vec<String>,
    /// Docs of single values.
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub value_docs: IndexMap<String, String>,
}

impl Api {
    /// Every resource, depth first.
    pub fn all_resources(&self) -> Vec<&Resource> {
        self.resources.iter().flat_map(Resource::walk).collect()
    }

    /// Resource by id.
    pub fn resource(&self, id: &str) -> Option<&Resource> {
        self.all_resources().into_iter().find(|r| r.id == id)
    }

    /// Module of a model or enum name.
    pub fn module_of(&self, name: &str) -> Option<&str> {
        self.models.get(name).map(|m| m.module.as_str()).or_else(|| self.enums.get(name).map(|e| e.module.as_str()))
    }
}

impl TypeRef {
    /// Free text, also as a shared type (`Instant`, `Id`): the types a `pattern` applies to.
    pub fn is_text(&self) -> bool {
        match self {
            Self::String { .. } => true,
            Self::Shared { name } => matches!(name.as_str(), "Instant" | "Id"),
            _ => false,
        }
    }

    /// Named types this type refers to (models and enums), recursively through arrays, maps and unions.
    pub fn named(&self) -> Vec<&str> {
        match self {
            Self::Model { name } | Self::Enum { name } => vec![name],
            Self::Array { items } => items.named(),
            Self::Map { values } => values.named(),
            Self::Union { variants, .. } => variants.iter().flat_map(TypeRef::named).collect(),
            _ => Vec::new(),
        }
    }

    /// Shared types this type refers to.
    pub fn shared(&self) -> Vec<&str> {
        match self {
            Self::Shared { name } => vec![name],
            Self::Array { items } => items.shared(),
            Self::Map { values } => values.shared(),
            Self::Union { variants, .. } => variants.iter().flat_map(TypeRef::shared).collect(),
            _ => Vec::new(),
        }
    }
}
