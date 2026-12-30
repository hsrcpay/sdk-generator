//! The `sdkgen.yaml` configuration.
//!
//! Every field has a default, so an empty file (or no file at all) is a valid configuration: the generator then
//! derives resources, methods and model names from the OpenAPI document alone. Everything else is an override.
//!
//! Values are resolved in this order, the later winning: built-in defaults, the YAML file, `SDKGEN__*` environment
//! variables, `--set` flags and the dedicated CLI flags. See `docs/configuration.md`.

use indexmap::IndexMap;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Root of `sdkgen.yaml`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Schema version of this file. Only `1` exists.
    pub version: u32,
    /// OpenAPI 3.x document: a file path (relative to this file) or an `http(s)://` URL.
    pub spec: Option<String>,
    /// Who publishes the SDKs and how they are named.
    pub project: Project,
    /// What part of the OpenAPI document becomes SDK surface, and how its quirks are read.
    pub transform: Transform,
    /// Rules that derive names when the configuration does not give one.
    pub naming: Naming,
    /// How requests authenticate.
    pub auth: Auth,
    /// HTTP behavior shared by every generated SDK.
    pub http: HttpDefaults,
    /// API version the SDK pins and sends on every request.
    pub api_version: ApiVersion,
    /// Idempotency keys.
    pub idempotency: Idempotency,
    /// Error envelope and typed error classes.
    pub errors: Errors,
    /// Webhook signature verification helpers.
    pub webhooks: Webhooks,
    /// Vendor extensions read from the document (`x-<prefix>-idempotent`, ...).
    pub extensions: Extensions,
    /// Client entry points (`Client`, `PublicClient`, ...). Empty: one client with every resource.
    pub clients: Vec<ClientDef>,
    /// Resource tree. Empty: derived from the paths of the document.
    pub resources: IndexMap<String, ResourceDef>,
    /// Model and enum naming and overrides.
    pub models: ModelsConfig,
    /// Output languages, keyed by target name. The key is also the emitter id unless `emitter` is set.
    pub targets: IndexMap<String, TargetConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: 1,
            spec: None,
            project: Project::default(),
            transform: Transform::default(),
            naming: Naming::default(),
            auth: Auth::default(),
            http: HttpDefaults::default(),
            api_version: ApiVersion::default(),
            idempotency: Idempotency::default(),
            errors: Errors::default(),
            webhooks: Webhooks::default(),
            extensions: Extensions::default(),
            clients: Vec::new(),
            resources: IndexMap::new(),
            models: ModelsConfig::default(),
            targets: IndexMap::new(),
        }
    }
}

/// Publisher and product identity, used in package manifests, class names, docs and the `User-Agent`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Project {
    /// Product name as people write it (`HSRCPay`).
    pub name: String,
    /// Identifier prefix of generated types (`Hsrcpay` gives `HsrcpayClient`, `HsrcpayApiError`).
    pub prefix: String,
    /// Lowercase slug used in package names, user agents and env vars (`hsrcpay`).
    pub slug: String,
    /// One-line description for package manifests.
    pub description: String,
    /// Default base URL of the API. Falls back to the first `servers` entry of the document.
    pub base_url: Option<String>,
    /// Environment variable the examples read the API key from. Default: `<SLUG>_API_KEY`.
    pub api_key_env: Option<String>,
    /// Product home page.
    pub homepage: Option<String>,
    /// Docs site.
    pub docs_url: Option<String>,
    /// License name or `SEE LICENSE IN LICENSE`.
    pub license: String,
    /// Package author.
    pub author: Author,
    /// Keywords for package registries.
    pub keywords: Vec<String>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            name: "Api".into(),
            prefix: String::new(),
            slug: String::new(),
            description: String::new(),
            base_url: None,
            api_key_env: None,
            homepage: None,
            docs_url: None,
            license: "MIT".into(),
            author: Author::default(),
            keywords: Vec::new(),
        }
    }
}

/// Package author.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Author {
    /// Person or company.
    pub name: String,
    /// Contact email.
    pub email: Option<String>,
    /// Web site.
    pub url: Option<String>,
}

/// Which operations become SDK surface, and how the document is read.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    /// Keep only operations with one of these tags. Empty keeps every tag.
    pub include_tags: Vec<String>,
    /// Drop operations with one of these tags.
    pub exclude_tags: Vec<String>,
    /// Keep only paths starting with one of these prefixes. Empty keeps every path.
    pub include_paths: Vec<String>,
    /// Drop paths starting with one of these prefixes.
    pub exclude_paths: Vec<String>,
    /// Drop these operations (operationId or `METHOD /path`).
    pub exclude_operations: Vec<String>,
    /// With configured `resources`, also add the operations they do not mention, grouped automatically.
    pub include_unmapped: bool,
    /// Read `/v1/customers/` as `/v1/customers`.
    pub trim_trailing_slash: bool,
    /// Path prefix that is not a resource name (`/v1`). Detected from the first segment when it looks like a version.
    pub path_prefix: Option<String>,
    /// A field with a `default` is optional in a request even when `required` lists it. Fixes documents generated
    /// from output types (zod, pydantic) that list every defaulted field as required.
    pub defaults_are_optional: bool,
    /// Success responses wrap the payload in an envelope.
    pub envelope: Envelope,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            include_tags: Vec::new(),
            exclude_tags: Vec::new(),
            include_paths: Vec::new(),
            exclude_paths: Vec::new(),
            exclude_operations: Vec::new(),
            include_unmapped: false,
            trim_trailing_slash: true,
            path_prefix: None,
            defaults_are_optional: true,
            envelope: Envelope::default(),
        }
    }
}

/// Response envelope. `{ "data": ... }` by default; set `data_field: null` for bare responses.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Envelope {
    /// Field that holds the payload of a single-object response. `null`: the body itself is the payload.
    pub data_field: Option<String>,
    /// Shape of a paginated list.
    pub page: PageEnvelope,
}

impl Default for Envelope {
    fn default() -> Self {
        Self { data_field: Some("data".into()), page: PageEnvelope::default() }
    }
}

/// How a paginated list looks.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PageEnvelope {
    /// Array field holding the items.
    pub items: String,
    /// Fields that mark a response as a page when present next to `items` (all of them).
    pub markers: Vec<String>,
    /// Query parameters that select the page. Generated params types reuse the SDK's shared page params for them.
    pub params: Vec<String>,
}

impl Default for PageEnvelope {
    fn default() -> Self {
        Self {
            items: "data".into(),
            markers: vec!["total".into(), "page".into(), "limit".into(), "pages".into()],
            params: vec!["page".into(), "limit".into()],
        }
    }
}

/// Naming rules for derived names.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Naming {
    /// Method name of `GET /things`.
    pub list: String,
    /// Method name of `POST /things`.
    pub create: String,
    /// Method name of `GET /things/{id}`.
    pub retrieve: String,
    /// Method name of `PATCH /things/{id}` and `PUT /things/{id}`.
    pub update: String,
    /// Method name of `DELETE /things/{id}`.
    pub delete: String,
    /// Params model name. Placeholders: `{Verb}`, `{Resource}` (singular), `{Resources}` (plural, used for `list`).
    pub params_model: String,
    /// Item path parameters named exactly `id` are renamed to `{resource}_id` (`customer_id`).
    pub qualify_id_params: bool,
    /// Irregular singulars (`statuses: status`). Applied before the built-in English rules.
    pub singular: IndexMap<String, String>,
}

impl Default for Naming {
    fn default() -> Self {
        Self {
            list: "list".into(),
            create: "create".into(),
            retrieve: "retrieve".into(),
            update: "update".into(),
            delete: "delete".into(),
            params_model: "{Verb}{Resource}Params".into(),
            qualify_id_params: true,
            singular: IndexMap::new(),
        }
    }
}

/// Authentication.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Auth {
    /// Header that carries the credential.
    pub header: String,
    /// Scheme written before the credential (`Bearer`). Empty: the credential alone.
    pub scheme: String,
    /// Kinds of keys, keyed by kind name (`secret`, `publishable`). Clients pick one.
    pub keys: IndexMap<String, KeyKindDef>,
    /// A key containing this marker is a sandbox key (`_test_`).
    pub test_marker: Option<String>,
    /// How many leading characters of a key are searched for a prefix.
    pub prefix_window: usize,
}

impl Default for Auth {
    fn default() -> Self {
        Self {
            header: "Authorization".into(),
            scheme: "Bearer".into(),
            keys: IndexMap::new(),
            test_marker: None,
            prefix_window: 32,
        }
    }
}

/// One kind of API key.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct KeyKindDef {
    /// Text that identifies the kind within the first `prefix_window` characters (`sk_`).
    pub prefixes: Vec<String>,
    /// Example shown in error messages (`sk_live_... or sk_test_...`).
    pub example: Option<String>,
    /// Safe to ship to browsers.
    pub browser_safe: bool,
}

/// HTTP behavior of the generated SDKs.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct HttpDefaults {
    /// Request timeout in milliseconds.
    pub timeout_ms: u64,
    /// Retries for calls that are safe to repeat.
    pub max_retries: u32,
    /// Base delay of the exponential backoff, in milliseconds.
    pub retry_delay_ms: u64,
    /// Upper bound of one backoff wait, in milliseconds.
    pub max_backoff_ms: u64,
    /// Statuses that are retried.
    pub retry_statuses: Vec<u16>,
    /// Header that carries an idempotency key.
    pub idempotency_header: String,
    /// Response header that carries the request id.
    pub request_id_header: String,
}

impl Default for HttpDefaults {
    fn default() -> Self {
        Self {
            timeout_ms: 30_000,
            max_retries: 2,
            retry_delay_ms: 500,
            max_backoff_ms: 8_000,
            retry_statuses: vec![429, 502, 503, 504],
            idempotency_header: "Idempotency-Key".into(),
            request_id_header: "x-request-id".into(),
        }
    }
}

/// The API version a generated SDK pins (`Hsrcpay-Version: 2026-12-19`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ApiVersion {
    /// Request header. Empty: no version header is sent.
    pub header: Option<String>,
    /// Version value. Users can override it per client (`apiVersion` option).
    pub value: Option<String>,
}

/// Idempotency keys.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Idempotency {
    /// The SDK creates a key for every call with an idempotent method below when the caller gives none, and reuses
    /// it on retries, so those calls are retried too.
    pub auto: bool,
    /// Prefix of generated keys.
    pub key_prefix: String,
    /// HTTP methods that get automatic keys (and are retried with them). Operations can opt in with the
    /// `idempotent` extension or `idempotent: true` in the method config.
    pub methods: Vec<String>,
    /// `error.code` of the 409 that says a request with the same key is still running. The SDKs wait and repeat the
    /// call with the same key, and report an unknown outcome when it is still running after the last retry. Empty:
    /// that answer is a plain conflict.
    pub in_use_code: String,
}

impl Default for Idempotency {
    fn default() -> Self {
        Self {
            auto: false,
            key_prefix: "idem_".into(),
            methods: vec!["POST".into()],
            in_use_code: "idempotency_key_in_use".into(),
        }
    }
}

/// Errors.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Errors {
    /// Error subclasses by HTTP status (`404`) or class (`4xx`, `5xx`), without the project prefix.
    pub classes: IndexMap<String, String>,
    /// Known machine-readable error codes, emitted as constants.
    pub codes: Vec<String>,
}

impl Default for Errors {
    fn default() -> Self {
        let mut classes = IndexMap::new();
        for (status, class) in [
            ("400", "BadRequestError"),
            ("401", "AuthenticationError"),
            ("403", "PermissionDeniedError"),
            ("404", "NotFoundError"),
            ("409", "ConflictError"),
            ("422", "UnprocessableEntityError"),
            ("429", "RateLimitError"),
            ("5xx", "InternalServerError"),
        ] {
            classes.insert(status.to_owned(), class.to_owned());
        }
        Self { classes, codes: Vec::new() }
    }
}

/// Webhook signature helpers.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Webhooks {
    /// Generate `constructEvent` / `verifySignature`.
    pub enabled: bool,
    /// Headers that carry the signature, tried in order.
    pub headers: Vec<String>,
    /// Accepted signature formats, tried in order: `timestamped` (`t=<unix>,v1=<hex>`, HMAC of `t.body`) and
    /// `hex` (`sha256=<hex>`, HMAC of the body).
    pub schemes: Vec<String>,
    /// Largest age of a timestamped signature, in seconds.
    pub tolerance_seconds: u64,
}

impl Default for Webhooks {
    fn default() -> Self {
        Self {
            enabled: false,
            headers: vec!["Webhook-Signature".into()],
            schemes: vec!["timestamped".into()],
            tolerance_seconds: 300,
        }
    }
}

/// Vendor extensions.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Extensions {
    /// Prefix of the vendor extensions (`x-hsrcpay-`). `x-sdkgen-` is always read too.
    pub prefix: String,
}

impl Default for Extensions {
    fn default() -> Self {
        Self { prefix: "x-sdkgen-".into() }
    }
}

/// A client entry point.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ClientDef {
    /// Base name; languages add the project prefix where that is their style (`Client` → `HsrcpayClient`).
    pub name: String,
    /// Doc comment.
    pub doc: Option<String>,
    /// Key kind from `auth.keys` this client accepts. Empty: any non-empty key.
    pub key: Option<String>,
    /// Name of the key option (`apiKey`, `publishableKey`).
    pub key_option: Option<String>,
    /// Doc of the key option.
    pub key_doc: Option<String>,
    /// Top-level resources this client exposes, in order. Empty: every resource. A `client_variant` of a resource
    /// can be named as `resource@variant` (`payments@public`).
    pub resources: Vec<String>,
    /// Groups the resource list with comments in languages that support it (`Payments: [payments, charges]`).
    pub groups: IndexMap<String, Vec<String>>,
    /// Refuses to run in a browser unless the user opts in.
    pub server_only: bool,
}

/// One resource (a group of methods), possibly with nested resources.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ResourceDef {
    /// Doc comment of the resource accessor.
    pub doc: Option<String>,
    /// Doc of the generated module, as a paragraph.
    pub module_doc: Option<String>,
    /// Singular model name of the resource (`Customer`). Derived from the key when unset.
    pub singular: Option<String>,
    /// Class / struct name override (without prefix).
    pub class_name: Option<String>,
    /// Module that holds this resource's types, when it is not the top-level resource (`customer-credits`).
    pub module: Option<String>,
    /// Methods, keyed by method name.
    pub methods: IndexMap<String, MethodDef>,
    /// Nested resources, keyed by accessor name.
    pub resources: IndexMap<String, ResourceDef>,
    /// Alternative views of this resource for other clients (`public: { methods: ... }`).
    pub variants: IndexMap<String, ResourceDef>,
}

/// One method. A bare string is shorthand for `{ operation: <string> }`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(from = "MethodDefRepr")]
pub struct MethodDef {
    /// operationId, or `METHOD /path` (`POST /v1/customers`).
    pub operation: String,
    /// Doc comment. Default: the operation's `description`, else its `summary`.
    pub doc: Option<String>,
    /// Params model name override.
    pub params: Option<String>,
    /// Response model name override.
    pub returns: Option<String>,
    /// Renames path parameters (`id: customer_id`).
    pub path_params: IndexMap<String, String>,
    /// Response handling: `auto`, `data`, `page`, `list`, `void`, `raw`.
    pub response: ResponseMode,
    /// Sends `{}` as the body when there are no body fields.
    pub empty_body: bool,
    /// The API honors the idempotency key here, so the call may be retried when a key is given.
    pub idempotent: bool,
    /// `false`: never retry this call, even when its method is safe to repeat.
    pub retry: Option<bool>,
    /// Timeout of each attempt in milliseconds, for a call that takes longer than `http.timeout_ms` allows. A timeout
    /// set on the client or on the call wins. The `timeout-ms` extension sets it in the spec.
    pub timeout_ms: Option<u64>,
    /// Wraps the body fields in an object under this key (`invoice` gives `{ "invoice": {...} }`).
    pub body_wrapper: Option<String>,
    /// Drops these fields from the params model.
    pub omit_fields: Vec<String>,
    /// Marks the method deprecated with this message.
    pub deprecated: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(untagged)]
enum MethodDefRepr {
    Short(String),
    Full(Box<MethodDefFull>),
}

#[derive(Deserialize, Default, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct MethodDefFull {
    operation: String,
    doc: Option<String>,
    params: Option<String>,
    returns: Option<String>,
    path_params: IndexMap<String, String>,
    response: ResponseMode,
    empty_body: bool,
    idempotent: bool,
    retry: Option<bool>,
    timeout_ms: Option<u64>,
    body_wrapper: Option<String>,
    omit_fields: Vec<String>,
    deprecated: Option<String>,
}

impl From<MethodDefRepr> for MethodDef {
    fn from(repr: MethodDefRepr) -> Self {
        match repr {
            MethodDefRepr::Short(operation) => Self { operation, ..Self::default() },
            MethodDefRepr::Full(full) => Self {
                operation: full.operation,
                doc: full.doc,
                params: full.params,
                returns: full.returns,
                path_params: full.path_params,
                response: full.response,
                empty_body: full.empty_body,
                idempotent: full.idempotent,
                retry: full.retry,
                timeout_ms: full.timeout_ms,
                body_wrapper: full.body_wrapper,
                omit_fields: full.omit_fields,
                deprecated: full.deprecated,
            },
        }
    }
}

/// How a method's success response is returned.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ResponseMode {
    /// Page when the response looks like a page, data otherwise.
    #[default]
    Auto,
    /// The envelope payload.
    Data,
    /// A paginated list.
    Page,
    /// The envelope payload, an array.
    List,
    /// Nothing.
    Void,
    /// The whole body, unparsed.
    Raw,
}

/// Model naming and overrides.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ModelsConfig {
    /// Renames derived model and enum names (`CustomerAddressType: AddressType`). Also accepts a location:
    /// `createCustomer.request.addresses[]`, `getCustomer.response.addresses[]`.
    pub rename: IndexMap<String, String>,
    /// Names whose types live in the shared module (`Currency`).
    pub shared: Vec<String>,
    /// Never merge structurally equal schemas into one model.
    pub no_dedupe: bool,
    /// Doc comments for models, enums and fields (`Customer`, `Customer.external_reference`).
    pub docs: IndexMap<String, String>,
    /// Field types of known shapes: a field name pattern mapped to a shared type (`metadata: Metadata`).
    pub field_types: IndexMap<String, String>,
}

/// One output target.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct TargetConfig {
    /// Generate this target.
    pub enabled: bool,
    /// Emitter id (`typescript`, `rust`) or `plugin`. Default: the target key.
    pub emitter: Option<String>,
    /// For `emitter: plugin`: the command that receives the IR as JSON on stdin and prints files as JSON.
    pub command: Option<Vec<String>>,
    /// Output directory (relative to this file).
    pub out: Option<String>,
    /// Directory whose files replace the emitter's built-in templates by path.
    pub templates: Option<String>,
    /// Package name (`@hsrcpay/sdk`, `hsrcpay`).
    pub package: Option<String>,
    /// Package version written into the manifest. Default: keep the version already in the output, else `0.1.0`.
    pub version: Option<String>,
    /// Repository URL of the generated SDK.
    pub repository: Option<String>,
    /// Files and directories the generator must never write or delete (relative to `out`, glob-free prefixes).
    pub keep: Vec<String>,
    /// Remove generated files that are no longer produced. Only files carrying the generated header are removed.
    pub clean: bool,
    /// Emitter-specific options. See the emitter's docs.
    pub options: serde_json::Value,
}

impl Default for TargetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            emitter: None,
            command: None,
            out: None,
            templates: None,
            package: None,
            version: None,
            repository: None,
            keep: Vec::new(),
            clean: true,
            options: serde_json::Value::Object(serde_json::Map::new()),
        }
    }
}
