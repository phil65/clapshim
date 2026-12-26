//! The program that wrapped commands link to has to stay.

#![cfg(unix)]

use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// A folder `bin` with a script `tool`, whose Python "exports" a fixed manifest.
fn setup() -> TempDir {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join("bin")).unwrap();
    let python = dir.path().join("python3");
    write_program(
        &python,
        r#"#!/bin/sh
printf '{"schema_version":1,"name":"tool","python":"%s","entrypoint":{"module":"m","attr":"f"},
"command":{"name":"tool"}}' "$0" > "$5"
"#,
    );
    let script = format!("#!{}\n", python.display());
    write_program(&dir.path().join("bin/tool"), &script);
    dir
}

fn write_program(path: &Path, text: &str) {
    std::fs::write(path.with_extension("txt"), text).unwrap();
    copy(&path.with_extension("txt"), path);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// With `cp`, so that this process never has a program open for writing: another test that starts
/// one at that moment would pass it on ("Text file busy"). `-f` replaces a copy that is read-only,
/// as the programs of a shared build cache are.
fn copy(from: &Path, to: &Path) {
    let mut cp = Command::new("cp");
    let status = cp.arg("-f").arg(from).arg(to).status().unwrap();
    assert!(status.success());
}

/// The exit code and the output of `clapshim` for the folder `bin`.
fn run(clapshim: &Path, dir: &TempDir, args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(clapshim)
        .args(args)
        .arg("--bin-dir")
        .arg(dir.path().join("bin"))
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code(), String::from_utf8(text).unwrap())
}

fn installed() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_clapshim"))
}

/// A clapshim that `uvx` has put into the cache of uv.
fn cached(dir: &TempDir) -> PathBuf {
    let bin = dir.path().join("cache/archive-v0/aBc/bin");
    std::fs::create_dir_all(&bin).unwrap();
    copy(installed(), &bin.join("clapshim"));
    bin.join("clapshim")
}

#[test]
fn commands_do_not_link_into_the_cache_of_uv() {
    // Failed before the fix: the command was gone after `uv cache prune`.
    let dir = setup();
    let tool = dir.path().join("bin/tool");
    let script = std::fs::read_to_string(&tool).unwrap();
    let (code, text) = run(&cached(&dir), &dir, &["wrap", "tool"]);
    assert!(text.contains("uv tool install clapshim"), "{text}");
    assert_eq!(code, Some(1));
    assert_eq!(std::fs::read_to_string(&tool).unwrap(), script);

    // A wrapped command keeps its link
    assert_eq!(run(installed(), &dir, &["wrap", "tool"]).0, Some(0));
    let (code, text) = run(&cached(&dir), &dir, &["refresh", "tool"]);
    assert_eq!(code, Some(0), "{text}");
    // `target` can be a link itself (a shared build cache)
    let installed = installed().canonicalize().unwrap();
    assert_eq!(std::fs::read_link(&tool).unwrap(), installed);
}

#[test]
fn doctor_reports_a_link_to_a_missing_clapshim() {
    // Failed before the fix: "ok", for example after `uv tool uninstall clapshim`.
    let dir = setup();
    let tool = dir.path().join("bin/tool");
    assert_eq!(run(installed(), &dir, &["wrap", "tool"]).0, Some(0));
    assert_eq!(run(installed(), &dir, &["doctor"]).0, Some(0));
    std::fs::remove_file(&tool).unwrap();
    symlink(dir.path().join("missing/clapshim"), &tool).unwrap();
    let (code, text) = run(installed(), &dir, &["doctor"]);
    assert!(text.contains("isn't there any more"), "{text}");
    assert_eq!(code, Some(1));
    assert_eq!(run(installed(), &dir, &["refresh", "tool"]).0, Some(0));
    assert_eq!(run(installed(), &dir, &["doctor"]).0, Some(0));
}
