//! Wrapped commands called in other ways than by their path.

#![cfg(unix)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::json;
use tempfile::TempDir;

/// A wrapped command `demo` in `venv/bin`. Its Python prints `NAME: ARGS`.
fn wrap(root: &Path, name: &str) -> PathBuf {
    let venv = root.join(name);
    std::fs::create_dir_all(venv.join("bin")).unwrap();
    std::fs::create_dir_all(venv.join("share/clapshim")).unwrap();
    let python = venv.join("bin/python");
    let script = r#"#!/bin/sh
venv="$(dirname "$(dirname "$0")")"
echo "$@" >> "$venv/log"
[ "$1" = "-m" ] && exit 1
shift 5
echo "$(basename "$venv"): $*"
"#;
    let plain = venv.join("python.txt");
    std::fs::write(&plain, script).unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
    copy_executable(&plain, &python);
    let manifest = json!({
        "schema_version": 1,
        "name": "demo",
        "python": python,
        "entrypoint": {"module": "demo", "attr": "main"},
        "command": {"name": "demo", "params": [
            {"name": "word", "param_type_name": "argument"}]},
    });
    let path = venv.join("share/clapshim/demo.json");
    std::fs::write(path, manifest.to_string()).unwrap();
    let shim = venv.join("bin/demo");
    symlink(env!("CARGO_BIN_EXE_clapshim"), &shim).unwrap();
    shim
}

/// With `cp`, so that this process never has the file open for writing: another test that starts a
/// program at that moment would pass it on ("Text file busy").
fn copy_executable(from: &Path, to: &Path) {
    let status = Command::new("cp").arg(from).arg(to).status().unwrap();
    assert!(status.success());
}

fn call(program: &Path, venv: &Path) -> String {
    let out: Output = Command::new(program)
        .env("VIRTUAL_ENV", venv)
        .env("PATH", "/usr/bin:/bin")
        .arg("x")
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    String::from_utf8(text).unwrap().trim().to_string()
}

#[test]
fn links_to_a_wrapped_command_work() {
    // Failed before the fix: the manifest was only looked for next to the link and in the active
    // environment.
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let shim = wrap(root, "venv");
    let links = root.join("links");
    std::fs::create_dir_all(&links).unwrap();
    symlink("../venv/bin/demo", links.join("demo")).unwrap();
    symlink("demo", links.join("d")).unwrap();
    symlink(&shim, links.join("absolute")).unwrap();
    symlink("../venv/bin", links.join("folder")).unwrap();
    let no_venv = root.join("missing");
    for path in ["demo", "d", "absolute", "folder/demo"] {
        assert_eq!(call(&links.join(path), &no_venv), "venv: x", "{path}");
    }

    // The link counts, not a command with the same name in the active environment
    wrap(root, "other");
    assert_eq!(call(&links.join("demo"), &root.join("other")), "venv: x");
    // which is still used without a link to a wrapped command
    let bare = root.join("bare");
    std::fs::create_dir_all(&bare).unwrap();
    symlink(env!("CARGO_BIN_EXE_clapshim"), bare.join("demo")).unwrap();
    assert_eq!(call(&bare.join("demo"), &root.join("other")), "other: x");
    assert!(call(&bare.join("demo"), &no_venv).contains("no manifest found for 'demo'"));

    // no endless loop
    symlink("b", links.join("a")).unwrap();
    symlink("a", links.join("b")).unwrap();
    assert!(Command::new(links.join("a")).output().is_err());
}
