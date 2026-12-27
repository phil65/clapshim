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
    crate::escape::check_name(manifest)?; // it's written to Cargo.toml without escapes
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
        version = cargo_version(manifest.version.as_deref().unwrap_or("0.1.0")),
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

/// A version Cargo accepts: three numbers without leading zeros. Whatever else a Python version has
/// goes into the build metadata: `1.0` is `1.0.0`, `2024.01.5.post1` is `2024.1.5+post1`.
fn cargo_version(version: &str) -> String {
    let version = version.trim();
    if is_cargo_version(version) {
        return version.to_string(); // also `1.0.0-alpha.1`, a pre-release
    }
    // the epoch in `1!2.0`
    let (_, version) = version.split_once('!').unwrap_or(("", version));
    let mut rest = version.strip_prefix('v').unwrap_or(version);
    let mut numbers = [0_u64; 3];
    for number in &mut numbers {
        let end = rest.find(|c: char| !c.is_ascii_digit());
        let (digits, after) = rest.split_at(end.unwrap_or(rest.len()));
        let Ok(value) = digits.parse() else {
            break; // no number, or one that is too large
        };
        *number = value;
        rest = after;
        match after.strip_prefix('.') {
            Some(next) if next.starts_with(|c: char| c.is_ascii_digit()) => rest = next,
            _ => break,
        }
    }
    let [major, minor, patch] = numbers;
    let is_separator = |c: char| !c.is_ascii_alphanumeric() && c != '-';
    let build: Vec<&str> = rest.split(is_separator).filter(|p| !p.is_empty()).collect();
    match build.is_empty() {
        true => format!("{major}.{minor}.{patch}"),
        false => format!("{major}.{minor}.{patch}+{}", build.join(".")),
    }
}

/// Whether it's a semantic version, such as `1.0.0-alpha.1+b5`.
fn is_cargo_version(version: &str) -> bool {
    let is_number = |part: &str| {
        let is_plain = part == "0" || !part.starts_with('0');
        is_plain && part.bytes().all(|b| b.is_ascii_digit()) && part.parse::<u64>().is_ok()
    };
    let is_word = |part: &str| {
        !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    let is_build = |part: &str| part.split('.').all(is_word);
    let is_pre = |part: &str| {
        let is_digits = |word: &str| word.bytes().all(|b| b.is_ascii_digit());
        let mut words = part.split('.');
        words.all(|word| {
            is_word(word) && (!is_digits(word) || word == "0" || !word.starts_with('0'))
        })
    };
    let (rest, build) = version.split_once('+').unzip();
    let (numbers, pre) = rest.unwrap_or(version).split_once('-').unzip();
    let numbers = numbers.or(rest).unwrap_or(version);
    numbers.split('.').count() == 3
        && numbers.split('.').all(is_number)
        && pre.is_none_or(is_pre)
        && build.is_none_or(is_build)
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
    } else if out.starts_with('-') {
        format!("cli{out}")
    } else if !out.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
        format!("cli-{out}")
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_versions_become_cargo_versions() {
        for (python, cargo) in [
            ("1.2.3", "1.2.3"),
            ("0.10.0", "0.10.0"),
            ("1.0.0-alpha.1", "1.0.0-alpha.1"),
            ("1.0.0-rc.1+b5.01", "1.0.0-rc.1+b5.01"),
            ("1.0.0-2-g12ab", "1.0.0-2-g12ab"),
            // Failed before the fix: Cargo rejects all of these
            ("1.0", "1.0.0"),
            ("7", "7.0.0"),
            ("2.0.0rc1", "2.0.0+rc1"),
            ("2.0b1", "2.0.0+b1"),
            ("2026.1.post1", "2026.1.0+post1"),
            ("2024.01.5", "2024.1.5"),
            ("1.2.3.4", "1.2.3+4"),
            ("1.2.3.dev4+g12ab.d2024", "1.2.3+dev4.g12ab.d2024"),
            ("1!2.0", "2.0.0"),
            (
                "99999999999999999999999.1",
                "0.0.0+99999999999999999999999.1",
            ),
            ("1.0.0-01", "1.0.0+-01"),
            ("1.0.0-", "1.0.0+-"),
            ("1.0.0-a..b", "1.0.0+-a.b"),
            ("1.0.0+a_b", "1.0.0+a.b"),
            ("unknown", "0.0.0+unknown"),
            ("", "0.0.0"),
        ] {
            assert_eq!(cargo_version(python), cargo, "{python}");
        }
    }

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

    #[test]
    fn crate_name_is_valid_for_commands_starting_with_digit_or_symbol() {
        for (input, expected) in [
            ("2to3", "cli-2to3"),
            ("@tool", "cli-tool"),
            ("-foo", "cli-foo"),
            ("_tool", "_tool"),
            ("", "cli"),
            ("demo", "demo"),
        ] {
            assert_eq!(sanitize_crate_name(input), expected, "{input}");
        }

        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "name": "2to3",
            "python": "python3",
            "entrypoint": {"module": "lib2to3.main", "attr": "main"},
            "command": {"name": "2to3"},
        }))
        .unwrap();
        let out = tempfile::TempDir::new().unwrap();
        generate_standalone_project(&manifest, out.path(), false).unwrap();
        let cargo_toml = std::fs::read_to_string(out.path().join("Cargo.toml")).unwrap();
        assert!(
            cargo_toml.contains("name = \"cli-2to3-shim\""),
            "{cargo_toml}"
        );
        assert!(cargo_toml.contains("name = \"2to3\""), "{cargo_toml}");

        let meta = ProcessCommand::new("cargo")
            .args(["metadata", "--no-deps", "--format-version=1"])
            .current_dir(out.path())
            .output()
            .unwrap();
        assert!(
            meta.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&meta.stderr)
        );
    }
}
