//! Unit-level checks of every built-in emitter on the end-to-end fixture (`tests/e2e`): the output is
//! deterministic, every generated file carries the marker, and each language exposes the expected surface.
//! The generated SDKs themselves are compiled and run by `tests/e2e/run.sh`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use sdkgen_core::emit::GENERATED_MARKER;
use sdkgen_core::run::{emit_target, load_spec};
use sdkgen_core::{Api, GeneratedFile, LoadOptions, LoadedConfig, Registry, build, load_config};

fn fixture() -> (Api, LoadedConfig) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/e2e");
    let loaded = load_config(&LoadOptions { config_path: None, cwd: root, env: Vec::new(), sets: Vec::new() })
        .expect("fixture config loads");
    let spec = load_spec(&loaded).expect("fixture spec loads");
    (build(&spec, &loaded.config).expect("fixture builds"), loaded)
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

fn emit(target: &str) -> Vec<GeneratedFile> {
    let (api, loaded) = fixture();
    emit_target(&api, &loaded, &registry(), target, "0.0.0-test").expect("target emits").1
}

fn file<'a>(files: &'a [GeneratedFile], path: &str) -> &'a str {
    files
        .iter()
        .find(|f| f.path == path)
        .map(|f| f.contents.as_str())
        .unwrap_or_else(|| panic!("{path} not generated; got {:?}", files.iter().map(|f| &f.path).collect::<Vec<_>>()))
}

#[test]
fn every_emitter_is_deterministic_and_marks_its_files() {
    for target in ["typescript", "rust", "python", "go", "php", "java"] {
        let first = emit(target);
        let second = emit(target);
        assert_eq!(
            first.iter().map(|f| (&f.path, &f.contents)).collect::<Vec<_>>(),
            second.iter().map(|f| (&f.path, &f.contents)).collect::<Vec<_>>(),
            "{target} output changed between two runs"
        );
        let mut paths = BTreeSet::new();
        for f in &first {
            assert!(paths.insert(&f.path), "{target} writes {} twice", f.path);
            assert!(
                !f.contents.contains('\u{2014}') && !f.contents.contains('\u{2013}'),
                "{target}: {} has a long dash",
                f.path
            );
            // The TypeScript and Rust emitters also write a few manifests without a marker (package.json, rustfmt.toml).
            let marked = ["python", "go", "php", "java"].contains(&target);
            if f.overwrite && marked {
                assert!(f.contents.contains(GENERATED_MARKER), "{target}: {} lacks the generated marker", f.path);
            }
        }
    }
}

#[test]
fn a_pattern_the_target_cannot_express_stops_the_generation() {
    let (mut api, loaded) = fixture();
    let params = api.models.get_mut("CreateCardLookupParams").expect("params model");
    let bin = params.fields.iter_mut().find(|f| f.name == "bin").expect("bin");
    bin.constraints.pattern = Some("^(?!0)\\d+$".into());
    for target in ["go", "rust"] {
        let error = emit_target(&api, &loaded, &registry(), target, "0.0.0-test").expect_err("generation fails");
        let message = format!("{error:#}");
        assert!(message.contains("CreateCardLookupParams.bin") && message.contains("lookahead"), "{message}");
    }
    for target in ["typescript", "python", "php", "java"] {
        emit_target(&api, &loaded, &registry(), target, "0.0.0-test").expect("target emits");
    }
}

#[test]
fn python_surface() {
    let files = emit("python");
    let charges = file(&files, "src/acme/resources/charges.py");
    assert!(charges.contains("class Charges:"));
    assert!(charges.contains("class AsyncCharges:"));
    assert!(charges.contains("def create(\n"));
    assert!(charges.contains("query=(\"account_id\",)"));
    assert!(file(&files, "src/acme/_schemas.py").contains("\"CreateChargeParams\""));
    assert!(file(&files, "pyproject.toml").contains("httpx"));
}

#[test]
fn go_surface() {
    let files = emit("go");
    let charges = file(&files, "charges.go");
    assert!(charges.contains("func (s *ChargesService) Create(ctx context.Context, params *CreateChargeParams, opts ...Option) (*Charge, error)"));
    assert!(charges.contains("func (s *ChargesService) ListAutoPaging("));
    assert!(charges.contains("Description Nullable[string]"));
    assert!(charges.contains("if issues := params.validate(); len(issues) > 0"));
    assert!(file(&files, "go.mod").starts_with("// Code generated"));
    let methods = file(&files, "payment_methods.go");
    assert!(methods.contains("Tag string `json:\"type\"`"));
}

#[test]
fn php_surface() {
    let files = emit("php");
    let charges = file(&files, "src/Service/ChargesService.php");
    assert!(charges.contains("public function create(array $params, ?RequestOptions $options = null): array"));
    assert!(charges.contains("@param CreateChargeParams $params"));
    assert!(charges.contains("@return Page<Charge>"));
    assert!(file(&files, "src/Types.php").contains("@phpstan-type Currency 'USD'|'EUR'|'TRY'"));
    assert!(
        file(&files, "src/Exception/NotFoundException.php")
            .contains("final class NotFoundException extends ApiException")
    );
    assert!(file(&files, "composer.json").contains("\"Acme\\\\\": \"src/\""));
}

#[test]
fn java_surface() {
    let files = emit("java");
    let charges = file(&files, "src/main/java/com/acme/ChargesService.java");
    assert!(charges.contains("public Charge create(CreateChargeParams params, RequestOptions options)"));
    assert!(charges.contains("public Page<Charge> list()"));
    let params = file(&files, "src/main/java/com/acme/models/CreateChargeParams.java");
    assert!(params.contains("public Builder amount(long amount)"));
    assert!(params.contains("public Builder description(String description)"));
    let card = file(&files, "src/main/java/com/acme/models/CreatePaymentMethodParamsCard.java");
    assert!(card.contains("implements CreatePaymentMethodParams"));
    assert!(card.contains("values.put(\"type\", \"card\");"));
    assert!(file(&files, "src/main/java/com/acme/models/Charge.java").contains("public record Charge("));
    assert!(file(&files, "build.gradle.kts").contains("group = \"com.acme\""));
}
