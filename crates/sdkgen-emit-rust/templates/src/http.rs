{{ header }}
//! The HTTP layer: one request description, the retry loop, pagination and the mapping of replies to results.

use std::collections::VecDeque;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::future::{Future, IntoFuture};
use std::hash::{BuildHasher, Hasher};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::error::{ApiError, Error, KeyedFailure, RETRYABLE_STATUS, Timeout};
use crate::types::Page;

/// Longest wait between two attempts. A longer `Retry-After` is not waited for; the error is returned instead.
const MAX_BACKOFF: Duration = Duration::from_millis({{ http.max_backoff_ms }});
/// Timeout of each attempt when neither the call, the client nor the endpoint sets one.
const DEFAULT_TIMEOUT: Duration = Duration::from_millis({{ http.timeout_ms }});
/// `error.code` of the 409 that says a request with the same idempotency key is still running.
const KEY_IN_USE: &str = {{ idempotency.in_use_code | tojson }};
const MAX_IDEMPOTENCY_KEY_LENGTH: usize = 255;
/// How much of a non-JSON error body ends up in the error message.
const MAX_ERROR_SNIPPET: usize = 200;

/// Everything except the characters `encodeURIComponent` leaves alone in a path segment.
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // An API may use only some methods.
pub(crate) enum Method {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl Method {
    fn as_str(self) -> &'static str {
        match self {
            Method::Get => "GET",
            Method::Post => "POST",
            Method::Put => "PUT",
            Method::Patch => "PATCH",
            Method::Delete => "DELETE",
        }
    }

    fn to_reqwest(self) -> reqwest::Method {
        match self {
            Method::Get => reqwest::Method::GET,
            Method::Post => reqwest::Method::POST,
            Method::Put => reqwest::Method::PUT,
            Method::Patch => reqwest::Method::PATCH,
            Method::Delete => reqwest::Method::DELETE,
        }
    }

    /// Repeating these never changes the outcome beyond the first success (RFC 9110).
    fn is_safe_to_repeat(self) -> bool {
        matches!(self, Method::Get | Method::Put | Method::Delete)
    }
}

/// One API request. Building never fails: the first problem is kept and returned when the call is awaited.
#[derive(Clone)]
pub(crate) struct Request {
    method: Method,
    path: String,
    query: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    idempotent: bool,
    retry: bool,
    timeout: Option<Duration>,
    error: Option<Arc<str>>,
}

impl Request {
    /// `segments` are the path segments, for example `["v1", "payments", id, "confirm"]`. Each one is trimmed,
    /// must not be empty and is percent-encoded, so ids can never change the route.
    pub(crate) fn new(method: Method, segments: &[&str]) -> Self {
        let mut path = String::new();
        let mut error = None;
        for segment in segments {
            let segment = segment.trim();
            if segment.is_empty() && error.is_none() {
                error = Some(Arc::from("an id argument is empty"));
            }
            path.push('/');
            path.extend(utf8_percent_encode(segment, PATH_SEGMENT));
        }
        Request { method, path, query: Vec::new(), body: None, idempotent: false, retry: true, timeout: None, error }
    }

    #[allow(dead_code)]
    pub(crate) fn get(segments: &[&str]) -> Self {
        Self::new(Method::Get, segments)
    }

    #[allow(dead_code)]
    pub(crate) fn post(segments: &[&str]) -> Self {
        Self::new(Method::Post, segments)
    }

    #[allow(dead_code)]
    pub(crate) fn put(segments: &[&str]) -> Self {
        Self::new(Method::Put, segments)
    }

    #[allow(dead_code)]
    pub(crate) fn patch(segments: &[&str]) -> Self {
        Self::new(Method::Patch, segments)
    }

    #[allow(dead_code)]
    pub(crate) fn delete(segments: &[&str]) -> Self {
        Self::new(Method::Delete, segments)
    }

    /// Adds every field of `params` as a query parameter. `params` must serialize to a flat object; arrays repeat
    /// the key. Only absent values are left out: `false` is a filter of its own.
    pub(crate) fn query<T: Serialize + ?Sized>(mut self, params: &T) -> Self {
        let fields = match serde_json::to_value(params) {
            Ok(Value::Object(fields)) => fields,
            Ok(Value::Null) => return self,
            Ok(_) => return self.fail("query parameters must be an object".into()),
            Err(error) => return self.fail(format!("query parameters: {error}")),
        };
        for (key, value) in fields {
            self = self.query_value(&key, value);
        }
        self
    }

    /// Adds one query parameter when it has a value.
    pub(crate) fn query_field<T: Serialize>(self, key: &str, value: Option<&T>) -> Self {
        match value.map(serde_json::to_value) {
            None => self,
            Some(Ok(value)) => self.query_value(key, value),
            Some(Err(error)) => self.fail(format!("query parameter `{key}`: {error}")),
        }
    }

    fn query_value(mut self, key: &str, value: Value) -> Self {
        match value {
            Value::Null => {}
            Value::Bool(flag) => self.query.push((key.to_owned(), flag.to_string())),
            Value::Number(number) => self.query.push((key.to_owned(), number.to_string())),
            Value::String(text) => self.query.push((key.to_owned(), text)),
            Value::Array(items) => {
                for item in items {
                    self = self.query_value(key, item);
                }
            }
            Value::Object(_) => return self.fail(format!("query parameter `{key}` must be a plain value")),
        }
        self
    }

    /// Checks the `pattern` rules of the arguments, so a value that breaks one is never sent.
    #[allow(dead_code)]
    pub(crate) fn check(self, check: impl FnOnce(&mut Vec<String>)) -> Self {
        let mut issues = Vec::new();
        check(&mut issues);
        if issues.is_empty() { self } else { self.fail(issues.join("; ")) }
    }

    /// Sets the JSON body.
    pub(crate) fn json<T: Serialize + ?Sized>(mut self, body: &T) -> Self {
        match serde_json::to_vec(body) {
            Ok(bytes) => self.body = Some(bytes),
            Err(error) => return self.fail(format!("request body: {error}")),
        }
        self
    }

    /// The API honors `{{ http.idempotency_header }}` here.
{% if idempotency.auto %}
    /// Without a caller key the SDK creates one, and the call is retried with it.
{% endif %}
    pub(crate) fn idempotent(mut self) -> Self {
        self.idempotent = true;
        self
    }

    /// Never retried, even when the method is safe to repeat.
    pub(crate) fn no_retry(mut self) -> Self {
        self.retry = false;
        self
    }

    /// Timeout of an endpoint that needs another one than the SDK default. A timeout set by the caller wins.
    #[allow(dead_code)]
    pub(crate) fn timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout = Some(Duration::from_millis(timeout_ms));
        self
    }

    fn fail(mut self, message: String) -> Self {
        self.error.get_or_insert_with(|| Arc::from(message));
        self
    }

    fn set_page(&mut self, page: u64) {
        self.query.retain(|(key, _)| key != "page");
        self.query.push(("page".to_owned(), page.to_string()));
    }
}

#[derive(Default, Clone)]
struct CallOptions {
    timeout: Option<Duration>,
    max_retries: Option<u32>,
    idempotency_key: Option<String>,
    headers: Vec<(String, String)>,
}

pub(crate) struct Config {
    pub(crate) api_key: String,
    pub(crate) base_url: String,
    pub(crate) timeout: Option<Duration>,
    pub(crate) max_retries: u32,
    pub(crate) retry_delay: Duration,
{% if api_version.header %}
    pub(crate) api_version: String,
{% endif %}
    pub(crate) default_headers: Vec<(String, String)>,
}

struct Inner {
    http: reqwest::Client,
    authorization: reqwest::header::HeaderValue,
    config: Config,
}

/// Cheap to clone: every clone shares one connection pool.
#[derive(Clone)]
pub struct HttpClient {
    inner: Arc<Inner>,
}

impl fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpClient").field("base_url", &self.inner.config.base_url).finish_non_exhaustive()
    }
}

/// The HTTP exchange of a successful call, from [`Call::with_response`].
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Response<T> {
    /// The parsed result.
    pub data: T,
    /// HTTP status.
    pub status: u16,
    /// Response headers.
    pub headers: reqwest::header::HeaderMap,
    /// The `{{ http.request_id_header }}` response header.
    pub request_id: Option<String>,
}

struct Reply {
    status: u16,
    reason: Option<&'static str>,
    headers: reqwest::header::HeaderMap,
    request_id: Option<String>,
    retry_after: Option<Duration>,
    body: Vec<u8>,
}

impl HttpClient {
    pub(crate) fn new(config: Config) -> Result<Self, Error> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("{{ user_agent }}/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|error| Error::Connection(describe(&error).into()))?;
        let mut authorization = reqwest::header::HeaderValue::from_str(&format!("{{ auth_prefix }}{}", config.api_key))
            .map_err(|_| Error::validation("the API key contains characters that are not allowed in a header"))?;
        authorization.set_sensitive(true);
        Ok(HttpClient { inner: Arc::new(Inner { http, authorization, config }) })
    }

    pub(crate) fn api_key(&self) -> &str {
        &self.inner.config.api_key
    }

    async fn send(&self, request: &Request, options: &CallOptions) -> Result<Reply, Error> {
        if let Some(error) = &request.error {
            return Err(Error::validation(error.to_string()));
        }
        if let Some(key) = &options.idempotency_key {
            validate_idempotency_key(key)?;
        }
        // One key for every attempt, so a retried call is applied once.
{% if idempotency.auto %}
        let idempotency_key = options.idempotency_key.clone().or_else(|| request.idempotent.then(new_idempotency_key));
{% else %}
        let idempotency_key = options.idempotency_key.clone();
{% endif %}

        let config = &self.inner.config;
        let url = format!("{}{}", config.base_url.trim_end_matches('/'), request.path);
        let timeout = options.timeout.or(config.timeout).or(request.timeout).unwrap_or(DEFAULT_TIMEOUT);
        let can_retry =
            request.retry && (request.method.is_safe_to_repeat() || (request.idempotent && idempotency_key.is_some()));
        let max_retries = if can_retry { options.max_retries.unwrap_or(config.max_retries) } else { 0 };

        let mut attempt: u32 = 0;
        loop {
            let wait = match self.attempt(&url, request, options, idempotency_key.as_deref(), timeout).await {
                Ok(reply) => {
                    let key_in_use = idempotency_key.is_some() && is_key_in_use(&reply);
                    let finish = |reply| match idempotency_key.clone() {
                        Some(idempotency_key) if key_in_use => {
                            Err(Error::OutcomeUnknown { idempotency_key, source: Box::new(api_error(reply)) })
                        }
                        _ => finish(reply),
                    };
                    let retry = (key_in_use || RETRYABLE_STATUS.contains(&reply.status)) && attempt < max_retries;
                    match reply.retry_after {
                        // The server asked for more patience than a retry loop should have: report it instead.
                        Some(retry_after) if retry_after > MAX_BACKOFF => return finish(reply),
                        Some(retry_after) if retry => retry_after,
                        None if retry => backoff(config.retry_delay, attempt),
                        _ => return finish(reply),
                    }
                }
                Err(failure) if attempt >= max_retries => return Err(failure),
                Err(_) => backoff(config.retry_delay, attempt),
            };
            tokio::time::sleep(wait).await;
            attempt += 1;
        }
    }

    async fn attempt(
        &self,
        url: &str,
        request: &Request,
        options: &CallOptions,
        idempotency_key: Option<&str>,
        timeout: Duration,
    ) -> Result<Reply, Error> {
        let config = &self.inner.config;
        let mut builder = self.inner.http.request(request.method.to_reqwest(), url).timeout(timeout);
        for (name, value) in config.default_headers.iter().chain(options.headers.iter()) {
            builder = builder.header(name, value);
        }
        builder = builder
            .header({{ auth_header_rs }}, self.inner.authorization.clone())
            .header(reqwest::header::ACCEPT, "application/json");
{% if api_version.header %}
        builder = builder.header({{ api_version.header | tojson }}, &config.api_version);
{% endif %}
        if !request.query.is_empty() {
            builder = builder.query(&request.query);
        }
        if let Some(body) = &request.body {
            builder = builder.header(reqwest::header::CONTENT_TYPE, "application/json").body(body.clone());
        }
        if let Some(key) = idempotency_key {
            builder = builder.header({{ http.idempotency_header | tojson }}, key);
        }

        let failure = |error: reqwest::Error| {
            let idempotency_key = idempotency_key.map(str::to_owned);
            if error.is_timeout() {
                return Error::Timeout(Timeout { duration: timeout, idempotency_key });
            }
            let message = describe(&error);
            Error::Connection(match idempotency_key {
                Some(idempotency_key) => Box::new(KeyedFailure { message, idempotency_key }),
                None => message.into(),
            })
        };

        let response = builder.send().await.map_err(failure)?;
        let status = response.status();
        let headers = response.headers().clone();
        let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
        let request_id = header({{ http.request_id_header | tojson }});
        let retry_after = header("retry-after").and_then(|value| parse_retry_after(&value));
        let body = response.bytes().await.map_err(failure)?.to_vec();

        Ok(Reply { status: status.as_u16(), reason: status.canonical_reason(), headers, request_id, retry_after, body })
    }
}

/// A new idempotency key: `{{ idempotency.key_prefix }}` and a random UUID.
pub fn new_idempotency_key() -> String {
    format!("{{ idempotency.key_prefix }}{}", uuid::Uuid::new_v4())
}

/// The key is sent as a header, 1 to 255 printable ASCII characters.
fn validate_idempotency_key(key: &str) -> Result<(), Error> {
    if key.is_empty() || key.chars().count() > MAX_IDEMPOTENCY_KEY_LENGTH {
        return Err(Error::validation("idempotency_key must be 1 to 255 characters"));
    }
    if !key.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ') || key.trim() != key {
        return Err(Error::validation("idempotency_key must be printable ASCII without leading or trailing spaces"));
    }
    Ok(())
}

/// `Retry-After` in seconds.
fn parse_retry_after(value: &str) -> Option<Duration> {
    let seconds: f64 = value.trim().parse().ok()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| Duration::from_secs_f64(seconds))
}

/// `retry_delay * 2^attempt` plus up to one `retry_delay` of jitter, capped.
fn backoff(retry_delay: Duration, attempt: u32) -> Duration {
    let exponential = retry_delay.saturating_mul(2u32.saturating_pow(attempt));
    // A fresh `RandomState` is seeded randomly, which is all the jitter needs.
    let random = RandomState::new().build_hasher().finish() % 1000;
    let jitter = retry_delay.mul_f64(random as f64 / 1000.0);
    exponential.saturating_add(jitter).min(MAX_BACKOFF)
}

/// The error and its causes on one line. The request never carries the key in its URL, so this is safe to show.
fn describe(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

fn finish(reply: Reply) -> Result<Reply, Error> {
    if (200..300).contains(&reply.status) {
        return Ok(reply);
    }
    Err(api_error(reply).into())
}

/// Whether the API refused the call because a request with the same idempotency key is still running.
fn is_key_in_use(reply: &Reply) -> bool {
    reply.status == 409
        && serde_json::from_slice(&reply.body)
            .is_ok_and(|body: Value| error_code(&body).as_deref() == Some(KEY_IN_USE))
}

/// The machine-readable reason: `error.code`, or its place in the older shapes.
fn error_code(body: &Value) -> Option<String> {
    let error = body.get("error");
    [error.and_then(|e| e.get("code")), error.and_then(|e| e.get("details")?.get("code")), body.get("code")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find(|code| !code.is_empty())
        .map(str::to_owned)
}

fn api_error(reply: Reply) -> ApiError {
    let fallback = || reply.reason.unwrap_or("Request failed").to_owned();
    let Ok(body) = serde_json::from_slice::<Value>(&reply.body) else {
        let text = String::from_utf8_lossy(&reply.body);
        let snippet: String = text.trim().chars().take(MAX_ERROR_SNIPPET).collect();
        return ApiError {
            status: reply.status,
            message: if snippet.is_empty() { fallback() } else { snippet },
            r#type: None,
            error_code: None,
            param: None,
            details: None,
            body: None,
            request_id: reply.request_id,
            retry_after: reply.retry_after,
        };
    };

    let text = |value: Option<&Value>| value.and_then(Value::as_str).filter(|text| !text.is_empty()).map(str::to_owned);
    // `error` is an object in the error envelope, and a plain string in some older answers.
    let envelope = body.get("error").filter(|error| error.is_object());
    let details = envelope.and_then(|error| error.get("details")).filter(|details| !details.is_null());
    let error_code = error_code(&body);
    let param = text(envelope.and_then(|e| e.get("param")))
        .or_else(|| text(details.and_then(|d| d.get("field"))))
        .or_else(|| text(body.get("field")));
    let message = text(envelope.and_then(|error| error.get("message")))
        .or_else(|| text(body.get("message")))
        .or_else(|| text(body.get("error")))
        .or_else(|| error_code.clone())
        .unwrap_or_else(fallback);

    ApiError {
        status: reply.status,
        message,
        r#type: text(envelope.and_then(|e| e.get("type"))),
        error_code,
        param,
        details: details.cloned(),
        request_id: text(envelope.and_then(|e| e.get("request_id"))).or(reply.request_id),
        retry_after: reply.retry_after,
        body: Some(body),
    }
}

{% if data_field %}
fn decode_data<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    let mut value: Value = serde_json::from_slice(body).map_err(Error::decode)?;
    let data = value.get_mut({{ data_field | tojson }}).map(Value::take).unwrap_or(Value::Null);
    serde_json::from_value(data).map_err(Error::decode)
}
{% else %}
fn decode_data<T: DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(Error::decode)
}
{% endif %}

fn decode_page<T: DeserializeOwned>(body: &[u8]) -> Result<Page<T>, Error> {
    serde_json::from_slice(body).map_err(Error::decode)
}

fn decode_empty(_body: &[u8]) -> Result<(), Error> {
    Ok(())
}

/// An API call that has not been sent yet. `.await` it to send it.
///
/// The methods on this type change this one call: timeout, retries, idempotency key, extra headers.
#[must_use = "a call does nothing until it is awaited"]
pub struct Call<T> {
    http: HttpClient,
    request: Request,
    options: CallOptions,
    decode: fn(&[u8]) -> Result<T, Error>,
}

impl<T> Call<T> {
    /// A call that returns the payload of the response envelope.
    pub(crate) fn data(http: &HttpClient, request: Request) -> Self
    where
        T: DeserializeOwned,
    {
        Call { http: http.clone(), request, options: CallOptions::default(), decode: decode_data::<T> }
    }

    /// Timeout of each attempt of this call, instead of the client setting.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.options.timeout = Some(timeout);
        self
    }

    /// Retry budget of this call, instead of the client setting. `0` sends the request once.
    pub fn max_retries(mut self, max_retries: u32) -> Self {
        self.options.max_retries = Some(max_retries);
        self
    }

    /// Sends this `{{ http.idempotency_header }}` (1 to 255 characters) instead of a generated one.
    pub fn idempotency_key(mut self, key: impl Into<String>) -> Self {
        self.options.idempotency_key = Some(key.into());
        self
    }

    /// Adds a header to this call.
    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.options.headers.push((name.into(), value.into()));
        self
    }

    /// Sends the call and returns the result together with the HTTP status, headers and request id.
    pub async fn with_response(self) -> Result<Response<T>, Error> {
        let reply = self.http.send(&self.request, &self.options).await?;
        let data = (self.decode)(&reply.body)?;
        Ok(Response { data, status: reply.status, headers: reply.headers, request_id: reply.request_id })
    }
}

impl<T: DeserializeOwned + Send + 'static> Call<Page<T>> {
    /// A call that returns one page of a list endpoint.
    pub(crate) fn page(http: &HttpClient, request: Request) -> Self {
        Call { http: http.clone(), request, options: CallOptions::default(), decode: decode_page::<T> }
    }

    /// Walks every item of every page, fetching the next page when the current one is used up.
    ///
    /// ```ignore
    /// let mut items = client.things().list(ListThingsParams::new()).paginate();
    /// while let Some(item) = items.next().await {
    ///     let item = item?;
    /// }
    /// ```
    pub fn paginate(self) -> Paginator<T> {
        Paginator { call: Some(self), buffer: VecDeque::new(), done: false }
    }
}

impl Call<()> {
    /// A call whose response carries nothing worth returning.
    pub(crate) fn empty(http: &HttpClient, request: Request) -> Self {
        Call { http: http.clone(), request, options: CallOptions::default(), decode: decode_empty }
    }
}

impl<T: Send + 'static> IntoFuture for Call<T> {
    type Output = Result<T, Error>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move {
            let reply = self.http.send(&self.request, &self.options).await?;
            (self.decode)(&reply.body)
        })
    }
}

/// Every item of a list, page by page. Get it with [`Call::paginate`].
pub struct Paginator<T> {
    call: Option<Call<Page<T>>>,
    buffer: VecDeque<T>,
    done: bool,
}

impl<T: DeserializeOwned + Send + 'static> Paginator<T> {
    /// The next item, fetching the next page when needed. `None` after the last item.
    pub async fn next(&mut self) -> Option<Result<T, Error>> {
        loop {
            if let Some(item) = self.buffer.pop_front() {
                return Some(Ok(item));
            }
            if self.done {
                return None;
            }
            let call = self.call.as_mut()?;
            let reply = match call.http.send(&call.request, &call.options).await {
                Ok(reply) => reply,
                Err(error) => {
                    self.done = true;
                    return Some(Err(error));
                }
            };
            let page = match decode_page::<T>(&reply.body) {
                Ok(page) => page,
                Err(error) => {
                    self.done = true;
                    return Some(Err(error));
                }
            };
            if page.data.is_empty() || !page.has_next() {
                self.done = true;
            } else {
                call.request.set_page(page.page + 1);
            }
            self.buffer.extend(page.data);
        }
    }

    /// Every remaining item in one vector. Prefer [`next`](Self::next) for large lists.
    pub async fn collect(mut self) -> Result<Vec<T>, Error> {
        let mut items = Vec::new();
        while let Some(item) = self.next().await {
            items.push(item?);
        }
        Ok(items)
    }
}

// Bodies can hold card data, so only the route is shown.
impl<T> fmt::Debug for Call<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Call")
            .field("method", &self.request.method.as_str())
            .field("path", &self.request.path)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_built_from_encoded_segments() {
        let request = Request::post(&["v1", "payments", " pmt_1 ", "confirm"]);
        assert_eq!(request.path, "/v1/payments/pmt_1/confirm");
        assert!(request.error.is_none());
        let request = Request::get(&["v1", "payments", "../customers?x=1#y z"]);
        assert_eq!(request.path, "/v1/payments/..%2Fcustomers%3Fx%3D1%23y%20z");
        assert!(Request::get(&["v1", "payments", "  "]).error.is_some());
    }

    #[test]
    fn query_leaves_out_absent_values_only_and_repeats_arrays() {
        let request = Request::get(&["v1", "things"])
            .query(&serde_json::json!({ "page": 2, "limit": null, "flag": true, "off": false, "ids": ["a", "b"] }))
            .query_field("account_id", Some(&"acc_1"))
            .query_field::<String>("skipped", None);
        let mut query = request.query.clone();
        query.sort();
        let expected: Vec<(String, String)> =
            [("account_id", "acc_1"), ("flag", "true"), ("ids", "a"), ("ids", "b"), ("off", "false"), ("page", "2")]
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect();
        assert_eq!(query, expected);
    }

    #[test]
    fn idempotency_keys_are_checked_and_generated() {
        assert!(validate_idempotency_key("order-1042").is_ok());
        assert!(validate_idempotency_key(&"k".repeat(256)).is_err());
        assert!(validate_idempotency_key(" padded").is_err());
        assert!(new_idempotency_key().starts_with("{{ idempotency.key_prefix }}"));
        assert_ne!(new_idempotency_key(), new_idempotency_key());
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let delay = Duration::from_millis(500);
        assert!(backoff(delay, 0) >= delay && backoff(delay, 0) < delay * 2);
        assert_eq!(backoff(delay, 10), MAX_BACKOFF);
    }
}
