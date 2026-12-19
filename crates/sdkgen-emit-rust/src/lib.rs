//! Rust emitter (in progress).
use sdkgen_core::{EmitContext, Emitter, GeneratedFile};

/// The Rust emitter.
pub struct RustEmitter;

impl Emitter for RustEmitter {
    fn id(&self) -> &'static str {
        "rust"
    }
    fn description(&self) -> &'static str {
        "Rust SDK"
    }
    fn templates(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn options(&self) -> &'static [(&'static str, &'static str, &'static str)] {
        &[]
    }
    fn emit(&self, _ctx: &EmitContext<'_>) -> anyhow::Result<Vec<GeneratedFile>> {
        Ok(Vec::new())
    }
}
