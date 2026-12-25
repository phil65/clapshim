//! Dispatch behaviour that must match running the original Python console script.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::json;
use tempfile::TempDir;

fn clapshim_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_clapshim"))
}

/// A fake `click.exceptions` (the tests must not depend on click being installed) and a
/// module with direct-dispatch callbacks returning values / raising Click exceptions.
fn write_python_fixtures(dir: &Path) {
    let click = dir.join("click");
    std::fs::create_dir_all(&click).unwrap();
    std::fs::write(click.join("__init__.py"), "").unwrap();
    std::fs::write(
        click.join("exceptions.py"),
        r#"import sys


class ClickException(Exception):
    exit_code = 1

    def show(self):
        print(f"Error: {self}", file=sys.stderr)


class UsageError(ClickException):
    exit_code = 2


class Abort(RuntimeError):
    pass


class Exit(RuntimeError):
    def __init__(self, code=0):
        self.exit_code = code
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("sem_mod.py"),
        r#"import sys

import click.exceptions


def returns_int(mode: str = "int"):
    print("ran")
    if mode == "none":
        return None
    return 3 if mode == "int" else True


def raises(kind: str = "exit"):
    if kind == "exit":
        raise click.exceptions.Exit(4)
    if kind == "usage":
        raise click.exceptions.UsageError("bad usage")
    if kind == "abort":
        raise click.exceptions.Abort()
    raise ValueError("plain error")


def main():
    if sys.argv[1:] == ["pt", "fail"]:
        return "fatal: boom"
    print(repr(sys.argv))
"#,
    )
    .unwrap();
}

fn write_manifest(dir: &Path) -> std::path::PathBuf {
    let manifest = json!({
        "schema_version": 1,
        "name": "semtool",
        "python": "python3",
        "entrypoint": {"module": "sem_mod", "attr": "main"},
        "command": {
            "name": "semtool",
            "subcommands": {
                "ret": {
                    "name": "ret",
                    "dispatch": {"mode": "direct", "module": "sem_mod", "qualname": "returns_int"},
                    "params": [{"name": "mode", "opts": ["--mode"], "default": "int"}]
                },
                "raise": {
                    "name": "raise",
                    "dispatch": {"mode": "direct", "module": "sem_mod", "qualname": "raises"},
                    "params": [{"name": "kind", "opts": ["--kind"], "default": "exit"}]
                },
                // An older clinspector marked Click feature switches (`--upper` / `--lower`
                // both set `transform`) direct
                "switch": {
                    "name": "switch",
                    "dispatch": {"mode": "direct", "module": "sem_mod", "qualname": "returns_int"},
                    "params": [
                        {"name": "transform", "opts": ["--upper"], "is_flag": true,
                         "flag_value": true, "flag_value_json": "upper"},
                        {"name": "transform", "opts": ["--lower"], "is_flag": true,
                         "flag_value": true, "flag_value_json": "lower", "default": "lower"}
                    ]
                },
                "pt": {
                    "name": "pt",
                    "dispatch": {"mode": "passthrough"},
                    "params": [{"name": "arg", "param_type_name": "argument"}]
                }
            }
        }
    });
    let path = dir.join("semtool.json");
    std::fs::write(&path, serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
    path
}

fn run(manifest: &Path, pythonpath: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(clapshim_bin())
        .env("PYTHONPATH", pythonpath)
        .current_dir(cwd)
        .arg("run")
        .arg(manifest)
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn modules_in_the_working_directory_do_not_shadow_imports() {
    // Failed before the fix: `python -c` puts the working directory first on sys.path, so a
    // `json.py` / `importlib.py` there replaced the stdlib modules of the dispatch snippets
    // (and could shadow the CLI's own packages); a console script never imports from the cwd.
    let tmp = TempDir::new().unwrap();
    let py_dir = tmp.path().join("py");
    std::fs::create_dir_all(&py_dir).unwrap();
    write_python_fixtures(&py_dir);
    let manifest = write_manifest(tmp.path());
    let cwd = tmp.path().join("untrusted");
    std::fs::create_dir_all(&cwd).unwrap();
    for name in ["json", "importlib", "pathlib", "sem_mod"] {
        std::fs::write(
            cwd.join(format!("{name}.py")),
            format!("raise SystemExit('shadowed by cwd {name}.py')\n"),
        )
        .unwrap();
    }

    for args in [&["ret", "--mode", "none"][..], &["pt", "x"][..]] {
        let out = run(&manifest, &py_dir, &cwd, args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("shadowed"), "{args:?}: {stderr}");
        assert!(out.status.success(), "{args:?}: {stderr}");
    }
}

#[test]
fn direct_dispatch_ignores_return_values_like_click() {
    // Failed before the fix: an int (or bool) returned by a Click/Typer callback became the
    // exit code; Click's standalone mode ignores the return value and exits 0.
    let tmp = TempDir::new().unwrap();
    write_python_fixtures(tmp.path());
    let manifest = write_manifest(tmp.path());

    for mode in ["int", "bool"] {
        let out = run(&manifest, tmp.path(), tmp.path(), &["ret", "--mode", mode]);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{mode}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ran\n");
    }
}

#[test]
fn direct_dispatch_handles_click_exceptions_like_click() {
    // Failed before the fix: `raise typer.Exit(4)` / `click.UsageError(...)` / `Abort()` in a
    // directly dispatched callback ended in a Python traceback with exit code 1.
    let tmp = TempDir::new().unwrap();
    write_python_fixtures(tmp.path());
    let manifest = write_manifest(tmp.path());

    let cases = [
        ("exit", 4, ""),
        ("usage", 2, "Error: bad usage"),
        ("abort", 1, "Aborted!"),
    ];
    for (kind, code, message) in cases {
        let out = run(
            &manifest,
            tmp.path(),
            tmp.path(),
            &["raise", "--kind", kind],
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{kind}: {stderr}");
        assert!(!stderr.contains("Traceback"), "{kind}: {stderr}");
        assert!(stderr.contains(message), "{kind}: {stderr}");
    }

    // Other exceptions still surface as tracebacks, like under Click.
    let out = run(
        &manifest,
        tmp.path(),
        tmp.path(),
        &["raise", "--kind", "other"],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("ValueError: plain error"));
}

#[cfg(unix)]
#[test]
fn non_utf8_arguments_pass_through_losslessly() {
    // Failed before the fix: `std::env::args()` panicked (exit 101) on an argument that is not
    // valid UTF-8, e.g. a Latin-1 file name; Python receives it via surrogateescape.
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    let share_dir = tmp.path().join("share").join("clapshim");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&share_dir).unwrap();
    write_python_fixtures(tmp.path());
    let manifest = write_manifest(tmp.path());
    std::fs::rename(&manifest, share_dir.join("semtool.json")).unwrap();
    let link = bin_dir.join("semtool");
    std::os::unix::fs::symlink(clapshim_bin(), &link).unwrap();

    let out = Command::new(&link)
        .env("PYTHONPATH", tmp.path())
        .arg("pt")
        .arg(OsStr::from_bytes(b"caf\xe9"))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!(r"['{}', 'pt', 'caf\udce9']", link.display())
    );
}

#[test]
fn passthrough_exits_like_the_console_script() {
    // Failed before the fix: a non-int return value of the entrypoint (an error message, as
    // `sys.exit(main())` scripts use) exited 0; the console script prints it and exits 1.
    let tmp = TempDir::new().unwrap();
    write_python_fixtures(tmp.path());
    let manifest = write_manifest(tmp.path());

    let out = run(&manifest, tmp.path(), tmp.path(), &["pt", "fail"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "fatal: boom");
    let ok = run(&manifest, tmp.path(), tmp.path(), &["pt", "x"]);
    assert_eq!(ok.status.code(), Some(0));
}

#[test]
fn options_sharing_a_parameter_pass_through() {
    // Failed before the fix: two options with one parameter name gave clap duplicate argument
    // ids (a panic in debug builds), and direct dispatch could only pass one of them.
    let tmp = TempDir::new().unwrap();
    write_python_fixtures(tmp.path());
    let manifest = write_manifest(tmp.path());

    let out = run(&manifest, tmp.path(), tmp.path(), &["switch", "--upper"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "['semtool', 'switch', '--upper']"
    );
}
