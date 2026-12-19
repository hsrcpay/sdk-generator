//! Reads an OpenAPI 3.x document (JSON or YAML, file or URL) and lists its operations.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::Value;

/// HTTP methods in the order the generator walks them.
pub const METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options"];

/// A loaded OpenAPI document.
#[derive(Debug, Clone)]
pub struct Spec {
    /// The raw document.
    pub doc: Value,
}

/// One operation of the document.
#[derive(Debug, Clone)]
pub struct Operation {
    /// Lowercase HTTP method.
    pub method: String,
    /// Path as written in the document.
    pub raw_path: String,
    /// Path after the transform (trailing slash trimmed).
    pub path: String,
    /// operationId, or a derived id when the document has none.
    pub id: String,
    /// The operation object.
    pub op: Value,
    /// Parameters of the path item and the operation, references resolved, operation entries winning.
    pub parameters: Vec<Value>,
}

impl Operation {
    /// `POST /v1/customers`.
    pub fn signature(&self) -> String {
        format!("{} {}", self.method.to_ascii_uppercase(), self.path)
    }

    /// First tag.
    pub fn tags(&self) -> Vec<String> {
        self.op
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| tags.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
            .unwrap_or_default()
    }

    /// `summary`, else `None`.
    pub fn summary(&self) -> Option<String> {
        self.op.get("summary").and_then(Value::as_str).map(str::to_owned).filter(|s| !s.trim().is_empty())
    }

    /// `description`, else `None`.
    pub fn description(&self) -> Option<String> {
        self.op.get("description").and_then(Value::as_str).map(str::to_owned).filter(|s| !s.trim().is_empty())
    }
}

impl Spec {
    /// Loads a document from a file path or an `http(s)://` URL. JSON and YAML are both accepted.
    pub fn load(source: &str, root: &Path) -> Result<Self> {
        let text = if source.starts_with("http://") || source.starts_with("https://") {
            let agent = ureq::AgentBuilder::new().try_proxy_from_env(true).build();
            agent
                .get(source)
                .call()
                .with_context(|| format!("fetching {source}"))?
                .into_string()
                .with_context(|| format!("reading {source}"))?
        } else {
            let path =
                if Path::new(source).is_absolute() { Path::new(source).to_path_buf() } else { root.join(source) };
            std::fs::read_to_string(&path).with_context(|| format!("reading spec {}", path.display()))?
        };
        Self::parse(&text).with_context(|| format!("parsing spec {source}"))
    }

    /// Parses JSON, falling back to YAML.
    pub fn parse(text: &str) -> Result<Self> {
        let doc: Value = match serde_json::from_str(text) {
            Ok(doc) => doc,
            Err(json_error) => {
                let yaml: serde_yaml::Value = serde_yaml::from_str(text)
                    .map_err(|yaml_error| anyhow::anyhow!("not JSON ({json_error}) nor YAML ({yaml_error})"))?;
                serde_json::to_value(yaml)?
            }
        };
        let version = doc.get("openapi").and_then(Value::as_str).unwrap_or_default();
        if !version.starts_with("3.") {
            bail!(
                "only OpenAPI 3.x is supported (found {:?})",
                if version.is_empty() { "no `openapi` field" } else { version }
            );
        }
        Ok(Self { doc })
    }

    /// `info.title`.
    pub fn title(&self) -> Option<&str> {
        self.doc.pointer("/info/title").and_then(Value::as_str)
    }

    /// First `servers[].url`.
    pub fn first_server(&self) -> Option<&str> {
        self.doc.pointer("/servers/0/url").and_then(Value::as_str)
    }

    /// Follows a local `$ref` (`#/components/schemas/Customer`), repeatedly. Other values are returned as they are.
    pub fn resolve<'a>(&'a self, mut value: &'a Value) -> &'a Value {
        for _ in 0..32 {
            match value.get("$ref").and_then(Value::as_str) {
                Some(reference) => match reference.strip_prefix('#').and_then(|pointer| self.doc.pointer(pointer)) {
                    Some(target) => value = target,
                    None => return value,
                },
                None => return value,
            }
        }
        value
    }

    /// Name of the component a `$ref` points to (`Customer` for `#/components/schemas/Customer`).
    pub fn ref_name(value: &Value) -> Option<&str> {
        value.get("$ref").and_then(Value::as_str).and_then(|r| r.rsplit('/').next())
    }

    /// Every operation, in document order.
    pub fn operations(&self, trim_trailing_slash: bool) -> Vec<Operation> {
        let mut out = Vec::new();
        let Some(paths) = self.doc.get("paths").and_then(Value::as_object) else {
            return out;
        };
        for (raw_path, item) in paths {
            let item = self.resolve(item);
            let shared: Vec<Value> = item.get("parameters").and_then(Value::as_array).cloned().unwrap_or_default();
            for method in METHODS {
                let Some(op) = item.get(*method) else {
                    continue;
                };
                let path = if trim_trailing_slash && raw_path.len() > 1 {
                    raw_path.trim_end_matches('/').to_owned()
                } else {
                    raw_path.clone()
                };
                let mut parameters: Vec<Value> = Vec::new();
                let own: Vec<Value> = op.get("parameters").and_then(Value::as_array).cloned().unwrap_or_default();
                for param in shared.iter().chain(own.iter()) {
                    let param = self.resolve(param).clone();
                    let key = (param.get("name").cloned(), param.get("in").cloned());
                    parameters.retain(|existing| (existing.get("name").cloned(), existing.get("in").cloned()) != key);
                    parameters.push(param);
                }
                let id =
                    op.get("operationId").and_then(Value::as_str).map(str::to_owned).unwrap_or_else(|| {
                        format!("{}{}", method, crate::naming::pascal(&crate::naming::sanitize(&path)))
                    });
                out.push(Operation {
                    method: (*method).to_owned(),
                    raw_path: raw_path.clone(),
                    path,
                    id,
                    op: op.clone(),
                    parameters,
                });
            }
        }
        out
    }
}
