# What the generated SDKs contain

Every emitter produces the same feature set, written the way each language expects. Everything below is covered by
`tests/e2e`: each generated SDK is type-checked (tsc, clippy, mypy `--strict`, `go vet` + `gofmt`, PHPStan level max,
javac `-Xlint:all` with no warnings) and tested against the local mock server `tests/e2e/mock/server.py`
(TypeScript 27, Rust 25, Python 28, Go 27, PHP 28, Java 29 tests). `crates/sdkgen-cli/tests/emitters.rs` checks that
every emitter is deterministic and exposes the expected public surface.

| Feature | TypeScript | Rust |
| --- | --- | --- |
| Client per key kind | `new AcmeClient({ apiKey })`, `AcmePublicClient` | `Client::new(key)`, `Client::builder(key)` |
| Key from env | `new AcmeClient()` reads `ACME_API_KEY` | `Client::from_env()` reads `ACME_API_KEY` |
| Wrong key kind | Error before any request (`pk_` given to the secret client) | `Error::Validation` from `build()` |
| Secret key in a browser | Refused unless `dangerouslyAllowBrowser: true` | n/a |
| Typed params | Validated with zod before sending | Builder structs: `CreateChargeParams::new(500, Currency::Usd).capture(false)` |
| Text `pattern` rules | Checked before sending; the error names the field and the pattern, never the value | same, with `regex-lite` |
| Query flags | `false` is sent as `false`; only absent values are left out | same |
| Typed responses | zod-parsed, unknown keys kept | serde structs, `#[non_exhaustive]`, unknown enum values become `Unknown` |
| Explicit `null` | `description: null` | `.description(None)` sends `null`; unset fields are left out |
| Unions | `z.discriminatedUnion` | `enum` with `#[serde(tag = "...")]` |
| Typed errors | `AcmeNotFoundError`, `AcmeRateLimitError`, ... all extend `AcmeApiError` | `Error::Api(ApiError)` + `error.kind()` (`NotFound`, `RateLimited`, ...) |
| Error details | `status`, `errorCode`, `type`, `param`, `requestId`, `retryAfter`, `body` | same fields on `ApiError` |
| Error codes | `ErrorCode.CARD_DECLINED` | `codes::CARD_DECLINED` |
| Retries | 429/502/503/504 and network errors, exponential backoff with jitter, `Retry-After`, 8 s cap | same |
| Slow endpoints | own default timeout (`timeout_ms` of a method); a timeout set on the client or the call wins | same |
| Key still in use (409 `idempotency_key_in_use`) | retried with the same key; `AcmeOutcomeUnknownError` with `idempotencyKey` when it is still running after the last retry | `Error::OutcomeUnknown { idempotency_key, .. }` |
| No answer (timeout, dropped connection) | `idempotencyKey` on `AcmeTimeoutError` and `AcmeConnectionError`, to repeat the call with | `error.idempotency_key()` |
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

| Feature | Python | Go | PHP | Java |
| --- | --- | --- | --- | --- |
| Client per key kind | `AcmeClient(key)`, `AcmePublicClient`, `AsyncAcmeClient` | `NewClient(key, opts...)`, `NewPublicClient` | `new AcmeClient($key, $options)`, `AcmePublicClient` | `AcmeClient.builder().apiKey(key).build()` |
| Key from env | `AcmeClient()` | `NewClientFromEnv()` | `new AcmeClient()` | `builder()` without `apiKey` |
| Wrong key kind | `ValidationError` from the constructor | error from `NewClient` | `ValidationException` from the constructor | `ValidationException` from `build()` |
| OAuth access token instead of a key | n/a | n/a | `AcmeClient::withAccessToken($token, $options)` with `access_tokens: true` | `AcmeClient.withAccessToken(token).build()` with `access_tokens: true` |
| Typed params | keyword arguments, validated before sending | structs with pointers for optional fields (`Ptr(v)`), `validate()` before sending | PHPStan array shapes, validated before sending | builders, validated before sending |
| Text `pattern` rules, query flags | same as TypeScript | same | same | same |
| Typed responses | `TypedDict`, unknown keys kept | structs, unknown enum values kept as strings | PHPStan array shapes | records, unknown enum values kept |
| Explicit `null` | `description=None` | `Null[T]()` where the field is nullable | `'description' => null` | `.description(null)` |
| Unions | `TypedDict` per variant | interface implemented by each variant | array shapes per variant | interface implemented by each variant, `JsonNode` without a discriminator |
| Typed errors | `NotFoundError`, `RateLimitError`, ... extend `APIError` | `*Error` + `errors.Is(err, ErrNotFound)`, `KindOf(err)` | `NotFoundException`, ... extend `ApiException`, `ErrorKind::of()` | `ApiException` + `ErrorKind.of()` |
| Error codes | `ErrorCode.CARD_DECLINED` | `ErrorCodeCardDeclined` | `ErrorCode::CARD_DECLINED` | `ErrorCode.CARD_DECLINED` |
| Retries, safe retries, auto and caller idempotency key | same as TypeScript | same | same | same |
| Slow endpoints | same as TypeScript | same | same | same |
| Key still in use | `OutcomeUnknownError.idempotency_key` | `*OutcomeUnknownError` with `IdempotencyKey` | `OutcomeUnknownException::$idempotencyKey` | `OutcomeUnknownException.idempotencyKey()` |
| No answer | `idempotency_key` on `APITimeoutError` and `APIConnectionError` | `IdempotencyKey` on `*TimeoutError` and `*ConnectionError` | `$idempotencyKey` on `TimeoutException` and `ConnectionException` | `idempotencyKey()` on `TimeoutException` and `ConnectionException` |
| Per-call overrides | `request_options={"timeout", "max_retries", "headers", "idempotency_key"}` | `WithTimeout`, `WithMaxRetries`, `WithHeader`, `WithIdempotencyKey` | `new RequestOptions(timeout:, maxRetries:, headers:, idempotencyKey:)` | `RequestOptions.builder()` |
| Pagination | iterate the page (`for` / `async for`) | `ListAutoPaging` (range over func) | `foreach` over the page | `for` over the page, `.stream()` |
| Raw response | `.with_raw_response.<method>()` | `WithResponseInto(&response)` | `$client->getLastResponse()` | `RequestOptions.builder().onResponse(..)` |
| Webhooks | `webhooks.verify_signature`, `construct_event` | `VerifyWebhookSignature`, `ConstructWebhookEvent` | `Webhook::verifySignature`, `constructEvent` | `Webhook.verifySignature`, `constructEvent` |
| Package | `pyproject.toml` (hatchling), httpx, Python 3.10+ | Go module, standard library only, Go 1.24+ | Composer, Guzzle or any PSR-18 client, PHP 8.1+ | Gradle, `java.net.http` + Jackson, Java 17+ |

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
publishable clients, retry statuses, 30 s default timeout, 2 retries and the 8 s backoff cap.

## Known gaps

- Model names come from the spec's inline schemas. A few are long (`ConfirmPaymentParamsPaymentMethod1Data2Brand`);
  rename them in `models.rename` or give the schemas names in the backend's OpenAPI.
- Cursor pagination is not generated yet; offset pages (`page`, `limit`) are.
- PHP decodes JSON to arrays, so an empty nested object and an empty list both read as `[]`.
- Java keeps response unions that have no discriminator as `JsonNode`.
- Java's `HttpClient` repeats a dropped GET once by itself, before the SDK's own retries.
- Go enum constants follow Go casing (`CurrencyUsd`, not `CurrencyUSD`).
- A `pattern` is rewritten for the regular expression engine of each target (`sdkgen_core::pattern`). Generation fails
  and names the field when a target cannot express it, for example lookahead in Go and Rust.
- Patterns of path parameters, list items, map values and `anyOf` texts are not checked by any SDK.
- Rust checks patterns only: lengths, ranges and item counts are left to the API.
- A project template of the Rust `Cargo.toml` needs the `regex-lite` dependency when requests have patterns.
