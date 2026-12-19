//! The generate pipeline shared by the CLI commands.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};

use crate::emit::{
    EmitContext, GeneratedFile, PluginRequest, Registry, Templates, WriteMode, WriteReport, apply_files, run_plugin,
};
use crate::ir::Api;
use crate::loader::LoadedConfig;
use crate::spec::Spec;

/// Loads the spec named by the configuration.
pub fn load_spec(loaded: &LoadedConfig) -> Result<Spec> {
    let source =
        loaded.config.spec.as_deref().context("no spec given: set `spec:` in sdkgen.yaml, SDKGEN_SPEC or --spec")?;
    Spec::load(source, &loaded.root)
}

/// Result of one target.
pub struct TargetRun {
    /// Target key.
    pub name: String,
    /// Output directory.
    pub out_dir: PathBuf,
    /// What changed.
    pub report: WriteReport,
    /// Warnings from a plugin.
    pub warnings: Vec<String>,
}

/// Targets to run: the given names, or every enabled target.
pub fn selected_targets(loaded: &LoadedConfig, only: &[String]) -> Result<Vec<String>> {
    if loaded.config.targets.is_empty() {
        bail!(
            "no targets configured: add `targets:` to sdkgen.yaml (for example `targets: {{ typescript: {{ out: ./sdk-ts }} }}`)"
        );
    }
    if only.is_empty() {
        return Ok(loaded.config.targets.iter().filter(|(_, t)| t.enabled).map(|(k, _)| k.clone()).collect());
    }
    for name in only {
        if !loaded.config.targets.contains_key(name) {
            bail!(
                "unknown target `{name}`; configured: {}",
                loaded.config.targets.keys().cloned().collect::<Vec<_>>().join(", ")
            );
        }
    }
    Ok(only.to_vec())
}

/// Produces the files of one target without touching the disk.
pub fn emit_target(
    api: &Api,
    loaded: &LoadedConfig,
    registry: &Registry,
    name: &str,
    generator_version: &str,
) -> Result<(PathBuf, Vec<GeneratedFile>, Vec<String>)> {
    let target = &loaded.config.targets[name];
    let out_dir = loaded.resolve(target.out.as_deref().unwrap_or(&format!("./sdk-{name}")));
    let emitter_id = target.emitter.clone().unwrap_or_else(|| name.to_owned());
    if emitter_id == "plugin" {
        let command =
            target.command.as_ref().with_context(|| format!("targets.{name}.command is required for a plugin"))?;
        let request = PluginRequest { ir: api, target_name: name, target, generator_version };
        let response = run_plugin(command, &loaded.root, &request)?;
        return Ok((out_dir, response.files, response.warnings));
    }
    let emitter = registry.get(&emitter_id).with_context(|| {
        format!(
            "unknown emitter `{emitter_id}` for target `{name}`; available: {}, plugin",
            registry.iter().map(|e| e.id()).collect::<Vec<_>>().join(", ")
        )
    })?;
    let templates =
        Templates::new(emitter.templates(), target.templates.as_deref().map(|t| loaded.resolve(t)).as_deref())?;
    let ctx =
        EmitContext { api, target_name: name, target, templates: &templates, out_dir: &out_dir, generator_version };
    let files = emitter.emit(&ctx).with_context(|| format!("emitting target `{name}`"))?;
    Ok((out_dir, files, Vec::new()))
}

/// Emits and writes (or checks) one target.
pub fn run_target(
    api: &Api,
    loaded: &LoadedConfig,
    registry: &Registry,
    name: &str,
    mode: WriteMode,
    generator_version: &str,
) -> Result<TargetRun> {
    let (out_dir, files, warnings) = emit_target(api, loaded, registry, name, generator_version)?;
    let target = &loaded.config.targets[name];
    let report = apply_files(&out_dir, &files, &target.keep, target.clean, mode)?;
    Ok(TargetRun { name: name.to_owned(), out_dir, report, warnings })
}
