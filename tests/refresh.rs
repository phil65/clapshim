//! `wrap`, `refresh` and `unwrap` must not lose working scripts and manifests.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use clapshim::manifest::Manifest;
use tempfile::TempDir;

/// A folder with commands of a fake Python, which "exports" what its file `export` contains, or
/// fails without one. The scripts print their content.
struct Env {
    dir: TempDir,
}

impl Env {
    fn new() -> Self {
        let env = Self {
            dir: TempDir::new().unwrap(),
        };
        std::fs::create_dir_all(env.bin()).unwrap();
        env.write_python("py");
        env.export(&manifest("object", "{}"));
        env
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn bin(&self) -> PathBuf {
        self.path().join("bin")
    }

    /// Writes a fake interpreter. `NAME.log` gets its arguments.
    fn write_python(&self, name: &str) -> PathBuf {
        let path = self.path().join(name);
        write_executable(
            &path,
            r#"#!/bin/sh
echo "$*" >> "$0.log"
[ "$1" = "-m" ] || { cat "$1"; exit; }
out=""; prev=""
for a in "$@"; do [ "$prev" = "-o" ] && out="$a"; prev="$a"; done
dir="$(dirname "$0")"
cat "$dir/export" > "$out" || { echo "export failed" >&2; exit 1; }
"#,
        );
        path
    }

    /// Sets the manifest that the next exports write.
    fn export(&self, manifest: &str) {
        std::fs::write(self.path().join("export"), manifest).unwrap();
    }

    fn install(&self, name: &str, content: &str) -> PathBuf {
        let script = self.bin().join(name);
        let python = self.path().join("py");
        write_executable(&script, &format!("#!{}\n{content}\n", python.display()));
        script
    }

    fn manifest_path(&self, name: &str) -> PathBuf {
        self.path().join(format!("share/clapshim/{name}.json"))
    }

    fn manifest(&self, name: &str) -> Manifest {
        Manifest::load(&self.manifest_path(name)).unwrap()
    }

    /// The last line of the script that a call of the command runs.
    fn call(&self, name: &str) -> String {
        let out = Command::new(self.bin().join(name))
            .current_dir("/")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", output(&out));
        output(&out).lines().last().unwrap_or_default().to_string()
    }
}

fn output(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn write_executable(path: &Path, content: &str) {
    let plain = path.with_extension("txt");
    std::fs::write(&plain, content).unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
    copy_executable(&plain, path);
    std::fs::remove_file(plain).unwrap();
}

/// With `cp`, so that this process never has the file open for writing: another test that starts a
/// program at that moment would pass it on ("Text file busy").
fn copy_executable(from: &Path, to: &Path) {
    let status = Command::new("cp").arg(from).arg(to).status().unwrap();
    assert!(status.success());
}

/// A manifest without entry point, so calls run the original script.
fn manifest(description: &str, dispatch: &str) -> String {
    let dispatch = match dispatch {
        "{}" => String::new(),
        other => format!(r#","dispatch":{other}"#),
    };
    format!(
        r#"{{"schema_version":1,"name":"tool","python":"python3","entrypoint":{{"module":"","attr":""}},"command":{{"name":"tool","description":"{description}"{dispatch}}}}}"#
    )
}

#[test]
fn a_relative_bin_dir_works_from_everywhere() {
    // Failed before the fix: the manifest had the relative path, so the command only worked in the
    // folder it was wrapped in.
    let env = Env::new();
    env.install("tool", "one");
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .args(["wrap", "tool", "--bin-dir", "bin"])
        .current_dir(env.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", output(&out));
    assert_eq!(env.call("tool"), "one");
    let script = env.manifest("tool").original_script.unwrap();
    assert!(Path::new(&script).is_absolute(), "{script}");
}
