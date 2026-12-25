//! A directly called function has to behave like in the original program.
//!
//! The frameworks are small fakes: the tests must not depend on installed packages.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

const TYPER_EXCEPTIONS: &str = r#"
class Exit(RuntimeError):
    def __init__(self, code=0):
        self.exit_code = code


class Abort(RuntimeError):
    pass
"#;

const TYPER_CLICK_EXCEPTIONS: &str = r#"
import sys


class ClickException(Exception):
    exit_code = 1

    def show(self):
        print("plain", self, file=sys.stderr)


class BadParameter(ClickException):
    exit_code = 2
"#;

const TYPER_MAIN: &str = r#"
import typer.core

class Typer:
    rich_markup_mode = "rich"
"#;

const TYPER_MODELS: &str = r#"
class OptionInfo:
    def __init__(self, default):
        self.default = default
"#;

const TYPER_RICH: &str = r#"
import sys


def rich_format_error(exc):
    print("rich", exc, file=sys.stderr)


def rich_abort_error():
    print("rich Aborted.", file=sys.stderr)
"#;

const CYCLOPTS: &str = r#"
class App:
    def __call__(self):
        import sys

        print("app", sys.argv[1:])
        return 3
"#;

const DEMO: &str = r#"
import sys

import typer.main
import typer.models
import typer.exceptions
import typer._click.exceptions

app = typer.main.Typer()


def leave():
    raise typer.exceptions.Exit(3)


def abort():
    raise typer.exceptions.Abort()


def bad():
    raise typer._click.exceptions.BadParameter("nope")


def interrupt():
    raise KeyboardInterrupt


def many():
    for i in range(200000):
        print("line", i)


def argv(name="x"):
    print(sys.argv)


ARGV = list(sys.argv)


def import_argv():
    print(ARGV)


def edit(draft=None, on=None, tags=None, more=typer.models.OptionInfo(None), files=()):
    print([draft, on, tags, more, list(files)])


def count(files):
    print("direct", len(files))


def main():
    print("main", len(sys.argv) - 1)


def plain(draft, on, tags, more, files):
    print([draft, on, tags, more, files])
"#;

const CYCLO_DEMO: &str = r#"
import cyclopts

app = cyclopts.App()


def main():
    return app()


def check():
    print("direct")
"#;

struct Project {
    dir: TempDir,
}

impl Project {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        for (path, source) in [
            ("typer/__init__.py", ""),
            ("typer/exceptions.py", TYPER_EXCEPTIONS),
            ("typer/_click/__init__.py", ""),
            ("typer/_click/exceptions.py", TYPER_CLICK_EXCEPTIONS),
            ("typer/main.py", TYPER_MAIN),
            ("typer/models.py", TYPER_MODELS),
            ("typer/core.py", "HAS_RICH = True\n"),
            ("typer/rich_utils.py", TYPER_RICH),
            ("cyclopts.py", CYCLOPTS),
            ("demo_mod.py", DEMO),
            ("cyclo_mod.py", CYCLO_DEMO),
        ] {
            let path = dir.path().join("py").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source).unwrap();
        }
        std::fs::create_dir_all(dir.path().join("bin")).unwrap();
        std::fs::create_dir_all(dir.path().join("share/clapshim")).unwrap();
        Self { dir }
    }

    /// Wraps a program `demo` whose only command calls `function` directly.
    fn wrap(&self, module: &str, app: &str, function: &str, params: Value) -> PathBuf {
        let manifest = json!({
            "schema_version": 1,
            "name": "demo",
            "python": "python3",
            "entrypoint": {"module": module, "attr": app},
            "command": {
                "name": "demo",
                "dispatch": {"mode": "direct", "module": module, "qualname": function},
                "params": params,
            },
        });
        let path = self.dir.path().join("share/clapshim/demo.json");
        std::fs::write(path, manifest.to_string()).unwrap();
        let shim = self
            .dir
            .path()
            .join("bin")
            .join(format!("demo{}", std::env::consts::EXE_SUFFIX));
        if !shim.exists() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_clapshim"), &shim).unwrap();
            #[cfg(not(unix))]
            std::fs::copy(env!("CARGO_BIN_EXE_clapshim"), &shim).unwrap();
        }
        shim
    }

    fn python_path(&self) -> PathBuf {
        self.dir.path().join("py")
    }

    fn run(&self, shim: &Path, args: &[&str]) -> Output {
        Command::new(shim)
            .env("PYTHONPATH", self.python_path())
            .args(args)
            .output()
            .unwrap()
    }
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().replace("\r\n", "\n")
}

#[test]
fn exceptions_of_typer_end_like_in_typer() {
    // Failed before the fix: only `click.exceptions` was known, and Typer has its own classes since
    // 0.26. All of these ended in a traceback with exit code 1.
    let project = Project::new();
    for (function, code, stderr) in [
        ("leave", 3, ""),
        ("abort", 1, "rich Aborted."),
        ("bad", 2, "rich nope"),
        ("interrupt", 130, ""),
    ] {
        let shim = project.wrap("demo_mod", "app", function, json!([]));
        let out = project.run(&shim, &[]);
        assert_eq!(text(&out.stderr), stderr, "{function}");
        assert_eq!(out.status.code(), Some(code), "{function}");
    }
}

#[test]
fn cyclopts_programs_handle_the_return_values_themselves() {
    // Failed before the fix: the return value was dropped, so the exit code was 0.
    let project = Project::new();
    for app in ["app", "main"] {
        let params = json!([{"name": "n", "opts": ["-n"], "nargs": 1}]);
        let shim = project.wrap("cyclo_mod", app, "check", params);
        let out = project.run(&shim, &["-n", "1"]);
        assert_eq!(text(&out.stdout), "app ['-n', '1']");
        assert_eq!(out.status.code(), Some(3));
    }
}

#[test]
fn argv_is_the_one_of_the_program() {
    // Failed before the fix: `['-c', 'demo_mod', 'argv', '{"name":"x"}', '{}']`
    let project = Project::new();
    let params = json!([{"name": "name", "opts": ["--name"], "nargs": 1}]);
    for (function, params) in [("argv", params), ("import_argv", json!([]))] {
        let shim = project.wrap("demo_mod", "app", function, params.clone());
        let args: &[&str] = if function == "argv" {
            &["--name", "y"]
        } else {
            &[]
        };
        let out = project.run(&shim, args);
        let argv: Value = serde_json::from_str(&text(&out.stdout).replace('\'', "\"")).unwrap();
        let expected = shim.with_extension("");
        assert_eq!(argv[0], json!(expected));
        assert_eq!(argv.as_array().unwrap()[1..], *args);
    }
}

#[test]
fn parameters_that_are_not_given_keep_the_default_of_the_function() {
    // Failed before the fix: `None` became `False` for flags and `[]` for lists, so a program could
    // not tell that the option wasn't given.
    let project = Project::new();
    let params = json!([
        {"name": "draft", "opts": ["--draft"], "secondary_opts": ["--no-draft"], "is_flag": true},
        {"name": "on", "opts": ["--on"], "is_flag": true, "flag_value": true},
        {"name": "tags", "opts": ["--tag"], "multiple": true},
        {"name": "more", "opts": ["--more"], "multiple": true},
        {"name": "files", "param_type_name": "argument", "nargs": -1},
    ]);
    for (function, args, expected) in [
        ("edit", &[][..], "[None, None, None, None, []]"),
        (
            "edit",
            &["--no-draft", "--on", "--tag", "a", "--more", "b", "c"],
            "[False, True, ['a'], ['b'], ['c']]",
        ),
        // without a default, as in Click
        ("plain", &[], "[False, False, [], [], []]"),
    ] {
        let shim = project.wrap("demo_mod", "app", function, params.clone());
        let out = project.run(&shim, args);
        assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
    }
}

#[cfg(unix)]
#[test]
fn many_arguments_are_no_error() {
    // Failed before the fix: all arguments were one JSON argument, "Argument list too long"
    let project = Project::new();
    let params = json!([{"name": "files", "param_type_name": "argument", "nargs": -1}]);
    let shim = project.wrap("demo_mod", "main", "count", params);
    for (count, expected) in [(100, "direct 100"), (6000, "main 6000")] {
        let files: Vec<String> = (0..count)
            .map(|i| format!("d/file-with-a-name-{i:06}"))
            .collect();
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let out = project.run(&shim, &files);
        assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
    }
}

#[cfg(unix)]
#[test]
fn a_command_found_on_the_path_sees_its_whole_path() {
    // Failed before the fix: `sys.argv[0]` was only the name.
    let project = Project::new();
    let shim = project.wrap("demo_mod", "app", "argv", json!([]));
    let mut path = std::ffi::OsString::from(shim.parent().unwrap());
    path.push(":");
    path.push(std::env::var_os("PATH").unwrap());
    let out = Command::new("sh")
        .env("PYTHONPATH", project.python_path())
        .env("PATH", path)
        .args(["-c", "demo"])
        .output()
        .unwrap();
    assert_eq!(text(&out.stdout), format!("['{}']", shim.display()));
}

#[cfg(unix)]
#[test]
fn a_closed_pipe_is_no_error() {
    // Failed before the fix: a traceback of a BrokenPipeError and exit code 120.
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;

    let project = Project::new();
    let shim = project.wrap("demo_mod", "app", "many", json!([]));
    let mut child = Command::new(shim)
        .env("PYTHONPATH", project.python_path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    // reads the first line and closes the pipe
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let mut stderr = String::new();
    let mut pipe = child.stderr.take().unwrap();
    pipe.read_to_string(&mut stderr).unwrap();
    assert_eq!(line, "line 0\n");
    assert_eq!(stderr, "");
    assert_eq!(child.wait().unwrap().code(), Some(1));
}
