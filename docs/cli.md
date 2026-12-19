# CLI

```
sdkgen [global options] <command>
```

Every flag can also be set by an environment variable, shown in brackets. Any config key can be set with
`SDKGEN__<KEY>__<SUBKEY>=value` or `--set key.subkey=value` (see [configuration](configuration.md)).

## Global options

| Flag | Env | Meaning |
| --- | --- | --- |
| `-c, --config <FILE>` | `SDKGEN_CONFIG` | Config file. Default: `sdkgen.yaml` in the working directory |
| `--spec <PATH\|URL>` | `SDKGEN_SPEC` | OpenAPI document; overrides `spec:` |
| `--set <KEY=VALUE>` | `SDKGEN_SET` | Set any config key; repeatable (`;` between entries in the env var) |
| `-C, --cwd <DIR>` | `SDKGEN_CWD` | Working directory |
| `--format text\|json` | `SDKGEN_FORMAT` | Report format; `json` for scripts |
| `-q, --quiet` | `SDKGEN_QUIET` | Only print errors |

## Commands

| Command | What it does |
| --- | --- |
| `generate [targets]` | Writes every enabled target, or the ones named (`SDKGEN_TARGETS`) |
| `check [targets]` | Same as `generate --check`: changes nothing, exit 1 when output is out of date |
| `validate [--strict]` | Loads config and spec, builds the SDK model, prints warnings |
| `inspect [--ir] [--model M] [--resource R]` | What the SDK will contain; `--ir` prints the JSON plugins receive |
| `init [--force] [--targets typescript,rust]` | Writes a starter `sdkgen.yaml` |
| `config show` | The merged config, after env and `--set` |
| `config schema` | JSON Schema of `sdkgen.yaml` |
| `config env` | Every environment variable sdkgen reads |
| `emitters` | Emitters, their options and templates |
| `templates <emitter> --out <dir>` | Copies built-in templates for customizing |
| `completions <shell>` | Shell completions (bash, zsh, fish, powershell, elvish) |

`generate` and `check` options:

| Flag | Env | Meaning |
| --- | --- | --- |
| `-o, --out <DIR>` | `SDKGEN_OUT` | Output directory (one target only) |
| `--package-version <V>` | `SDKGEN_PACKAGE_VERSION` | Version written into package manifests |
| `--check` | `SDKGEN_CHECK` | Change nothing; exit 1 if files would change |
| `--diff` | `SDKGEN_DIFF` | Print unified diffs (implies `--check`) |
| `--no-clean` | `SDKGEN_NO_CLEAN` | Keep generated files that are no longer produced |
| `--strict` | `SDKGEN_STRICT` | Fail when the SDK model has warnings |
| `--report <FILE>` | `SDKGEN_REPORT` | Also write the JSON report of every target to a file |

Exit codes: `0` success, `1` check found changes, `2` error.

## In CI

```yaml
- run: sdkgen check --diff          # fails the build when someone forgot to regenerate
```

In an SDK repository's release job, `sdkgen generate --package-version "$VERSION"` writes the version into
`package.json` or `Cargo.toml` and keeps everything listed under `keep`.
