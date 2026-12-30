# Configuration

`sdkgen.yaml` (or `.yml`, or `.sdkgen.yaml`) in the working directory, or the file given with `-c`. Add this line at
the top for completion and validation in editors:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/hsrcpay/sdk-generator/main/schema/sdkgen.schema.json
```

## Where a value comes from

```
 default ◄── sdkgen.yaml ◄── ${ENV} in the file ◄── SDKGEN__A__B env ◄── --set a.b=… ◄── dedicated flag
 (lowest)                                                                                  (highest)
```

| Source | Example |
| --- | --- |
| File | `http: { max_retries: 3 }` |
| Variable in the file | `spec: ${ACME_OPENAPI:-./openapi.json}` (`${VAR}` or `${VAR:-default}`) |
| Env override of any key | `SDKGEN__HTTP__MAX_RETRIES=3`, `SDKGEN__TARGETS__RUST__OUT=../rust-sdk` |
| `--set` (repeatable) | `--set http.max_retries=3 --set 'models.rename."enum:A\|B"=Letter'` |
| Dedicated flag or its env | `--spec ./openapi.json` or `SDKGEN_SPEC=./openapi.json` |

Values from env and `--set` are read as YAML scalars: `3` is a number, `true` a boolean, `[a, b]` a list. Quote a key
that has dots. `sdkgen config show` prints the merged result; `sdkgen config env` lists every variable.

## Every key

Defaults are shown. Only `version`, `spec` and `project.name` are needed.

```yaml
version: 1
spec: ./openapi.json            # file or http(s) URL, JSON or YAML, OpenAPI 3.0 or 3.1

project:
  name: Acme                    # display name
  prefix: Acme                  # prefix of class names where the language uses one (AcmeClient). Default: name
  slug: acme                    # lower-case id (user agent, env var). Default: from name
  description: ""
  base_url: null                # default server. Default: the spec's first server
  api_key_env: null             # env var read when no key is given. Default: <SLUG>_API_KEY
  homepage: null
  docs_url: null
  license: MIT                  # SPDX id, or "SEE LICENSE IN LICENSE"
  author: { name: "", email: null, url: null }
  keywords: []

transform:                      # which operations become SDK methods
  include_tags: []              # empty: all
  exclude_tags: []
  include_paths: []             # path prefixes
  exclude_paths: []
  exclude_operations: []        # operationIds
  include_unmapped: false       # with `resources:` set, also map operations it does not name
  trim_trailing_slash: true     # /v1/customers/ → /v1/customers
  path_prefix: null             # version prefix to strip from resource names. Default: detected (/v1)
  defaults_are_optional: true   # request fields with a default are optional in the SDK
  envelope:
    data_field: data            # responses are { data: ... }; null when they are not wrapped
    page:
      items: data               # list responses: { data: [...], total, page, limit, pages }
      markers: [total, page, limit, pages]  # fields that mark a response as a page
      params: [page, limit]     # paging query params; `page` is advanced by the iterators

naming:
  list: list                    # method names of the CRUD operations
  create: create
  retrieve: retrieve
  update: update
  delete: delete
  params_model: "{Verb}{Resource}Params"
  qualify_id_params: true       # /customers/{id} → customerId / customer_id
  singular: {}                  # irregular plurals: { policies: policy }

auth:
  header: Authorization
  scheme: Bearer                # "": the raw key is the header value
  keys: {}                      # key kinds, checked before any request:
  #  secret: { prefixes: [sk_], example: "sk_live_...", browser_safe: false }
  #  publishable: { prefixes: [pk_], browser_safe: true }
  test_marker: null             # a key containing this is a test key (_test_)
  prefix_window: 32             # how much of a key is searched for a prefix

http:
  timeout_ms: 30000             # per attempt; `timeout_ms` of a method overrides it
  max_retries: 2
  retry_delay_ms: 500           # first backoff; doubles with jitter
  max_backoff_ms: 8000          # cap, also for Retry-After
  retry_statuses: [429, 502, 503, 504]
  idempotency_header: Idempotency-Key
  request_id_header: x-request-id

api_version:                    # sent on every request when both are set
  header: null                  # Acme-Version
  value: null                   # "2026-12-19"

idempotency:
  auto: false                   # create a key for every call whose method is listed; reuse it on retries
  key_prefix: idem_
  methods: [POST]
  in_use_code: idempotency_key_in_use  # error.code of a 409: a request with the same key is still running

errors:
  classes:                      # status → error class name (prefixed in TypeScript: AcmeNotFoundError)
    "400": BadRequestError
    "401": AuthenticationError
    "403": PermissionDeniedError
    "404": NotFoundError
    "409": ConflictError
    "422": UnprocessableEntityError
    "429": RateLimitError
    5xx: InternalServerError
  codes: []                     # documented error codes → constants (card_declined → CARD_DECLINED)

webhooks:
  enabled: false                # generate signature verification helpers
  headers: [Webhook-Signature]  # header names to read, in order
  schemes: [timestamped]        # timestamped: t=<unix>,v1=<hex> of "<t>.<body>"; hex: sha256=<hex> of the body
  tolerance_seconds: 300

extensions:
  prefix: x-sdkgen-             # reads <prefix>sdk-name, <prefix>idempotent, <prefix>retry, <prefix>timeout-ms,
                                # <prefix>paginated

clients: []                     # default: one `Client` with every resource
#  - name: Client
#    key: secret                 # key kind from auth.keys
#    key_option: apiKey
#    key_doc: Secret API key.
#    server_only: true           # TypeScript: refuses to run in a browser unless opted in
#    resources: []               # empty: all. `payments@public` picks a resource's variant
#    groups: { Payments: [payments, refunds] }

resources: {}                   # empty: derived from paths. See below.

models:
  rename: {}                    # see below
  shared: []                    # types moved to a shared module: [Currency]
  no_dedupe: false              # identical schemas share one type unless this is true
  docs: {}                      # Model → doc comment
  field_types: {}               # field name glob → shared type: { "*_at": Instant, metadata: Metadata }

targets: {}                     # see below
```

## Resources

Without `resources`, sdkgen derives them from paths: `/v1/customers/{id}/addresses` gives `customers.addresses`, and
methods get CRUD names or the last path segment. To choose names yourself, map every operation:

```yaml
resources:
  customers:
    doc: Customers of your account.
    methods:
      list: listCustomers                    # operationId
      create: POST /v1/customers             # or METHOD /path
      retrieve: { operation: getCustomer, path_params: { id: customer_id } }
      archive:
        operation: archiveCustomer
        idempotent: true                     # retried with the idempotency key
        retry: false                         # never retried
        timeout_ms: 130000                   # per attempt, unless the caller sets a timeout
        empty_body: true                     # sends {}
        body_wrapper: customer               # { "customer": { ...fields } }
        omit_fields: [legacy_field]
        response: data                       # auto | data | page | list | void | raw
        deprecated: Use customers.delete.
    resources:                               # nested: client.customers.addresses.list(...)
      addresses: { methods: { list: listCustomerAddresses } }
    variants:                                # another view for another client
      public: { methods: { retrieve: getPublicCustomer } }
```

`sdkgen validate` warns about operations that no resource maps; `--strict` makes that an error.

## Model names

Every generated type has a derived name (`CreateCustomerParams`, `Customer`, `CustomerAddress`). Rename by that
name, by where the schema is (`<operationId>.request.<field>`, `<operationId>.response`), or by an enum's values:

```yaml
models:
  rename:
    CustomerAddressesItem: Address
    createPet.request.owner: Owner
    "enum:USD|EUR|TRY": Currency
```

`sdkgen inspect` lists every name; `sdkgen inspect --model Address` shows one.

## Targets

```yaml
targets:
  typescript:
    out: ../acme-node             # relative to this file
    package: "@acme/sdk"
    version: null                 # default: keep the version in the output, else 0.1.0
    repository: https://github.com/acme/acme-node
    templates: ./templates/ts     # files here replace built-in templates by path
    keep: [test, docs, CHANGELOG.md]   # never written or deleted
    clean: true                   # delete generated files that are no longer produced
    options: { strict_responses: false }
  rust:
    out: ../acme-rust
    package: acme
  python:
    out: ../acme-python
    package: acme                 # PyPI name; options.module sets the import name
  go:
    out: ../acme-go
    package: github.com/acme/acme-go   # module path
  php:
    out: ../acme-php              # Composer name and namespace come from options
  java:
    out: ../acme-java
    package: com.acme             # Java package; options set group_id and artifact_id
  docs:
    emitter: plugin               # any program, see plugins.md
    command: [bun, ./scripts/emit-docs.ts]
    out: ../acme-docs
```

`sdkgen emitters` lists every emitter option. Only files that start with the generated header are ever deleted.
