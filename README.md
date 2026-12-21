# sdkgen

Generates professional SDKs, in your own format, from an OpenAPI document. One config file, one command, every
language SDK updated together.

```
 openapi.json ──► spec loader ──► IR ──────────────► emitters ──────────► SDKs
 (file / URL)     $ref, 3.0/3.1   resources          typescript  ──►  @acme/sdk (npm)
                                  methods            rust        ──►  acme crate
 sdkgen.yaml ───► config ─────────┘ models, enums    python      ──►  acme (PyPI)
 (+ env, flags)   naming, auth,     errors, webhooks go          ──►  Go module
                  retries, ...                       php         ──►  acme/acme-php (Composer)
                                                     java        ──►  Maven artifact
                                                     plugin (any) ──► anything
```

- **Fully configurable.** `sdkgen.yaml` controls naming, resources and method names, auth keys, retries, timeouts,
  idempotency, API version header, error classes, webhooks, pagination envelope and every target.
  [Configuration reference](docs/configuration.md).
- **Every setting from three places.** YAML, environment variables and CLI flags, with clear precedence:
  `flag > --set > SDKGEN__* env > sdkgen.yaml > default`. [CLI reference](docs/cli.md).
- **Extensible.** Override any built-in template, or write an emitter in any language as a plugin process that reads
  the IR as JSON. [Plugins and templates](docs/plugins.md).
- **SDKs at the level of the best public SDKs.** Typed errors, auto idempotency keys reused on retries, retries with
  backoff and `Retry-After`, auto-pagination, raw response access, webhook signature checks, key-kind checks.
  [What the SDKs contain](docs/sdk-features.md).

## Install

Download the archive for your platform from the [Releases](https://github.com/hsrcpay/sdk-generator/releases) page
(Linux x86_64 and arm64, macOS Apple silicon and Intel, Windows x86_64), or with the GitHub CLI:

```sh
gh release download -R hsrcpay/sdk-generator -p '*aarch64-apple-darwin.tar.gz'
tar -xzf sdkgen-*.tar.gz && mv sdkgen-*/sdkgen /usr/local/bin/
```

From source: `cargo install --path crates/sdkgen-cli`.

## Quick start

```sh
sdkgen init                    # writes a starter sdkgen.yaml
sdkgen validate                # loads the spec, builds the SDK model, reports problems
sdkgen inspect                 # resources, methods, models and enums the SDKs will have
sdkgen generate                # writes every enabled target
sdkgen check                   # CI: exit 1 when a generated SDK is out of date
```

Minimal `sdkgen.yaml`:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/hsrcpay/sdk-generator/main/schema/sdkgen.schema.json
version: 1
spec: ./openapi.json
project: { name: Acme, base_url: https://api.acme.com }
targets:
  typescript: { out: ../acme-node, package: "@acme/sdk" }
  rust: { out: ../acme-rust, package: acme }
  python: { out: ../acme-python, package: acme }
  go: { out: ../acme-go, package: github.com/acme/acme-go }
  php: { out: ../acme-php }
  java: { out: ../acme-java, package: com.acme }
```

The full HSRCPay setup is in [examples/hsrcpay/sdkgen.yaml](examples/hsrcpay/sdkgen.yaml).

## GitHub Action

```yaml
- uses: hsrcpay/sdk-generator@v1
  with:
    spec: https://api.hsrcpay.com/v1/openapi/json
    targets: typescript
```

Installs the release binary for the runner and runs `generate`, `check` or `validate`; `changed` tells the next
step whether to open a pull request. `hsrcpay/sdk-generator/setup@v1` only installs. [Action docs](docs/github-action.md).

## Generated SDKs

TypeScript:

```ts
const hsrcpay = new HsrcpayClient({ apiKey: process.env.HSRCPAY_API_KEY });
const payment = await hsrcpay.payments.create({ amount: 1000, currency: "TRY" }); // idempotent, retried safely
for await (const customer of hsrcpay.customers.list({ limit: 100 })) { /* every page */ }
const { data, response, requestId } = await hsrcpay.payments.retrieve("pay_1").withResponse();
```

Rust:

```rust
use hsrcpay::{Client, Currency, customers::ListCustomersParams, payments::CreatePaymentParams};

let hsrcpay = Client::new(std::env::var("HSRCPAY_API_KEY")?)?;
let payment = hsrcpay.payments().create(CreatePaymentParams::new().amount(1000).currency(Currency::Try)).await?;
let mut customers = hsrcpay.customers().list(ListCustomersParams::new()).paginate();
while let Some(customer) = customers.next().await {
    println!("{}", customer?.id);
}
let response = hsrcpay.payments().retrieve("pay_1", Default::default()).with_response().await?; // status, headers
```

Python (sync and async):

```python
from hsrcpay import HsrcpayClient

hsrcpay = HsrcpayClient()  # reads HSRCPAY_API_KEY
payment = hsrcpay.payments.create(amount=1000, currency="TRY")
for customer in hsrcpay.customers.list(limit=100):  # every page
    print(customer["id"])
raw = hsrcpay.payments.with_raw_response.retrieve("pay_1")  # status, headers, request id
```

Go:

```go
client, err := hsrcpay.NewClientFromEnv() // reads HSRCPAY_API_KEY
payment, err := client.Payments.Create(ctx, &hsrcpay.CreatePaymentParams{
	Amount:   hsrcpay.Ptr(int64(1000)),
	Currency: hsrcpay.Ptr(hsrcpay.PaymentCurrencyTry),
})
for customer, err := range client.Customers.ListAutoPaging(ctx, &hsrcpay.ListCustomersParams{}) { /* every page */ }
var response hsrcpay.Response
payment, err = client.Payments.Retrieve(ctx, "pay_1", nil, hsrcpay.WithResponseInto(&response))
```

PHP:

```php
$hsrcpay = new HsrcpayClient(); // reads HSRCPAY_API_KEY
$payment = $hsrcpay->payments->create(['amount' => 1000, 'currency' => PaymentCurrency::TRY]);
foreach ($hsrcpay->customers->list(['limit' => 100]) as $customer) { /* every page */ }
$response = $hsrcpay->getLastResponse(); // status, headers, request id
```

Java:

```java
HsrcpayClient hsrcpay = HsrcpayClient.builder().build(); // reads HSRCPAY_API_KEY
Payment payment = hsrcpay.payments().create(CreatePaymentParams.builder().amount(1000).currency(PaymentCurrency.TRY).build());
for (Customer customer : hsrcpay.customers().list()) { /* every page */ }
hsrcpay.payments().retrieve("pay_1", null, RequestOptions.builder().onResponse(info -> log(info.requestId())).build());
```

## Repository

| Path | What |
| --- | --- |
| `crates/sdkgen-core` | Config, spec loader, IR builder, emitter API, file writer |
| `crates/sdkgen-emit-typescript` | TypeScript emitter and its templates |
| `crates/sdkgen-emit-rust` | Rust emitter and its templates |
| `crates/sdkgen-emit-python` | Python emitter and its templates |
| `crates/sdkgen-emit-go` | Go emitter and its templates |
| `crates/sdkgen-emit-php` | PHP emitter and its templates |
| `crates/sdkgen-emit-java` | Java emitter and its templates |
| `crates/sdkgen-cli` | The `sdkgen` binary |
| `action.yml`, `setup/`, `action/` | The GitHub Actions |
| `crates/sdkgen-cli/tests` | Emitter tests: determinism, file layout and the public surface of every language |
| `tests/e2e` | Fixture API; generates every SDK, type-checks it and tests it against a local mock server |
| `docs/` | Reference docs; start at [docs/INDEX.md](docs/INDEX.md) |
| `schema/sdkgen.schema.json` | JSON Schema of `sdkgen.yaml` (`sdkgen config schema`) |

Development: `cargo test --workspace && tests/e2e/run.sh` (needs Rust, Bun, Python 3 with uv, Go 1.24+, PHP 8.1+ with
Composer, and JDK 17+ with Gradle). `tests/e2e/run.sh python go` runs only the named languages.

Releases are automated with release-please: conventional commits on `main` update a release pull request; merging
it tags the version and the release workflow attaches the binaries.

## Contributing and license

See [CONTRIBUTING.md](CONTRIBUTING.md), the [Code of Conduct](CODE_OF_CONDUCT.md) and the
[security policy](SECURITY.md).

Licensed under the [Apache License 2.0](LICENSE). Code that sdkgen generates is yours, under any license you choose;
see [NOTICE](NOTICE).
