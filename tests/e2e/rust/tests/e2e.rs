//! End-to-end test of the generated Rust SDK: a real HTTP server on localhost, the real reqwest client, every
//! runtime feature.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use acme::card_lookups::{CreateCardLookupParams, CreateCardLookupParamsExpiry};
use acme::charges::{ChargeStatus, CreateChargeParams, ListChargesParams};
use acme::payment_methods::{CreatePaymentMethodParams, CreatePaymentMethodParamsCard};
use acme::{API_VERSION, Client, Currency, Error, ErrorKind, codes, webhooks};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Option<Value>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    fn query(&self, name: &str) -> Vec<&str> {
        self.query.iter().filter(|(k, _)| k == name).map(|(_, v)| v.as_str()).collect()
    }
}

struct Reply {
    status: u16,
    body: Option<Value>,
    headers: Vec<(&'static str, String)>,
    delay: Duration,
}

fn ok(data: Value) -> Reply {
    Reply { status: 200, body: Some(json!({ "data": data })), headers: Vec::new(), delay: Duration::ZERO }
}

fn status(status: u16, body: Value) -> Reply {
    Reply { status, body: Some(body), headers: Vec::new(), delay: Duration::ZERO }
}

fn key_in_use() -> Reply {
    status(409, json!({ "error": { "type": "conflict", "code": "idempotency_key_in_use", "message": "still running" } }))
}

fn charge(id: &str) -> Value {
    json!({ "id": id, "amount": 100, "currency": "USD", "status": "succeeded", "created_at": "2026-12-19T00:00:00Z" })
}

#[derive(Default)]
struct State {
    seen: Vec<Seen>,
    replies: Vec<Reply>,
}

/// A one-connection-per-request HTTP/1.1 server that records requests and answers from a queue.
struct Server {
    url: String,
    state: Arc<Mutex<State>>,
}

impl Server {
    async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State { seen: Vec::new(), replies }));
        let shared = state.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let state = shared.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let header_end = loop {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break i;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
                    let mut lines = head.split("\r\n");
                    let mut first = lines.next().unwrap().split(' ');
                    let method = first.next().unwrap().to_owned();
                    let target = first.next().unwrap().to_owned();
                    let headers: Vec<(String, String)> = lines
                        .filter_map(|l| l.split_once(':'))
                        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
                        .collect();
                    let length: usize = headers
                        .iter()
                        .find(|(k, _)| k == "content-length")
                        .and_then(|(_, v)| v.parse().ok())
                        .unwrap_or(0);
                    let mut body = buf[header_end + 4..].to_vec();
                    while body.len() < length {
                        let n = socket.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&chunk[..n]);
                    }
                    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                    let query = query
                        .split('&')
                        .filter(|p| !p.is_empty())
                        .map(|p| {
                            let (k, v) = p.split_once('=').unwrap_or((p, ""));
                            (decode(k), decode(v))
                        })
                        .collect();
                    let reply = {
                        let mut state = state.lock().unwrap();
                        state.seen.push(Seen {
                            method,
                            path: path.to_owned(),
                            query,
                            headers,
                            body: (!body.is_empty()).then(|| serde_json::from_slice(&body).unwrap()),
                        });
                        let n = state.seen.len();
                        let mut reply = if state.replies.is_empty() {
                            status(500, json!({ "error": "no reply queued" }))
                        } else {
                            state.replies.remove(0)
                        };
                        reply.headers.push(("x-request-id", format!("req_{n}")));
                        reply
                    };
                    tokio::time::sleep(reply.delay).await;
                    let text = reply.body.map(|b| b.to_string()).unwrap_or_default();
                    let mut out = format!("HTTP/1.1 {} X\r\ncontent-length: {}\r\nconnection: close\r\n", reply.status, text.len());
                    if !text.is_empty() {
                        out.push_str("content-type: application/json\r\n");
                    }
                    for (k, v) in reply.headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    out.push_str(&text);
                    let _ = socket.write_all(out.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        Server { url, state }
    }

    fn seen(&self) -> Vec<Seen> {
        self.state.lock().unwrap().seen.clone()
    }

    fn client(&self) -> Client {
        Client::builder("sk_test_123").base_url(&self.url).retry_delay(Duration::from_millis(1)).build().unwrap()
    }
}

fn decode(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

#[tokio::test]
async fn sends_auth_version_and_user_agent_and_encodes_path_params() {
    let server = Server::start(vec![ok(charge("ch 1"))]).await;
    let result = server.client().charges().retrieve("ch 1").await.unwrap();
    assert_eq!(result.id, "ch 1");
    let seen = &server.seen()[0];
    assert_eq!(seen.method, "GET");
    assert_eq!(seen.path, "/v1/charges/ch%201");
    assert_eq!(seen.header("authorization"), Some("Bearer sk_test_123"));
    assert_eq!(seen.header("acme-version"), Some(API_VERSION));
    assert!(seen.header("user-agent").unwrap().starts_with("acme-rust/"));
}

#[tokio::test]
async fn splits_query_and_body_fields_and_sends_explicit_nulls() {
    let server = Server::start(vec![Reply { status: 201, ..ok(charge("ch_1")) }]).await;
    let params = CreateChargeParams::new(500, Currency::Usd).account_id("acc_1").description(None).capture(false);
    server.client().charges().create(params).await.unwrap();
    let seen = &server.seen()[0];
    assert_eq!(seen.method, "POST");
    assert_eq!(seen.query("account_id"), ["acc_1"]);
    assert_eq!(seen.body, Some(json!({ "amount": 500, "currency": "USD", "description": null, "capture": false })));
}

#[tokio::test]
async fn repeats_array_query_params_and_sends_false_flags() {
    let page = json!({ "data": [], "total": 0, "page": 1, "limit": 10, "pages": 0 });
    let server = Server::start(vec![status(200, page.clone()), status(200, page)]).await;
    let client = server.client();
    let statuses = vec![ChargeStatus::Succeeded, ChargeStatus::Failed];
    client.charges().list(ListChargesParams::new().status(statuses).include_deleted(false)).await.unwrap();
    client.charges().list(ListChargesParams::new().include_deleted(true).limit(10)).await.unwrap();
    let seen = server.seen();
    assert_eq!(seen[0].query("status"), ["succeeded", "failed"]);
    assert_eq!(seen[0].query("include_deleted"), ["false"]);
    assert!(seen[0].query("limit").is_empty());
    assert_eq!(seen[1].query("include_deleted"), ["true"]);
    assert_eq!(seen[1].query("limit"), ["10"]);
}

#[tokio::test]
async fn serializes_a_discriminated_union_body() {
    let method = json!({ "id": "pm_1", "type": "card" });
    let server = Server::start(vec![ok(method)]).await;
    let body = CreatePaymentMethodParams::Card(CreatePaymentMethodParamsCard::new("4242"));
    server.client().payment_methods().create(body).await.unwrap();
    assert_eq!(server.seen()[0].body, Some(json!({ "type": "card", "number": "4242" })));
}

#[tokio::test]
async fn refuses_text_that_breaks_a_pattern_without_showing_it() {
    let server = Server::start(vec![ok(json!({ "brand": "visa" }))]).await;
    let client = server.client();
    let card = "4242424242424242";
    let nested = CreateCardLookupParams::new("424242").expiry(CreateCardLookupParamsExpiry::new(card));
    let number = CreatePaymentMethodParamsCard::new(format!("{card} x"));
    let errors = [
        ("bin", client.card_lookups().create(CreateCardLookupParams::new(card)).await.unwrap_err()),
        ("bin", client.card_lookups().create(CreateCardLookupParams::new("123456\n")).await.unwrap_err()),
        ("expiry.month", client.card_lookups().create(nested).await.unwrap_err()),
        ("number", client.payment_methods().create(CreatePaymentMethodParams::Card(number)).await.unwrap_err()),
    ];
    for (field, error) in errors {
        assert_eq!(error.kind(), ErrorKind::Validation);
        assert!(error.to_string().contains(field), "{error}");
        assert!(!format!("{error} {error:?}").contains(card), "{error:?}");
    }
    assert!(server.seen().is_empty());

    let params = CreateCardLookupParams::new("42424242").expiry(CreateCardLookupParamsExpiry::new("12"));
    client.card_lookups().create(params).await.unwrap();
    assert_eq!(server.seen()[0].body, Some(json!({ "bin": "42424242", "expiry": { "month": "12" } })));
}

#[test]
fn reads_the_key_from_the_environment() {
    // SAFETY: no other test reads or writes this variable.
    unsafe { std::env::remove_var("ACME_API_KEY") };
    assert_eq!(Client::from_env().unwrap_err().kind(), ErrorKind::Validation);
    unsafe { std::env::set_var("ACME_API_KEY", "sk_test_env") };
    assert!(Client::from_env().is_ok());
}

#[tokio::test]
async fn rejects_a_key_of_the_wrong_kind_before_any_request() {
    let error = Client::new("pk_test_123").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Validation);
    assert!(error.to_string().contains("publishable"), "{error}");
}

#[tokio::test]
async fn creates_one_idempotency_key_and_reuses_it_on_retries() {
    let server = Server::start(vec![status(503, json!({})), ok(charge("ch_1"))]).await;
    server.client().charges().create(CreateChargeParams::new(1, Currency::Eur)).await.unwrap();
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    let key = seen[0].header("idempotency-key").unwrap();
    assert!(key.starts_with("acme_"), "{key}");
    assert_eq!(seen[1].header("idempotency-key"), Some(key));
}

#[tokio::test]
async fn sends_the_callers_idempotency_key() {
    let server = Server::start(vec![ok(charge("ch_1"))]).await;
    let call = server.client().charges().create(CreateChargeParams::new(1, Currency::Try));
    call.idempotency_key("order-42").await.unwrap();
    assert_eq!(server.seen()[0].header("idempotency-key"), Some("order-42"));
}

#[tokio::test]
async fn retries_a_key_that_is_still_in_use_with_the_same_key() {
    let server = Server::start(vec![key_in_use(), ok(charge("ch_1"))]).await;
    server.client().charges().create(CreateChargeParams::new(1, Currency::Eur)).await.unwrap();
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].header("idempotency-key"), seen[0].header("idempotency-key"));
}

#[tokio::test]
async fn reports_a_key_that_stays_in_use_as_an_unknown_outcome() {
    let server = Server::start(vec![key_in_use(), key_in_use(), key_in_use()]).await;
    let error = server.client().charges().create(CreateChargeParams::new(1, Currency::Eur)).await.unwrap_err();
    let seen = server.seen();
    assert_eq!(seen.len(), 3);
    assert_eq!(error.kind(), ErrorKind::OutcomeUnknown);
    assert!(!error.is_retryable());
    assert_eq!(error.status(), None);
    let Error::OutcomeUnknown { idempotency_key, source, .. } = error else { panic!("{error}") };
    assert_eq!(Some(idempotency_key.as_str()), seen[0].header("idempotency-key"));
    assert_eq!(source.status, 409);
}

#[tokio::test]
async fn uses_the_timeout_of_the_endpoint_unless_the_client_sets_one() {
    let slow = || Reply { delay: Duration::from_millis(1500), ..ok(charge("ch_1")) };
    let server = Server::start(vec![slow(), slow()]).await;
    let error = server.client().charges().capture("ch_1").await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Timeout);
    assert_eq!(error.idempotency_key(), server.seen()[0].header("idempotency-key"));
    let Error::Timeout(timeout) = &error else { panic!("{error}") };
    assert_eq!(timeout.as_millis(), 1000);
    let patient = Client::builder("sk_test_123").base_url(&server.url).timeout(Duration::from_secs(10)).build().unwrap();
    patient.charges().capture("ch_1").await.unwrap();
}

#[tokio::test]
async fn never_retries_an_operation_marked_not_retryable() {
    let server = Server::start(vec![status(503, json!({})), ok(charge("ch_1"))]).await;
    let error = server.client().charges().capture("ch_1").await.unwrap_err();
    assert_eq!(error.status(), Some(503));
    assert_eq!(server.seen().len(), 1);
}

#[tokio::test]
async fn honors_retry_after_and_max_retries() {
    let limited = || Reply { headers: vec![("retry-after", "0".into())], ..status(429, json!({})) };
    let server = Server::start(vec![limited(), ok(charge("ch_1")), limited()]).await;
    let client = server.client();
    client.charges().retrieve("ch_1").await.unwrap();
    let error = client.charges().retrieve("ch_1").max_retries(0).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::RateLimited);
    assert_eq!(error.as_api().unwrap().retry_after, Some(Duration::ZERO));
    assert_eq!(server.seen().len(), 3);
}

#[tokio::test]
async fn retries_network_failures_then_reports_them() {
    let client = Client::builder("sk_test_123")
        .base_url("http://127.0.0.1:9")
        .retry_delay(Duration::from_millis(1))
        .max_retries(1)
        .build()
        .unwrap();
    let error = client.charges().retrieve("ch_1").await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Network);
    assert!(error.is_retryable());
    assert_eq!(error.idempotency_key(), None);
    let call = client.charges().create(CreateChargeParams::new(1, Currency::Eur)).idempotency_key("order-42");
    assert_eq!(call.await.unwrap_err().idempotency_key(), Some("order-42"));
}

#[tokio::test]
async fn reads_typed_errors_from_the_error_envelope() {
    let body = json!({ "error": {
        "type": "invalid_request", "code": "resource_missing", "message": "No such charge", "param": "id", "request_id": "req_body"
    } });
    let server = Server::start(vec![status(404, body)]).await;
    let error = server.client().charges().retrieve("ch_x").await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(error.error_code(), Some(codes::RESOURCE_MISSING));
    assert_eq!(error.request_id(), Some("req_body"));
    let api = error.as_api().unwrap();
    assert_eq!(api.message, "No such charge");
    assert_eq!(api.param.as_deref(), Some("id"));
}

#[tokio::test]
async fn reads_the_legacy_error_envelope() {
    let server = Server::start(vec![status(500, json!({ "success": false, "message": "Boom" }))]).await;
    let error = server.client().charges().retrieve("ch_1").max_retries(0).await.unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Server);
    assert_eq!(error.as_api().unwrap().message, "Boom");
    assert_eq!(error.request_id(), Some("req_1"));
}

#[tokio::test]
async fn paginates_through_every_page() {
    let page = |n: u64, ids: &[&str]| {
        let data: Vec<Value> = ids.iter().map(|id| charge(id)).collect();
        status(200, json!({ "data": data, "total": 3, "page": n, "limit": 2, "pages": 2 }))
    };
    let server = Server::start(vec![page(1, &["a", "b"]), page(2, &["c"])]).await;
    let all = server.client().charges().list(ListChargesParams::new().limit(2)).paginate().collect().await.unwrap();
    let ids: Vec<&str> = all.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].query("page"), ["2"]);
    assert_eq!(seen[1].query("limit"), ["2"]);
}

#[tokio::test]
async fn returns_one_page_with_its_counters() {
    let body = json!({ "data": [charge("a")], "total": 7, "page": 1, "limit": 1, "pages": 7 });
    let server = Server::start(vec![status(200, body)]).await;
    let page = server.client().charges().list(ListChargesParams::new()).await.unwrap();
    assert_eq!(page.data.len(), 1);
    assert_eq!((page.total, page.pages), (7, 7));
}

#[tokio::test]
async fn returns_the_http_exchange_with_the_result() {
    let server = Server::start(vec![ok(charge("ch_1"))]).await;
    let response = server.client().charges().retrieve("ch_1").with_response().await.unwrap();
    assert_eq!(response.status, 200);
    assert_eq!(response.request_id.as_deref(), Some("req_1"));
    assert_eq!(response.data.id, "ch_1");
}

#[tokio::test]
async fn deletes_with_an_empty_response() {
    let server = Server::start(vec![Reply { status: 204, body: None, headers: Vec::new(), delay: Duration::ZERO }]).await;
    server.client().charges().delete("ch_1").await.unwrap();
    assert_eq!(server.seen()[0].method, "DELETE");
}

fn sign(secret: &str, payload: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(payload);
    mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

const BODY: &[u8] = br#"{"id":"evt_1","type":"charge.succeeded","data":{"id":"ch_1"}}"#;

fn timestamped(secret: &str, t: u64) -> String {
    let mut payload = format!("{t}.").into_bytes();
    payload.extend_from_slice(BODY);
    format!("t={t},v1={}", sign(secret, &payload))
}

#[test]
fn webhooks_accept_a_timestamped_signature_and_parse_the_event() {
    let header = timestamped("whsec_1", now());
    let event: webhooks::WebhookEvent = webhooks::construct_event(BODY, Some(&header), &["whsec_1"], None).unwrap();
    assert_eq!(event.id, "evt_1");
    assert_eq!(event.data["id"], "ch_1");
}

#[test]
fn webhooks_accept_any_secret_during_rotation() {
    let header = timestamped("whsec_new", now());
    webhooks::verify_signature(BODY, Some(&header), &["whsec_old", "whsec_new"], None).unwrap();
}

#[test]
fn webhooks_reject_stale_tampered_and_missing_signatures() {
    let stale = timestamped("whsec_1", now() - 3600);
    let tampered = timestamped("whsec_1", now());
    let checks = [
        webhooks::verify_signature(BODY, Some(&stale), &["whsec_1"], None),
        webhooks::verify_signature(b"{}", Some(&tampered), &["whsec_1"], None),
        webhooks::verify_signature(BODY, None, &["whsec_1"], None),
        webhooks::verify_signature(BODY, Some(&tampered), &["wrong"], None),
    ];
    for check in checks {
        assert_eq!(check.unwrap_err().kind(), ErrorKind::WebhookSignature);
    }
}

#[test]
fn webhooks_accept_the_legacy_hex_signature() {
    let header = format!("sha256={}", sign("whsec_1", BODY));
    webhooks::verify_signature(BODY, Some(&header), &["whsec_1"], None).unwrap();
}
