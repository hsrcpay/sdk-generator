//! `sdkgen`: generates SDKs from an OpenAPI document, in the shape your configuration describes.
//!
//! Every flag can also be set with an environment variable (shown in `--help`), and every configuration key with
//! `SDKGEN__<PATH>` (`SDKGEN__TARGETS__RUST__OUT=../rust-sdk`) or `--set <path>=<value>`.
//! Precedence: flags > `--set` > `SDKGEN__*` env > `sdkgen.yaml` > defaults.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result, bail};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use sdkgen_core::emit::{Registry, WriteMode};
use sdkgen_core::ir::{Api, Response, TypeRef};
use sdkgen_core::loader::{LoadOptions, LoadedConfig, load_config};
use sdkgen_core::{build, run};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Parser)]
#[command(
    name = "sdkgen",
    version,
    about = "Generate SDKs in your own format from an OpenAPI document.",
    propagate_version = true
)]
#[command(
    after_help = "Every flag has an environment variable. Any config key can be set with SDKGEN__<KEY>__<SUBKEY> or --set key.subkey=value.\nDocs: https://github.com/hsrcpay/sdk-generator/tree/main/docs"
)]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Args, Clone)]
struct Global {
    /// Config file. Default: sdkgen.yaml in the working directory, if present.
    #[arg(short, long, global = true, env = "SDKGEN_CONFIG", value_name = "FILE")]
    config: Option<PathBuf>,
    /// OpenAPI document (file or URL). Overrides `spec:`.
    #[arg(long, global = true, env = "SDKGEN_SPEC", value_name = "PATH|URL")]
    spec: Option<String>,
    /// Sets any config key, `key.path=value` (repeatable; in the env var separate entries with `;`).
    #[arg(long = "set", global = true, env = "SDKGEN_SET", value_delimiter = ';', value_name = "KEY=VALUE")]
    sets: Vec<String>,
    /// Working directory.
    #[arg(short = 'C', long, global = true, env = "SDKGEN_CWD", value_name = "DIR")]
    cwd: Option<PathBuf>,
    /// Output format of reports.
    #[arg(long, global = true, env = "SDKGEN_FORMAT", value_enum, default_value_t = Format::Text)]
    format: Format,
    /// Only print errors.
    #[arg(short, long, global = true, env = "SDKGEN_QUIET")]
    quiet: bool,
}

#[derive(Clone, Copy, ValueEnum, PartialEq, Eq)]
enum Format {
    Text,
    Json,
}

#[derive(Subcommand)]
enum Commands {
    /// Generate the SDKs of every enabled target, or of the targets given.
    Generate(GenerateArgs),
    /// Like `generate --check`: exit 1 when the output directories are not up to date. For CI.
    Check(GenerateArgs),
    /// Load the config and the document, build the SDK model and report problems.
    Validate {
        /// Treat warnings as errors.
        #[arg(long, env = "SDKGEN_STRICT")]
        strict: bool,
    },
    /// Show what the SDK will contain: resources, methods, models and enums.
    Inspect(InspectArgs),
    /// Write a starter sdkgen.yaml.
    Init {
        /// Overwrite an existing file.
        #[arg(long)]
        force: bool,
        /// Targets to add.
        #[arg(long, value_delimiter = ',', default_value = "typescript,rust")]
        targets: Vec<String>,
    },
    /// Configuration helpers.
    #[command(subcommand)]
    Config(ConfigCommand),
    /// List the emitters and their options.
    Emitters,
    /// Copy an emitter's built-in templates into a directory to customize them (`targets.<name>.templates`).
    Templates {
        /// Emitter id.
        emitter: String,
        /// Destination.
        #[arg(long, default_value = "templates")]
        out: PathBuf,
        /// Overwrite existing files.
        #[arg(long)]
        force: bool,
    },
    /// Print shell completions.
    Completions {
        /// Shell.
        shell: clap_complete::Shell,
    },
}

#[derive(Args)]
struct GenerateArgs {
    /// Targets to run (default: every enabled target).
    #[arg(value_delimiter = ',', env = "SDKGEN_TARGETS")]
    targets: Vec<String>,
    /// Output directory. Only with exactly one target.
    #[arg(short, long, env = "SDKGEN_OUT", value_name = "DIR")]
    out: Option<String>,
    /// Package version written into manifests, for every selected target.
    #[arg(long, env = "SDKGEN_PACKAGE_VERSION")]
    package_version: Option<String>,
    /// Change nothing; exit 1 when files would change.
    #[arg(long, env = "SDKGEN_CHECK")]
    check: bool,
    /// Print unified diffs of the changes (implies --check).
    #[arg(long, env = "SDKGEN_DIFF")]
    diff: bool,
    /// Keep generated files that are no longer produced.
    #[arg(long, env = "SDKGEN_NO_CLEAN")]
    no_clean: bool,
    /// Fail when the SDK model has warnings.
    #[arg(long, env = "SDKGEN_STRICT")]
    strict: bool,
    /// Also write the JSON report (every target's created, updated, deleted and unchanged files) to this file.
    #[arg(long, env = "SDKGEN_REPORT", value_name = "FILE")]
    report: Option<PathBuf>,
}

#[derive(Args)]
struct InspectArgs {
    /// Print the full IR as JSON (what plugins receive).
    #[arg(long)]
    ir: bool,
    /// Show one model or enum.
    #[arg(long)]
    model: Option<String>,
    /// Show one resource (`customers`, `customers.addresses`).
    #[arg(long)]
    resource: Option<String>,
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Print the merged configuration (file + env + flags) as YAML.
    Show,
    /// Print the JSON Schema of sdkgen.yaml (for editor completion).
    Schema,
    /// List the environment variables sdkgen reads.
    Env,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run_cli(cli) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::from(2)
        }
    }
}

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry.register(Box::new(sdkgen_emit_typescript::TypeScriptEmitter));
    registry.register(Box::new(sdkgen_emit_rust::RustEmitter));
    registry.register(Box::new(sdkgen_emit_python::PythonEmitter));
    registry.register(Box::new(sdkgen_emit_go::GoEmitter));
    registry.register(Box::new(sdkgen_emit_php::PhpEmitter));
    registry.register(Box::new(sdkgen_emit_java::JavaEmitter));
    registry
}

fn load(global: &Global, extra: Vec<String>) -> Result<LoadedConfig> {
    let cwd = match &global.cwd {
        Some(dir) => dir.clone(),
        None => std::env::current_dir().context("reading the working directory")?,
    };
    let mut sets = global.sets.clone();
    if let Some(spec) = &global.spec {
        sets.push(format!("spec={spec}"));
    }
    sets.extend(extra);
    load_config(&LoadOptions { config_path: global.config.clone(), cwd, env: std::env::vars().collect(), sets })
}

fn build_api(loaded: &LoadedConfig) -> Result<Api> {
    let spec = run::load_spec(loaded)?;
    build(&spec, &loaded.config)
}

fn run_cli(cli: Cli) -> Result<ExitCode> {
    let global = cli.global;
    match cli.command {
        Commands::Generate(args) => generate(&global, args, false),
        Commands::Check(args) => generate(&global, args, true),
        Commands::Validate { strict } => {
            let loaded = load(&global, Vec::new())?;
            let api = build_api(&loaded)?;
            let methods: usize = api.all_resources().iter().map(|r| r.methods.len()).sum();
            if global.format == Format::Json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "resources": api.all_resources().len(), "methods": methods, "models": api.models.len(), "enums": api.enums.len(), "warnings": api.warnings,
                    }))?
                );
            } else {
                for warning in &api.warnings {
                    eprintln!("warning: {warning}");
                }
                if !global.quiet {
                    println!(
                        "ok: {} resources, {methods} methods, {} models, {} enums, {} warnings",
                        api.all_resources().len(),
                        api.models.len(),
                        api.enums.len(),
                        api.warnings.len()
                    );
                }
            }
            Ok(if strict && !api.warnings.is_empty() { ExitCode::from(1) } else { ExitCode::SUCCESS })
        }
        Commands::Inspect(args) => {
            let loaded = load(&global, Vec::new())?;
            let api = build_api(&loaded)?;
            inspect(&api, &args, global.format)?;
            Ok(ExitCode::SUCCESS)
        }
        Commands::Init { force, targets } => {
            let cwd = global.cwd.clone().map_or_else(std::env::current_dir, Ok)?;
            let path = global.config.clone().map(|c| cwd.join(c)).unwrap_or_else(|| cwd.join("sdkgen.yaml"));
            if path.exists() && !force {
                bail!("{} exists; pass --force to overwrite", path.display());
            }
            let spec = global.spec.clone().unwrap_or_else(|| "./openapi.json".into());
            std::fs::write(&path, starter_config(&spec, &targets))
                .with_context(|| format!("writing {}", path.display()))?;
            if !global.quiet {
                println!("wrote {}", path.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Config(ConfigCommand::Show) => {
            let loaded = load(&global, Vec::new())?;
            if let Some(file) = &loaded.file {
                eprintln!("# from {}", file.display());
            }
            if global.format == Format::Json {
                println!("{}", serde_json::to_string_pretty(&loaded.config)?);
            } else {
                print!("{}", serde_yaml::to_string(&loaded.config)?);
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Config(ConfigCommand::Schema) => {
            let schema = schemars::schema_for!(sdkgen_core::Config);
            println!("{}", serde_json::to_string_pretty(&schema)?);
            Ok(ExitCode::SUCCESS)
        }
        Commands::Config(ConfigCommand::Env) => {
            let command = Cli::command();
            let mut rows: Vec<(String, String)> = Vec::new();
            let mut collect = |cmd: &clap::Command, prefix: &str| {
                for arg in cmd.get_arguments() {
                    if let Some(env) = arg.get_env() {
                        let flag = arg.get_long().map(|l| format!("--{l}")).unwrap_or_else(|| arg.get_id().to_string());
                        let row = (env.to_string_lossy().into_owned(), format!("{prefix}{flag}"));
                        if !rows.contains(&row) {
                            rows.push(row);
                        }
                    }
                }
            };
            collect(&command, "");
            for sub in command.get_subcommands() {
                collect(sub, &format!("{} ", sub.get_name()));
            }
            for (env, flag) in rows {
                println!("{env:<24} {flag}");
            }
            println!("{:<24} any config key, e.g. SDKGEN__TARGETS__RUST__OUT=../rust-sdk", "SDKGEN__<KEY>__<...>");
            Ok(ExitCode::SUCCESS)
        }
        Commands::Emitters => {
            for emitter in registry().iter() {
                println!("{}  {}", emitter.id(), emitter.description());
                for (key, default, doc) in emitter.options() {
                    println!("    options.{key:<22} default {default:<12} {doc}");
                }
                println!(
                    "    templates: {}",
                    emitter.templates().iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
                );
            }
            println!(
                "plugin  External process: receives the IR as JSON on stdin, prints {{\"files\": [{{\"path\", \"contents\"}}]}}."
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::Templates { emitter, out, force } => {
            let registry = registry();
            let emitter = registry.get(&emitter).with_context(|| format!("unknown emitter {emitter}"))?;
            for (name, source) in emitter.templates() {
                let path = out.join(name);
                if path.exists() && !force {
                    eprintln!("skip {} (exists)", path.display());
                    continue;
                }
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, source)?;
                if !global.quiet {
                    println!("wrote {}", path.display());
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Completions { shell } => {
            clap_complete::generate(shell, &mut Cli::command(), "sdkgen", &mut std::io::stdout());
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn generate(global: &Global, args: GenerateArgs, force_check: bool) -> Result<ExitCode> {
    // Load once to learn the target names, then again with the flag overrides on top.
    let probe = load(global, Vec::new())?;
    let names = run::selected_targets(&probe, &args.targets)?;
    let mut extra = Vec::new();
    if let Some(out) = &args.out {
        if names.len() != 1 {
            bail!("--out needs exactly one target (selected: {})", names.join(", "));
        }
        extra.push(format!("targets.{}.out={out}", names[0]));
    }
    for name in &names {
        if let Some(version) = &args.package_version {
            extra.push(format!("targets.{name}.version={version}"));
        }
        if args.no_clean {
            extra.push(format!("targets.{name}.clean=false"));
        }
    }
    let loaded = load(global, extra)?;
    let api = build_api(&loaded)?;
    for warning in &api.warnings {
        if !global.quiet {
            eprintln!("warning: {warning}");
        }
    }
    if args.strict && !api.warnings.is_empty() {
        bail!("{} warnings and --strict is set", api.warnings.len());
    }
    let check = force_check || args.check || args.diff;
    let mode = if check { WriteMode::Check } else { WriteMode::Write };
    let registry = registry();
    let mut changed = false;
    let mut json = Vec::new();
    for name in &names {
        let result = run::run_target(&api, &loaded, &registry, name, mode, VERSION)?;
        for warning in &result.warnings {
            eprintln!("warning: [{name}] {warning}");
        }
        changed |= result.report.has_changes();
        if args.diff {
            let mut out = std::io::stdout().lock();
            for diff in &result.report.diffs {
                writeln!(out, "{diff}")?;
            }
        }
        json.push(serde_json::json!({ "target": name, "out": result.out_dir, "report": result.report }));
        if global.format != Format::Json && !global.quiet {
            let r = &result.report;
            let verb = match (check, r.has_changes()) {
                (true, true) => "out of date",
                (true, false) => "up to date",
                (false, _) => "written",
            };
            println!(
                "{name} → {}: {} created, {} updated, {} deleted, {} unchanged, {} kept ({verb})",
                result.out_dir.display(),
                r.created.len(),
                r.updated.len(),
                r.deleted.len(),
                r.unchanged.len(),
                r.skipped.len()
            );
        }
    }
    if global.format == Format::Json {
        println!("{}", serde_json::to_string_pretty(&json)?);
    }
    if let Some(path) = &args.report {
        std::fs::write(path, serde_json::to_string_pretty(&json)?)
            .with_context(|| format!("writing the report to {}", path.display()))?;
    }
    Ok(if check && changed { ExitCode::from(1) } else { ExitCode::SUCCESS })
}

fn type_label(ty: &TypeRef) -> String {
    match ty {
        TypeRef::String { format: Some(f) } => format!("string<{f}>"),
        TypeRef::String { .. } => "string".into(),
        TypeRef::Integer => "integer".into(),
        TypeRef::Number => "number".into(),
        TypeRef::Boolean => "boolean".into(),
        TypeRef::Any => "any".into(),
        TypeRef::Literal { value } => value.to_string(),
        TypeRef::Array { items } => format!("{}[]", type_label(items)),
        TypeRef::Map { values } => format!("map<{}>", type_label(values)),
        TypeRef::Model { name } | TypeRef::Enum { name } | TypeRef::Shared { name } => name.clone(),
        TypeRef::Union { variants, .. } => variants.iter().map(type_label).collect::<Vec<_>>().join(" | "),
    }
}

fn inspect(api: &Api, args: &InspectArgs, format: Format) -> Result<()> {
    if args.ir || format == Format::Json && args.model.is_none() && args.resource.is_none() {
        println!("{}", serde_json::to_string_pretty(api)?);
        return Ok(());
    }
    if let Some(name) = &args.model {
        if let Some(model) = api.models.get(name) {
            if format == Format::Json {
                println!("{}", serde_json::to_string_pretty(model)?);
                return Ok(());
            }
            println!("model {} ({:?}, module {}, from {})", model.name, model.role, model.module, model.origin);
            for f in &model.fields {
                let loc = f.location.map(|l| format!(" [{l:?}]").to_lowercase()).unwrap_or_default();
                println!(
                    "  {}{}: {}{}{loc}",
                    f.name,
                    if f.required { "" } else { "?" },
                    type_label(&f.ty),
                    if f.nullable { " | null" } else { "" }
                );
            }
        } else if let Some(def) = api.enums.get(name) {
            println!("enum {} (module {}): {}", def.name, def.module, def.values.join(", "));
        } else {
            bail!("no model or enum named {name}");
        }
        return Ok(());
    }
    let resources: Vec<_> = match &args.resource {
        Some(id) => vec![api.resource(id).with_context(|| format!("no resource {id}"))?],
        None => api.resources.iter().collect(),
    };
    for client in &api.clients {
        println!("client {} ({} resources)", client.name, client.resources.len());
    }
    for top in resources {
        for r in top.walk() {
            println!(
                "\n{} [{}] module={}{}",
                r.id,
                r.class_name,
                r.module,
                r.variant.as_ref().map(|v| format!(" variant={v}")).unwrap_or_default()
            );
            for m in &r.methods {
                let ret = match &m.response {
                    Response::Void => "void".into(),
                    Response::Raw => "raw".into(),
                    Response::Data(t) => type_label(t),
                    Response::Page(t) => format!("Page<{}>", type_label(t)),
                };
                let args: Vec<String> = m.path_params.iter().map(|p| p.name.clone()).chain(m.params.clone()).collect();
                println!("  {}({}) -> {ret}    {} {}", m.name, args.join(", "), m.http_method, m.path);
            }
        }
    }
    println!("\n{} models, {} enums, {} warnings", api.models.len(), api.enums.len(), api.warnings.len());
    Ok(())
}

fn starter_config(spec: &str, targets: &[String]) -> String {
    let mut out = format!(
        "# sdkgen configuration. Every key is optional; run `sdkgen config schema` for the full schema.\n\
         # Override any key with SDKGEN__<KEY>__<SUBKEY>=value or --set key.subkey=value.\nversion: 1\nspec: {spec}\n\n\
         project:\n  name: Acme\n  # prefix: Acme          # type prefix: AcmeClient, AcmeApiError\n  # slug: acme            # package and env names\n  # base_url: https://api.acme.com\n\n\
         # Leave `resources` empty to derive them from the paths; map operations to shape the SDK yourself:\n\
         # resources:\n#   customers:\n#     methods:\n#       create: createCustomer\n#       retrieve: getCustomer\n#       list: listCustomers\n\n\
         targets:\n"
    );
    for target in targets {
        out.push_str(&format!("  {target}:\n    out: ./sdk-{target}\n"));
    }
    out
}
