//! `refresh` must export with the options the command was wrapped with.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use clapshim::manifest::Manifest;
use tempfile::TempDir;

fn clapshim_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_clapshim"))
}

/// A fake Python that "exports" a manifest recording the exporter arguments in `description`.
fn write_fake_python(path: &Path) {
    std::fs::write(
        path,
        r#"#!/bin/sh
out=""; prev=""
for a in "$@"; do [ "$prev" = "-o" ] && out="$a"; prev="$a"; done
printf '{"schema_version":1,"name":"tool","python":"%s","entrypoint":{"module":"","attr":""},"command":{"name":"tool","description":"%s"}}' "$0" "$*" > "$out"
"#,
    )
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn exporter_args(tmp: &Path) -> String {
    let manifest = Manifest::load(&tmp.join("share").join("clapshim").join("tool.json")).unwrap();
    manifest.command.description
}

fn clapshim(args: &[&str]) {
    let out = Command::new(clapshim_bin()).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn refresh_keeps_the_wrap_options() {
    // Failed before the fix: `refresh` (also the background CLAPSHIM_AUTO_REFRESH one) exported
    // with default options, silently re-enabling direct dispatch after `wrap --no-direct` and
    // dropping `--app` / `--from-help`.
    let tmp = TempDir::new().unwrap();
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let fake_python = tmp.path().join("fakepy");
    write_fake_python(&fake_python);
    let script = bin.join("tool");
    std::fs::write(&script, format!("#!{}\n", fake_python.display())).unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let bin_str = bin.to_str().unwrap();

    clapshim(&[
        "wrap",
        "tool",
        "--bin-dir",
        bin_str,
        "--no-direct",
        "--app",
        "pkg.cli:app",
    ]);
    let wrapped = exporter_args(tmp.path());
    assert!(wrapped.contains("--app pkg.cli:app"), "{wrapped}");
    assert!(wrapped.contains("--no-direct"), "{wrapped}");

    clapshim(&["refresh", "tool", "--bin-dir", bin_str]);
    let refreshed = exporter_args(tmp.path());
    assert!(refreshed.contains("--app pkg.cli:app"), "{refreshed}");
    assert!(refreshed.contains("--no-direct"), "{refreshed}");

    clapshim(&["refresh", "--all", "--bin-dir", bin_str]);
    let refreshed_all = exporter_args(tmp.path());
    assert!(
        refreshed_all.contains("--app pkg.cli:app"),
        "{refreshed_all}"
    );
    assert!(refreshed_all.contains("--no-direct"), "{refreshed_all}");

    // A flag given to refresh is recorded too
    clapshim(&["refresh", "tool", "--bin-dir", bin_str, "--from-help"]);
    clapshim(&["refresh", "tool", "--bin-dir", bin_str]);
    assert!(exporter_args(tmp.path()).contains("--from-help"));
}
