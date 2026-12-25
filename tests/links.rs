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
[ "$1" = "-m" ] && { echo "$@" >> "$venv/log"; exit 1; }
shift 5
echo "call $*" >> "$venv/log"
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

/// Makes the manifest stale and calls the command with `CLAPSHIM_AUTO_REFRESH=1`. Returns the sorted
/// arguments of all calls of Python, once the exporter has run.
fn stale_call(shim: &Path, venv: &Path) -> Vec<String> {
    let path = venv.join("share/clapshim/demo.json");
    let mut manifest: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    manifest["watched_files"] = json!([{"path": "/missing", "mtime_ns": 1}]);
    std::fs::write(&path, manifest.to_string()).unwrap();
    let mut command = Command::new(shim);
    command
        .arg("x")
        .env("PATH", "/usr/bin:/bin")
        .env("CLAPSHIM_AUTO_REFRESH", "1");
    assert_eq!(command.output().unwrap().stdout, b"venv: x\n");
    loop {
        let log = std::fs::read_to_string(venv.join("log")).unwrap_or_default();
        let mut calls: Vec<String> = log.lines().map(str::to_string).collect();
        if calls.len() > 5 || calls.len() > 1 && calls.iter().any(|c| c.starts_with("-m ")) {
            calls.sort();
            return calls;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_background_refresh_runs_the_exporter_once() {
    for is_copy in [false, true] {
        let dir = TempDir::new().unwrap();
        let shim = wrap(dir.path(), "venv");
        std::fs::write(dir.path().join("venv/bin/.demo.clapshim-orig"), "").unwrap();
        if is_copy {
            // Failed before the fix: a copy, as on Windows, called itself again and again
            std::fs::remove_file(&shim).unwrap();
            copy_executable(Path::new(env!("CARGO_BIN_EXE_clapshim")), &shim);
        }
        let calls = stale_call(&shim, &dir.path().join("venv"));
        assert_eq!(calls.len(), 2, "{calls:?}");
        assert!(calls[0].starts_with("-m clinspector"), "{calls:?}");
        assert_eq!(calls[1], "call x");
    }
}

#[test]
#[cfg(target_os = "linux")]
fn the_program_is_not_the_parent_of_a_background_refresh() {
    // Failed before the fix: `os.wait()` in the program returned the refresh.
    if !Path::new("/proc/thread-self/children").exists() {
        return; // an option of the kernel
    }
    let dir = TempDir::new().unwrap();
    let shim = wrap(dir.path(), "venv");
    let venv = dir.path().join("venv");
    std::fs::write(venv.join("bin/.demo.clapshim-orig"), "").unwrap();
    let plain = venv.join("python.txt");
    let script = "#!/bin/sh\n[ \"$1\" = \"-m\" ] && { sleep 1; exit 1; }\n\
                  cat /proc/$$/task/$$/children\n";
    std::fs::write(&plain, script).unwrap();
    std::fs::remove_file(venv.join("bin/python")).unwrap();
    copy_executable(&plain, &venv.join("bin/python"));
    let path = venv.join("share/clapshim/demo.json");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut manifest: serde_json::Value = serde_json::from_str(&text).unwrap();
    manifest["watched_files"] = json!([{"path": "/missing", "mtime_ns": 1}]);
    std::fs::write(&path, manifest.to_string()).unwrap();
    let out = Command::new(&shim)
        .env("PATH", "/usr/bin:/bin")
        .env("CLAPSHIM_AUTO_REFRESH", "1")
        .output()
        .unwrap();
    // `cat` is the only child
    let children = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(children.split_whitespace().count(), 1, "{children}");
}
