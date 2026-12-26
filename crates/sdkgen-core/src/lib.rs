//! Core of sdkgen: configuration, OpenAPI loading, the language-neutral IR and the emitter interface.
//!
//! ```text
//! sdkgen.yaml ─┐
//!              ├─► loader ─► Config ─┐
//! env, flags ──┘                     ├─► builder ─► Api (IR) ─► Emitter (typescript, rust, plugin) ─► files
//! openapi.json ─► spec ──────────────┘
//! ```

pub mod builder;
pub mod config;
pub mod emit;
pub mod ir;
pub mod loader;
pub mod naming;
pub mod pattern;
pub mod run;
pub mod spec;
pub mod support;

pub use builder::build;
pub use config::Config;
pub use emit::{EmitContext, Emitter, GeneratedFile, Registry, Templates};
pub use ir::Api;
pub use loader::{LoadOptions, LoadedConfig, load_config};
pub use spec::Spec;
