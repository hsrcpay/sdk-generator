{{ header }}
//! The clients and their configuration.

use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use crate::error::Error;
use crate::http::{Config, HttpClient};
use crate::key::KeyKind;

/// API origin used unless [`ClientBuilder::base_url`] says otherwise.
pub const DEFAULT_BASE_URL: &str = {{ project.base_url | tojson }};
{% if api_version.header %}
/// The API version this SDK is built for, sent as `{{ api_version.header }}`.
pub const API_VERSION: &str = {{ api_version.value | tojson }};
{% endif %}
const DEFAULT_TIMEOUT: Duration = Duration::from_millis({{ http.timeout_ms }});
const DEFAULT_MAX_RETRIES: u32 = {{ http.max_retries }};
const DEFAULT_RETRY_DELAY: Duration = Duration::from_millis({{ http.retry_delay_ms }});
{% for c in clients %}

{{ c.doc }}
///
/// Cheap to clone: every clone shares one connection pool. Create it once and reuse it.
#[derive(Clone)]
pub struct {{ c.name }} {
    http: HttpClient,
}

impl {{ c.name }} {
    /// Creates a client with the default settings. Fails with [`Error::Validation`] on a missing or wrong key.
    pub fn new({{ c.option }}: impl AsRef<str>) -> Result<Self, Error> {
        Self::builder({{ c.option }}).build()
    }

    /// Starts a client with custom settings.
    pub fn builder({{ c.option }}: impl AsRef<str>) -> ClientBuilder<{{ c.name }}> {
        ClientBuilder::new({{ c.option }}.as_ref())
    }
{% if c.server_only %}

    /// Creates a client with the key in the `{{ project.api_key_env }}` environment variable.
    pub fn from_env() -> Result<Self, Error> {
        match std::env::var({{ project.api_key_env | tojson }}) {
            Ok(key) if !key.trim().is_empty() => Self::new(key),
            _ => Err(Error::validation("set the {{ project.api_key_env }} environment variable or pass a key")),
        }
    }
{% endif %}
{% if auth.test_marker %}

    /// Whether this client works in the sandbox (its key contains `{{ auth.test_marker }}`).
    pub fn is_test_mode(&self) -> bool {
        crate::key::is_test_key(self.http.api_key())
    }
{% endif %}

    pub(crate) fn http(&self) -> &HttpClient {
        &self.http
    }
}

impl fmt::Debug for {{ c.name }} {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct({{ c.name | tojson }}).finish_non_exhaustive()
    }
}

impl sealed::Built for {{ c.name }} {
    const KEY_KIND: Option<KeyKind> = {% if c.key_variant %}Some(KeyKind::{{ c.key_variant }}){% else %}None{% endif %};
    const NAME: &'static str = {{ c.name | tojson }};

    fn from_http(http: HttpClient) -> Self {
        {{ c.name }} { http }
    }
}
{% endfor %}

mod sealed {
    use crate::http::HttpClient;
    use crate::key::KeyKind;

    pub trait Built: Sized {
        const KEY_KIND: Option<KeyKind>;
        const NAME: &'static str;
        fn from_http(http: HttpClient) -> Self;
    }
}

/// The client that takes a kind of key, for error messages.
fn client_for(kind: KeyKind) -> Option<&'static str> {
    match kind {
{% for k in keys %}
        KeyKind::{{ k.variant }} => {% if k.client %}Some({{ k.client | tojson }}){% else %}None{% endif %},
{% endfor %}
    }
}

/// Settings of a client.
#[must_use = "a builder does nothing until `build` is called"]
pub struct ClientBuilder<C> {
    api_key: String,
    base_url: String,
    timeout: Duration,
    max_retries: u32,
    retry_delay: Duration,
{% if api_version.header %}
    api_version: String,
{% endif %}
    default_headers: Vec<(String, String)>,
    client: PhantomData<fn() -> C>,
}

impl<C> ClientBuilder<C> {
    fn new(api_key: &str) -> Self {
        ClientBuilder {
            api_key: api_key.to_owned(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            timeout: DEFAULT_TIMEOUT,
            max_retries: DEFAULT_MAX_RETRIES,
            retry_delay: DEFAULT_RETRY_DELAY,
{% if api_version.header %}
            api_version: API_VERSION.to_owned(),
{% endif %}
            default_headers: Vec::new(),
            client: PhantomData,
        }
    }

    /// API origin. Paths such as `/v1/...` are appended. Default: [`DEFAULT_BASE_URL`].
    pub fn base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Timeout of each attempt. Default: {{ http.timeout_ms }} ms.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// How many times a failed call is repeated when that is safe. Default: {{ http.max_retries }}. `0` turns retries off.
    ///
    /// An attempt is repeated after a network failure, a timeout or one of the statuses {{ http.retry_statuses | join(", ") }}.
    /// `GET`, `PUT` and `DELETE` are safe to repeat; other calls only with an idempotency key the API honors.
    pub fn max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    /// Base delay of the exponential backoff between attempts. Default: {{ http.retry_delay_ms }} ms.
    pub fn retry_delay(mut self, retry_delay: Duration) -> Self {
        self.retry_delay = retry_delay;
        self
    }
{% if api_version.header %}

    /// API version to request. Default: [`API_VERSION`], the version the types of this SDK describe.
    pub fn api_version(mut self, api_version: impl Into<String>) -> Self {
        self.api_version = api_version.into();
        self
    }
{% endif %}

    /// A header sent with every request.
    pub fn default_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.default_headers.push((name.into(), value.into()));
        self
    }
}

impl<C: sealed::Built> ClientBuilder<C> {
    /// Checks the key and the settings, then builds the client. Nothing is sent.
    pub fn build(self) -> Result<C, Error> {
        let api_key = self.api_key.trim().to_owned();
        if api_key.is_empty() {
            return Err(Error::validation("the API key is required"));
        }
        if let Some(expected) = C::KEY_KIND {
            match KeyKind::detect(&api_key) {
                Some(kind) if kind == expected => {}
                Some(kind) => {
                    let hint = client_for(kind).map(|c| format!(": use {c}")).unwrap_or_default();
                    return Err(Error::validation(format!(
                        "{} needs a {} key ({}). This is a {} key{hint}",
                        C::NAME,
                        expected.as_str(),
                        expected.example(),
                        kind.as_str()
                    )));
                }
                None => {
                    return Err(Error::validation(format!(
                        "{} needs a {} API key ({})",
                        C::NAME,
                        expected.as_str(),
                        expected.example()
                    )));
                }
            }
        }
        if self.timeout.is_zero() {
            return Err(Error::validation("timeout must be greater than zero"));
        }
        let http = HttpClient::new(Config {
            api_key,
            base_url: self.base_url,
            timeout: self.timeout,
            max_retries: self.max_retries,
            retry_delay: self.retry_delay,
{% if api_version.header %}
            api_version: self.api_version,
{% endif %}
            default_headers: self.default_headers,
        })?;
        Ok(C::from_http(http))
    }
}
