# {{ package }}

{{ project.description }}

## Install

```sh
cargo add {{ package }}
```

## Quick start

```rust,no_run
# async fn run() -> Result<(), {{ crate }}::Error> {
let client = {{ crate }}::{{ clients[0].name if clients else "Client" }}::new(std::env::var({{ project.api_key_env | tojson }}).unwrap_or_default())?;
# Ok(())
# }
```

Every method returns a `Call`: `.await` it, or set `.timeout(..)`, `.max_retries(..)`, `.idempotency_key(..)` first.
`.with_response()` also returns the status, headers and request id; list calls have `.paginate()`.
