use std::path::Path;
use std::process::Command as ProcessCommand;

use crate::manifest::{Error, Manifest, Result};

/// Emit a standalone single-binary Rust crate wrapping `manifest` (embeds the JSON manifest at
/// compile time via `include_str!`), and optionally compile it with `cargo build --release`.
pub fn generate_standalone_project(
    manifest: &Manifest,
    out_dir: &Path,
    compile: bool,
) -> Result<()> {
    std::fs::create_dir_all(out_dir.join("src"))?;

    let manifest_json = serde_json::to_string_pretty(manifest)?;
    std::fs::write(out_dir.join("manifest.json"), manifest_json)?;

    let crate_name = sanitize_crate_name(&manifest.name);
    let cargo_toml = format!(
        r#"[package]
name = "{crate_name}-shim"
version = "{version}"
edition = "2024"

[[bin]]
name = "{bin_name}"
path = "src/main.rs"

[dependencies]
clapshim = "{clapshim_version}"
serde_json = "1.0"
"#,
        crate_name = crate_name,
        // The library version that matches this manifest's schema and the template's API
        clapshim_version = env!("CARGO_PKG_VERSION"),
        version = manifest.version.as_deref().unwrap_or("0.1.0"),
        bin_name = manifest.name,
    );
    std::fs::write(out_dir.join("Cargo.toml"), cargo_toml)?;

    let main_rs = r#"use std::process::ExitCode;

use clapshim::manifest::Manifest;

const EMBEDDED_MANIFEST: &str = include_str!("../manifest.json");

fn main() -> ExitCode {
    let manifest: Manifest =
        serde_json::from_str(EMBEDDED_MANIFEST).expect("embedded manifest is valid JSON");
    // `args_os`: `args` would panic on an argument that is not valid Unicode
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    clapshim::dispatch_os_args(&manifest, &raw_args, None)
}
"#;
    std::fs::write(out_dir.join("src").join("main.rs"), main_rs)?;

    if compile {
        let status = ProcessCommand::new("cargo")
            .args(["build", "--release"])
            .current_dir(out_dir)
            .status()?;
        if !status.success() {
            return Err(Error::Message(format!(
                "`cargo build --release` failed in {}",
                out_dir.display()
            )));
        }
    }
    Ok(())
}

fn sanitize_crate_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push('-');
        }
    }
    if out.is_empty() {
        "cli".to_string()
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_main_reads_os_args_from_the_matching_library_version() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "name": "demo",
            "python": "python3",
            "entrypoint": {"module": "demo", "attr": "main"},
            "command": {"name": "demo"},
        }))
        .unwrap();
        let out = tempfile::TempDir::new().unwrap();
        generate_standalone_project(&manifest, out.path(), false).unwrap();
        let main_rs = std::fs::read_to_string(out.path().join("src/main.rs")).unwrap();
        // `std::env::args()` panics (exit 101) on a non-UTF-8 argument
        assert!(!main_rs.contains("env::args()"));
        assert!(main_rs.contains("clapshim::dispatch_os_args("));
        let cargo_toml = std::fs::read_to_string(out.path().join("Cargo.toml")).unwrap();
        let dep = format!("clapshim = \"{}\"", env!("CARGO_PKG_VERSION"));
        assert!(cargo_toml.contains(&dep), "{cargo_toml}");
    }
}
