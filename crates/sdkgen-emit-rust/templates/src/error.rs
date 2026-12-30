{{ header }}
//! The error type of every SDK call, and its classification.

use std::fmt;
use std::time::Duration;

use serde_json::Value;

pub(crate) type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Statuses that can succeed when the same call is repeated unchanged.
pub(crate) const RETRYABLE_STATUS: [u16; {{ http.retry_statuses | length }}] = [{{ http.retry_statuses | join(", ") }}];

/// Everything an SDK call can fail with.
///
/// Match on the variant for details, or use [`Error::kind`] and [`Error::is_retryable`] to decide what to do
/// without matching status codes yourself.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The arguments were rejected on the client. Nothing was sent.
    Validation(String),
    /// The API answered with a non-2xx status.
    Api(Box<ApiError>),
    /// No usable response: DNS, socket or TLS failure.
    Connection(BoxError),
    /// An attempt took longer than the timeout. Use [`Error::idempotency_key`] to repeat the call.
    Timeout(Timeout),
    /// The API is still working on an earlier request with this idempotency key, so nobody knows yet whether the call
    /// went through. It is not a refusal: a new call without the key can apply the change twice. Repeat the call with
    /// `.idempotency_key(..)` and this key to get the outcome.
    OutcomeUnknown {
        /// The key to repeat the call with.
        idempotency_key: String,
        /// The API's last answer.
        source: Box<ApiError>,
    },
    /// The API answered 2xx, but the body is not what this version of the SDK expects.
    Decode(BoxError),
    /// A webhook signature is missing, malformed, too old or does not match the payload and secret.
    WebhookSignature(String),
}

/// The timeout an attempt ran into. It reads as a [`Duration`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Timeout {
    /// The timeout of the attempt.
    pub duration: Duration,
    /// The idempotency key the call was sent with, if any.
    pub idempotency_key: Option<String>,
}

impl std::ops::Deref for Timeout {
    type Target = Duration;

    fn deref(&self) -> &Duration {
        &self.duration
    }
}

/// The source of an [`Error::Connection`] of a call that was sent with an idempotency key.
#[derive(Debug)]
pub(crate) struct KeyedFailure {
    pub(crate) message: String,
    pub(crate) idempotency_key: String,
}

impl fmt::Display for KeyedFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for KeyedFailure {}

/// A non-2xx answer of the API: `{ "error": { "type", "code", "message", "param", "request_id" } }`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ApiError {
    /// HTTP status.
    pub status: u16,
    /// Human-readable message.
    pub message: String,
    /// Error category from `error.type` (`invalid_request`, `card_error`, ...).
    pub r#type: Option<String>,
    /// Machine-readable reason from `error.code` (`card_declined`, ...). Older answers carry it in
    /// `error.details.code` or a bare `{ code }`; those are read too.
    pub error_code: Option<String>,
    /// Request field the error is about, from `error.param`.
    pub param: Option<String>,
    /// `error.details`, when present.
    pub details: Option<Value>,
    /// The whole response body, when it was JSON.
    pub body: Option<Value>,
    /// The request id (`error.request_id` or the `{{ http.request_id_header }}` header). Include it when you contact support.
    pub request_id: Option<String>,
    /// The `Retry-After` response header.
    pub retry_after: Option<Duration>,
}
{% if error_codes %}

/// Machine-readable error codes the API documents. Other codes can appear.
pub mod codes {
{% for c in error_codes %}
    /// `{{ c.value }}`.
    pub const {{ c.const }}: &str = {{ c.value | tojson }};
{% endfor %}
}
{% endif %}

/// A stable category for an [`Error`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Arguments rejected on the client before any request was sent.
    Validation,
    /// The API rejected the request as malformed or semantically invalid (400, 422 and other 4xx).
    InvalidRequest,
    /// Missing, invalid or expired API key (401).
    Authentication,
    /// The key is valid but may not do this (403).
    Permission,
    /// The resource does not exist (404).
    NotFound,
    /// The resource state forbids the operation (409).
    Conflict,
    /// Rate limit exceeded (429).
    RateLimited,
    /// The API failed (5xx).
    Server,
    /// No usable response: DNS, socket or TLS.
    Network,
    /// An attempt exceeded the timeout.
    Timeout,
    /// A request with the same idempotency key is still running. Repeat the call with that key only.
    OutcomeUnknown,
    /// A 2xx body that this version of the SDK cannot read.
    ResponseMismatch,
    /// A webhook signature that does not verify.
    WebhookSignature,
    /// Anything else.
    Unknown,
}

impl Error {
    pub(crate) fn validation(message: impl Into<String>) -> Self {
        Error::Validation(message.into())
    }

    pub(crate) fn decode(source: impl Into<BoxError>) -> Self {
        Error::Decode(source.into())
    }

    /// The stable category of this error.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Error::Validation(_) => ErrorKind::Validation,
            Error::Api(api) => api.kind(),
            Error::Connection(_) => ErrorKind::Network,
            Error::Timeout(_) => ErrorKind::Timeout,
            Error::OutcomeUnknown { .. } => ErrorKind::OutcomeUnknown,
            Error::Decode(_) => ErrorKind::ResponseMismatch,
            Error::WebhookSignature(_) => ErrorKind::WebhookSignature,
        }
    }

    /// Whether repeating the same call unchanged can succeed.
    pub fn is_retryable(&self) -> bool {
        match self {
            Error::Api(api) => RETRYABLE_STATUS.contains(&api.status),
            Error::Connection(_) | Error::Timeout(_) => true,
            Error::Validation(_)
            | Error::OutcomeUnknown { .. }
            | Error::Decode(_)
            | Error::WebhookSignature(_) => false,
        }
    }

    /// The idempotency key of a call that ended without an answer (timeout, connection failure, unknown outcome). The API
    /// may have applied the call: repeat it with `.idempotency_key(..)` and this key, so it is not applied twice.
    pub fn idempotency_key(&self) -> Option<&str> {
        match self {
            Error::Timeout(timeout) => timeout.idempotency_key.as_deref(),
            Error::Connection(source) => source.downcast_ref::<KeyedFailure>().map(|e| e.idempotency_key.as_str()),
            Error::OutcomeUnknown { idempotency_key, .. } => Some(idempotency_key),
            _ => None,
        }
    }

    /// The API error, when the API answered with a non-2xx status.
    pub fn as_api(&self) -> Option<&ApiError> {
        match self {
            Error::Api(api) => Some(api),
            _ => None,
        }
    }

    /// HTTP status, for API errors.
    pub fn status(&self) -> Option<u16> {
        self.as_api().map(|api| api.status)
    }

    /// Machine-readable reason, when the API sent one.
    pub fn error_code(&self) -> Option<&str> {
        self.as_api().and_then(|api| api.error_code.as_deref())
    }

    /// The request id of the failed request, for API errors.
    pub fn request_id(&self) -> Option<&str> {
        self.as_api().and_then(|api| api.request_id.as_deref())
    }
}

impl ApiError {
    /// The stable category of this answer.
    pub fn kind(&self) -> ErrorKind {
        match self.status {
            401 => ErrorKind::Authentication,
            403 => ErrorKind::Permission,
            404 => ErrorKind::NotFound,
            409 => ErrorKind::Conflict,
            429 => ErrorKind::RateLimited,
            500..=599 => ErrorKind::Server,
            400..=499 => ErrorKind::InvalidRequest,
            _ => ErrorKind::Unknown,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Validation(message) => write!(f, "invalid arguments: {message}"),
            Error::Api(api) => api.fmt(f),
            Error::Connection(source) => write!(f, "connection failed: {source}"),
            Error::Timeout(timeout) => write!(f, "request timed out after {}ms", timeout.as_millis()),
            Error::OutcomeUnknown { idempotency_key, .. } => write!(
                f,
                "the outcome is not known yet: a request with idempotency key {idempotency_key} is still running; \
                 repeat the call with the same key"
            ),
            Error::Decode(source) => write!(f, "unexpected response body: {source}"),
            Error::WebhookSignature(message) => write!(f, "webhook signature: {message}"),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({}", self.message, self.status)?;
        if let Some(code) = &self.error_code {
            write!(f, ", {code}")?;
        }
        if let Some(id) = &self.request_id {
            write!(f, ", request {id}")?;
        }
        f.write_str(")")
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Connection(source) | Error::Decode(source) => Some(source.as_ref()),
            Error::OutcomeUnknown { source, .. } => Some(source.as_ref()),
            _ => None,
        }
    }
}

impl std::error::Error for ApiError {}

impl From<ApiError> for Error {
    fn from(api: ApiError) -> Self {
        Error::Api(Box::new(api))
    }
}
