//! Options with an environment variable: the program reads the variable itself.

use std::path::Path;
use std::process::Command;

use serde_json::json;
use tempfile::TempDir;

/// The output of `demo ARGS` with `DEMO_NAME=from-env`; the program prints how it was started.
fn demo(args: &[&str]) -> String {
    let dir = TempDir::new().unwrap();
    let module = r#"import sys


def main():
    print("main", sys.argv[1:])


def hello(name, loud=False):
    print("hello", name, loud, sys.orig_argv[-2:])
"#;
    std::fs::write(dir.path().join("env_mod.py"), module).unwrap();
    let manifest = json!({
        "schema_version": 1,
        "name": "demo",
        "python": "python3",
        "entrypoint": {"module": "env_mod", "attr": "main"},
        "command": {
            "name": "demo",
            "dispatch": {"mode": "direct", "module": "env_mod", "qualname": "hello"},
            "params": [
                {"name": "name", "opts": ["--name"], "nargs": 1, "required": true,
                 "envvar": "DEMO_NAME"},
                {"name": "loud", "opts": ["--loud"], "is_flag": true, "default": false},
            ],
        },
    });
    let path = dir.path().join("demo.json");
    std::fs::write(&path, manifest.to_string()).unwrap();
    let out = Command::new(Path::new(env!("CARGO_BIN_EXE_clapshim")))
        .env("PYTHONPATH", dir.path())
        .env("DEMO_NAME", "from-env")
        .arg("run")
        .arg(&path)
        .arg("--")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn help_shows_the_variable_like_click() {
    // Failed before the fix: `[env: DEMO_NAME=from-env]`
    for flag in ["-h", "--help"] {
        let help = demo(&[flag]);
        assert!(help.contains("[env: DEMO_NAME]"), "{help}");
        assert!(!help.contains("from-env"), "{help}");
    }
}

#[test]
fn the_program_reads_the_variable_itself() {
    // Failed before the fix: the function was called with the value clapshim had read.
    assert_eq!(demo(&["--loud"]).trim(), "main ['--loud']");
    // An option on the command line still wins, and the command runs directly
    let direct = demo(&["--name", "x"]);
    assert!(direct.starts_with("hello x False"), "{direct}");
    assert!(!direct.contains("from-env"), "{direct}");
}
