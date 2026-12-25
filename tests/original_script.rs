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

    fn manifest(&self) -> PathBuf {
        self.dir.path().join("share/clapshim/tool.json")
    }

    fn clapshim(&self, command: &str, envs: &[(&str, &str)]) {
        self.clapshim_with(command, &[], envs);
    }

    /// Wraps a script whose first line has another Python than the one of these tests.
    fn wrap_with_python(&self, envs: &[(&str, &str)]) {
        let python = self.python();
        self.clapshim_with("wrap", &["--python", python.to_str().unwrap()], envs);
    }

    fn clapshim_with(&self, command: &str, args: &[&str], envs: &[(&str, &str)]) {
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .args([command, "tool", "--bin-dir"])
            .arg(self.bin())
            .args(args)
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

#[test]
fn a_script_without_entry_point_keeps_its_name() {
    // Failed before the fix: `sys.argv[0]` was `.tool.clapshim-orig`, also in usage texts, and the
    // completion scripts of Click ran the program.
    let setup = Setup::new();
    let tool = setup.bin().join("tool");
    std::fs::write(setup.bin().join("helper.py"), "NAME = 'helper'\n").unwrap();
    let script = "\
import os, sys
if '--help' in sys.argv:
    sys.exit(print('usage:', os.path.basename(sys.argv[0])))
from helper import NAME
print(sys.argv, NAME, sys.flags.no_user_site, __name__, os.path.basename(__file__))
sys.exit(3)
";
    for (first_line, no_user_site) in [
        ("#!/usr/bin/env python3", 0),
        ("#!/usr/bin/env -S python3 -s", 1),
    ] {
        write_program(&tool, &format!("{first_line}\n{script}"));
        let from_help = [("FROM_HELP", "1")];
        setup.wrap_with_python(&from_help);
        for command in ["wrap", "refresh"] {
            if command == "refresh" {
                setup.clapshim(command, &from_help);
            }
            let out = setup.call(&["x"]);
            let expected = format!(
                "['{}', 'x'] helper {no_user_site} __main__ .tool.clapshim-orig",
                tool.display()
            );
            assert_eq!(text(&out.stdout), expected, "{out:?}");
            assert_eq!(out.status.code(), Some(3));
            let help = text(&setup.call(&["--help"]).stdout);
            assert!(help.starts_with("usage: tool\n"), "{command}: {help}");
        }
    }
}

#[test]
fn other_programs_are_started_as_before() {
    let setup = Setup::new();
    let script = "#!/bin/sh\necho \"$(basename \"$0\") $1\"\n";
    write_program(&setup.bin().join("tool"), script);
    setup.wrap_with_python(&[]);
    assert_eq!(text(&setup.call(&["x"]).stdout), ".tool.clapshim-orig x");
}

#[test]
fn an_unreadable_manifest_runs_the_original_script() {
    // Failed before the fix: every call ended with "failed to load" and exit code 1.
    let setup = Setup::new();
    let script = "#!/usr/bin/env python3\nimport sys\nprint(sys.argv[1:])\nsys.exit(3)\n";
    write_program(&setup.bin().join("tool"), script);
    setup.wrap_with_python(&[]);
    let good = std::fs::read_to_string(setup.manifest()).unwrap();
    let other_schema = good.replace(r#""schema_version": 1"#, r#""schema_version": 2"#);
    assert_ne!(good, other_schema);
    let backup = setup.bin().join(".tool.clapshim-orig");
    let away = setup.dir.path().join("away");
    for manifest in ["", &good[..20], &other_schema] {
        std::fs::write(setup.manifest(), manifest).unwrap();
        let out = setup.call(&["x", "--n"]);
        assert_eq!(text(&out.stdout), "['x', '--n']", "{out:?}");
        assert_eq!(out.status.code(), Some(3));
        let message = text(&out.stderr);
        assert!(message.contains("clapshim refresh tool"), "{message}");

        std::fs::rename(&backup, &away).unwrap();
        assert_eq!(setup.call(&[]).status.code(), Some(1));
        std::fs::rename(&away, &backup).unwrap();
    }
}

#[test]
fn refresh_keeps_the_options_in_a_manifest_of_another_version() {
    // Failed before the fix: `--no-direct` was forgotten.
    let setup = Setup::new();
    write_program(&setup.bin().join("tool"), "#!/usr/bin/env python3\n");
    let python = setup.python();
    let options = ["--no-direct", "--python", python.to_str().unwrap()];
    setup.clapshim_with("wrap", &options, &[]);
    let good = std::fs::read_to_string(setup.manifest()).unwrap();
    let other = good.replace(r#""schema_version": 1"#, r#""schema_version": 2"#);
    std::fs::write(setup.manifest(), other).unwrap();
    setup.clapshim("refresh", &[]);
    assert_eq!(std::fs::read_to_string(setup.manifest()).unwrap(), good);
}
