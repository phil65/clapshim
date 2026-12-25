//! The original script runs with its own name and the options of its first line.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

/// Writes an executable file. `cp` copies it, so that this process never has it open for writing:
/// another test that starts a program at that moment would pass it on ("Text file busy").
fn write_program(path: &Path, text: &str) {
    let plain = path.with_extension("txt");
    std::fs::write(&plain, text).unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_file(path);
    let status = Command::new("cp").arg(&plain).arg(path).status().unwrap();
    assert!(status.success());
    std::fs::remove_file(plain).unwrap();
}

/// A folder `bin` and a Python. It runs scripts with the real one, and is the exporter of a manifest
/// with an entry point of the module `m` itself.
struct Setup {
    dir: TempDir,
}

const PYTHON: &str = r#"#!/bin/sh
[ "$1" = "-m" ] || exec python3 "$@"
name="$3"; out="$5"; text=""
for a in "$@"; do script="$a"; done
[ -n "$FROM_HELP" ] && text="$("$script" --help)"
printf '{"schema_version":1,"name":"%s","python":"%s","entrypoint":{"module":"%s","attr":"%s"},
"command":{"name":"%s","description":"%s","params":[{"name":"x","param_type_name":"argument"}]}}' \
  "$name" "$0" "$MODULE" "$MODULE" "$name" "$text" > "$out"
"#;

impl Setup {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        let setup = Self { dir };
        write_program(&setup.python(), PYTHON);
        setup
    }

    fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    fn python(&self) -> PathBuf {
        self.dir.path().join("python3")
    }

    fn clapshim(&self, command: &str, envs: &[(&str, &str)]) {
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .args([command, "tool", "--bin-dir"])
            .arg(self.bin())
            .envs(envs.iter().copied())
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    fn call(&self, args: &[&str]) -> Output {
        let mut command = Command::new(self.bin().join("tool"));
        command.env("PYTHONPATH", self.dir.path());
        command.args(args).output().unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_string()
}

#[test]
fn options_of_python_in_the_first_line_are_kept() {
    // Failed before the fix: `python -s` became `python`.
    let setup = Setup::new();
    let module = "import sys\n\ndef m():\n    print(sys.flags.no_user_site, sys.argv[1:])\n";
    std::fs::write(setup.dir.path().join("m.py"), module).unwrap();
    let first_line = format!("#!{} -s\n", setup.python().display());
    write_program(&setup.bin().join("tool"), &first_line);
    for command in ["wrap", "refresh"] {
        setup.clapshim(command, &[("MODULE", "m")]);
        let out = setup.call(&["a"]);
        assert_eq!(text(&out.stdout), "1 ['a']", "{out:?}");
    }
}
