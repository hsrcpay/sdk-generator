# Plugins and templates

Three ways to change what sdkgen writes, from smallest to largest.

```
 config options ──► template overrides ──► plugin process
 (names, retries…)  (edit built-in files)  (any language, any output)
```

## 1. Template overrides

Built-in runtime files (HTTP client, errors, webhooks, README, manifests) are
[MiniJinja](https://docs.rs/minijinja) templates. Copy them, edit, and point the target at the directory:

```sh
sdkgen templates typescript --out templates/ts
```

```yaml
targets:
  typescript: { out: ../acme-node, templates: ./templates/ts }
```

A file in the directory replaces the built-in file with the same path; files you did not copy keep the built-in
version. Templates see the whole IR (`project`, `http`, `auth`, `errors`, `webhooks`, ...) and have the filters
`pascal`, `camel`, `snake`, `kebab`, `shouty`, `tojson` and `php` (a PHP literal). `extra_templates` (TypeScript, PHP,
Java) renders more files of your own.

## 2. Plugin emitters

A plugin is any program. sdkgen runs it in the config file's directory, writes a JSON request to its stdin, and
reads files from its stdout:

```
 sdkgen ── stdin ──►  { "ir": {...}, "target_name": "docs", "target": {...}, "generator_version": "0.1.0" }
        ◄─ stdout ──  { "files": [{ "path": "API.md", "contents": "...", "overwrite": true }], "warnings": [] }
```

```yaml
targets:
  docs:
    emitter: plugin
    command: [bun, ./examples/plugins/api-reference.ts]
    out: ./out/docs
    options: { anything: you-like }     # passed through in `target.options`
```

`overwrite: false` marks a scaffold, written only when missing. sdkgen does the writing, so `check`, `--diff`,
`keep` and `clean` work for plugins too. Stderr is shown to the user; a non-zero exit fails the run.

`sdkgen inspect --ir` prints exactly the `ir` a plugin receives. The IR is versioned (`ir_version`); fields are only
added within a version. See [examples/plugins/api-reference.ts](../examples/plugins/api-reference.ts).

## 3. Built-in emitters (Rust)

Built in: `typescript`, `rust`, `python`, `go`, `php` and `java` (`crates/sdkgen-emit-*`).

A new built-in language is a crate that implements `sdkgen_core::Emitter` (`id`, `description`, `templates`,
`options`, `emit`) and is registered in `crates/sdkgen-cli`. The TypeScript and Rust emitters are the reference. Helpers every emitter
shares (error classes, union tags, validation specs, manifests) live in `sdkgen_core::support`. A new emitter adds
a target to `tests/e2e/sdkgen.yaml`, a test project under `tests/e2e/<language>/` that runs against the mock server,
a step in `tests/e2e/run.sh` and a surface test in `crates/sdkgen-cli/tests/emitters.rs`.
