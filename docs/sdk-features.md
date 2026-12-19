# What the generated SDKs contain

Both emitters produce the same feature set, written the way each language expects. Everything below is covered by
`tests/e2e` (21 tests per language against a local HTTP server).

| Feature | TypeScript | Rust |
| --- | --- | --- |
| Client per key kind | `new AcmeClient({ apiKey })`, `AcmePublicClient` | `Client::new(key)`, `Client::builder(key)` |
| Key from env | `new AcmeClient()` reads `ACME_API_KEY` | `Client::from_env()` reads `ACME_API_KEY` |
| Wrong key kind | Error before any request (`pk_` given to the secret client) | `Error::Validation` from `build()` |
| Secret key in a browser | Refused unless `dangerouslyAllowBrowser: true` | n/a |
| Typed params | Validated with zod before sending | Builder structs: `CreateChargeParams::new(500, Currency::Usd).capture(false)` |
| Typed responses | zod-parsed, unknown keys kept | serde structs, `#[non_exhaustive]`, unknown enum values become `Unknown` |
| Explicit `null` | `description: null` | `.description(None)` sends `null`; unset fields are left out |
| Unions | `z.discriminatedUnion` | `enum` with `#[serde(tag = "...")]` |
| Typed errors | `AcmeNotFoundError`, `AcmeRateLimitError`, ... all extend `AcmeApiError` | `Error::Api(ApiError)` + `error.kind()` (`NotFound`, `RateLimited`, ...) |
| Error details | `status`, `errorCode`, `type`, `param`, `requestId`, `retryAfter`, `body` | same fields on `ApiError` |
| Error codes | `ErrorCode.CARD_DECLINED` | `codes::CARD_DECLINED` |
| Retries | 429/502/503/504 and network errors, exponential backoff with jitter, `Retry-After`, 8 s cap | same |
| Safe retries only | GET/HEAD/DELETE, and POST only with an idempotency key | same |
| Auto idempotency key | `acme_<uuid>` per call, reused across its retries | same |
| Caller key | `{ idempotencyKey: "order-42" }` | `.idempotency_key("order-42")` |
| Per-call overrides | `{ timeout, maxRetries, headers, signal }` | `.timeout(..)`, `.max_retries(..)`, `.header(..)` |
| API version | `Acme-Version` header on every request, overridable | same, `ClientBuilder::api_version` |
| Pagination | `for await (const x of client.charges.list())`, `.all()` | `.paginate()` with `next()` and `collect()` |
| One page | `await client.charges.list()` → `{ data, total, page, limit, pages }` | `Page<T>` |
| Raw response | `.withResponse()` → `{ data, response, requestId }`, `.asResponse()` | `.with_response()` → `Response { data, status, headers, request_id }` |
| Webhooks | `verifyWebhookSignature`, `constructWebhookEvent` | `webhooks::verify_signature`, `construct_event` |
| Webhook formats | `t=<unix>,v1=<hex>` with tolerance and several `v1` for rotation; legacy `sha256=<hex>` | same, constant-time compare |
| Build | ESM + CJS + types with Bun | `rustls` (default) or `native-tls` feature |

## Compared with today's hand-written SDKs

```
 hand-written today                      generated (new contract)
 ───────────────────────────────         ─────────────────────────────────────────
 numeric error codes                 ──► string codes + one error class per status
 POST never retried                  ──► POST retried with an auto idempotency key
 no version header                   ──► Hsrcpay-Version on every request
 webhook: sha256=<hex> of body       ──► t=..,v1=.. with tolerance and rotation (old format still accepted)
 page loops by hand                  ──► for await / paginate()
 response only                       ──► withResponse(): status, headers, request id
 one SDK edited by hand per language ──► every SDK from one spec, one command
```

What is the same: resource and method names (`payments.create`, `customers.addresses.list`), the secret and
publishable clients, retry statuses, 30 s timeout, 2 retries and the 8 s backoff cap.

## Known gaps

- Model names come from the spec's inline schemas. A few are long (`ConfirmPaymentParamsPaymentMethod1Data2Brand`);
  rename them in `models.rename` or give the schemas names in the backend's OpenAPI.
- Cursor pagination is not generated yet; offset pages (`page`, `limit`) are.
- Only TypeScript and Rust emitters exist. Python, Go, PHP and Java come after the code review.
