# Contributing to sdkgen

Thanks for helping. Bug reports, ideas and pull requests are all welcome.

## Ground rules

- Be kind: this project follows the [Code of Conduct](CODE_OF_CONDUCT.md).
- Security problems go to [SECURITY.md](SECURITY.md), never to a public issue.
- For a large change (a new emitter, a config key, a change to the IR), open an issue first so we can agree on the
  design before you write it.

## Setup

You need Rust (stable, 1.85 or newer) and [Bun](https://bun.sh) for the TypeScript end-to-end tests.

```sh
git clone https://github.com/hsrcpay/sdk-generator && cd sdk-generator
cargo build
cargo test --workspace
tests/e2e/run.sh            # generates the fixture SDKs and tests them against a local server
```

## Before you open a pull request

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
tests/e2e/run.sh
target/debug/sdkgen -C tests/e2e check
```

CI runs the same commands.

- **Generated output changed?** Update the e2e tests in `tests/e2e/typescript` and `tests/e2e/rust` so the new
  behavior is covered in both languages.
- **New config key?** Document it in `docs/configuration.md` and run `cargo run -p sdkgen-cli -- config schema >
  schema/sdkgen.schema.json`.
- **New CLI flag?** Give it an `SDKGEN_*` env var and document it in `docs/cli.md`.

## Commit messages

We use [Conventional Commits](https://www.conventionalcommits.org): `feat:`, `fix:`, `docs:`, `chore:`,
`refactor:`, `test:`. release-please reads them to pick the next version and write the changelog, so the type
matters: `feat` is a minor release, `fix` a patch, and `feat!` or a `BREAKING CHANGE:` footer a major one.

## Where things live

| Path | What |
| --- | --- |
| `crates/sdkgen-core` | Config, spec loader, IR builder, emitter API, writer |
| `crates/sdkgen-emit-*` | One crate per language, with its templates |
| `crates/sdkgen-cli` | The `sdkgen` binary |
| `action.yml`, `setup/`, `action/` | The GitHub Actions |
| `tests/e2e` | Fixture API and end-to-end tests |

## License

By contributing, you agree that your contributions are licensed under the [Apache License 2.0](LICENSE).
