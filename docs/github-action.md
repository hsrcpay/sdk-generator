# GitHub Action

Two actions, used like `actions/checkout`:

| Action | What it does |
| --- | --- |
| `hsrcpay/sdk-generator@v1` | Installs sdkgen and runs `generate`, `check` or `validate` |
| `hsrcpay/sdk-generator/setup@v1` | Only installs sdkgen and puts it on `PATH`, like `actions/setup-node` |

```
your workflow ──► install: release binary for the runner (checksum verified, reused on self-hosted runners)
              ──► run:     sdkgen generate | check | validate
              ──► outputs: changed, report, version  +  a summary table on the run page
```

No Rust or compiler is needed on the runner. Linux (x64, arm64), macOS (Apple silicon, Intel) and Windows (x64)
runners are supported.

## Regenerate an SDK and open a pull request

In the SDK repository (for example `hsrcpay/node-sdk`), with `sdkgen.yaml` at its root:

```yaml
name: Regenerate SDK
on:
  workflow_dispatch:
  schedule: [{ cron: "0 6 * * 1" }]   # every Monday

permissions:
  contents: write
  pull-requests: write

jobs:
  generate:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - id: sdkgen
        uses: hsrcpay/sdk-generator@v1
        with:
          spec: https://api.hsrcpay.com/v1/openapi/json
          targets: typescript
          out: .
      - if: steps.sdkgen.outputs.changed == 'true'
        uses: peter-evans/create-pull-request@v7
        with:
          branch: sdkgen/update
          title: "feat: regenerate from the latest API"
          commit-message: "feat: regenerate from the latest API"
```

## Fail CI when the SDK is out of date

```yaml
- uses: hsrcpay/sdk-generator@v1
  with:
    command: check
    diff: true
```

## Only install

```yaml
- uses: hsrcpay/sdk-generator/setup@v1
  with:
    version: v1.2          # newest v1.2.x
- run: sdkgen inspect --resource payments
```

## Inputs

| Input | Default | Meaning |
| --- | --- | --- |
| `command` | `generate` | `generate`, `check` (exit 1 when out of date) or `validate` |
| `targets` | all enabled | Targets, separated by spaces, commas or new lines |
| `config` | `sdkgen.yaml` | Config file |
| `spec` | from config | OpenAPI document, path or URL |
| `out` | from config | Output directory (one target only) |
| `package-version` | kept | Version written into `package.json` / `Cargo.toml` |
| `set` | | Config overrides, one `key.path=value` per line (`#` lines are skipped) |
| `diff` | `false` | Print unified diffs (with `check`) |
| `strict` | `false` | Fail on SDK model warnings |
| `working-directory` | `.` | Where to run |
| `version` | the action's version | `latest`, `v1`, `v1.2` or `v1.2.3` |
| `repository` | `hsrcpay/sdk-generator` | Where the releases are published |
| `token` | `github.token` | GitHub API token; needed only while that repository is private |

`setup` takes `version`, `repository` and `token`.

Every other setting is in [sdkgen.yaml](configuration.md) or the `SDKGEN_*` environment variables, which the action
passes through: `env: { SDKGEN__HTTP__MAX_RETRIES: "3" }` on the step works.

## Outputs

| Output | Meaning |
| --- | --- |
| `changed` | `true` when files were created, updated or deleted (with `check`: would be) |
| `report` | Path of the JSON report: per target, the created, updated, deleted and unchanged files |
| `version` | The sdkgen version that ran |

## Versions

Pin `@v1` to get every compatible release (before 1.0 the major tag is `@v0`). Each release moves the `v1` tag to its newest `v1.x.y`; pin a full
tag (`@v1.2.3`) or a commit to freeze it. Without a `version` input the action installs the binary of the same
release as the action itself; on a branch or commit it installs the latest release.

Self-hosted runner without internet access: set `SDKGEN_BINARY` to a binary on the runner and the download is
skipped.
