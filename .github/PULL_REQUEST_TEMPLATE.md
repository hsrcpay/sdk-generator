## What changes

Before:

After:

## How

## Checklist

- [ ] `cargo fmt --all` and `cargo clippy --workspace --all-targets -- -D warnings` are clean
- [ ] `cargo test --workspace` and `tests/e2e/run.sh` pass
- [ ] Generated output changes are covered by the e2e tests of both languages
- [ ] New config keys or flags are documented (`docs/`) and the schema is regenerated
- [ ] The title follows Conventional Commits (`feat:`, `fix:`, `docs:` ...)
