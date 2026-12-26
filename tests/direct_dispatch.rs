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

    def __call__(self):
        import sys

        print("app", sys.argv[1:])
"#;

const TYPER_MODELS: &str = r#"
class OptionInfo:
    def __init__(self, default=..., default_factory=None):
        self.default = default
        self.default_factory = default_factory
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

const CLICK: &str = r#"
class Group:
    def __call__(self):
        import sys

        print("app", sys.argv[1:])
"#;

const DEMO: &str = r#"
import enum
import os
import sys
from pathlib import Path
from typing import Annotated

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


def edit(
    draft: bool | None = None,
    on: bool | None = None,
    tags: list | None = None,
    more=typer.models.OptionInfo(None),
    files: list = (),
):
    print([draft, on, tags, more, list(files)])


def called(on=typer.models.OptionInfo(lambda: False), tags=()):
    print("direct", on)


def factory(on: Annotated[bool, typer.models.OptionInfo(default_factory=bool)], tags=()):
    print("direct", on)


def count(files):
    print("direct", len(files))


def main():
    print("main", len(sys.argv) - 1)


def plain(draft, on, tags, more, files):
    print([draft, on, tags, more, files])


def pack(
    root: Path = Path.cwd(),
    day: str = typer.models.OptionInfo(os.environ.get("DEMO_DAY", "monday")),
    tags: list[str] = [os.environ.get("DEMO_DAY", "monday")],
    level: int | None = int(os.environ["DEMO_LEVEL"]) if "DEMO_LEVEL" in os.environ else None,
):
    print("direct", root.name, day, tags, level)


class Color(enum.Enum):
    RED = "red"


def check(
    color: Color = "RED",
    nums: list[int] = ["1", "2"],
    mode: str = "FAST",
    level: int = int(os.environ.get("DEMO_LEVEL", "5")),
    some: list[int] | None = None,
):
    print("direct", color, nums, mode, level, some)


def convert(root: Path = os.environ.get("DEMO_ROOT", "."), size: float = 1):
    print("direct", repr(root), size)
"#;

const CYCLO_DEMO: &str = r#"
import cyclopts

app = cyclopts.App()


def main():
    return app()


def check():
    print("direct")
"#;

/// The functions can also be called from Python, so they have defaults of their own.
const CLICK_DEMO: &str = r#"
import click

app = click.Group()


def main():
    return app()


def lint(files=None, tags=("all",)):
    print("direct", files, tags)


def fix(files: list = None, tags: list = ("all",), size=(1, 2), on: bool = True):
    print("direct", files, tags, size, on)


def show(day, n=1):
    print("direct", day, n)


def build(output=False, files="out.txt"):
    print("direct", output, files)
"#;

/// Commands of a program whose other modules take long to load
const LAZY_DEMO: &str = r#"
import typer.models

def show(on: bool = typer.models.OptionInfo(None)):
    import sys

    print("direct", on, "lazy_app" in sys.modules)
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
            ("click.py", CLICK),
            ("click_mod.py", CLICK_DEMO),
            ("lazy_mod.py", LAZY_DEMO),
            (
                "lazy_app.py",
                "import typer.main\napp = typer.main.Typer()\n",
            ),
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

    /// Changes the manifest of the wrapped program.
    fn change(&self, change: impl FnOnce(&mut Value)) {
        let path = self.dir.path().join("share/clapshim/demo.json");
        let mut manifest: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        change(&mut manifest);
        std::fs::write(path, manifest.to_string()).unwrap();
    }

    /// Converts a value of the wrapped command, as the exporter writes it for `Path` and enums.
    fn coerce(&self, name: &str, tag: &str) {
        self.change(|manifest| {
            manifest["command"]["dispatch"]["coercions"][name] = json!(tag);
        });
    }

    fn python_path(&self) -> PathBuf {
        self.dir.path().join("py")
    }

    fn command(&self, shim: &Path, args: &[&str]) -> Command {
        let mut command = Command::new(shim);
        command.env("PYTHONPATH", self.python_path()).args(args);
        command
    }

    fn run(&self, shim: &Path, args: &[&str]) -> Output {
        self.command(shim, args).output().unwrap()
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

#[test]
fn only_the_program_calls_a_function_given_as_default() {
    // Without this, the function itself was the value: a flag was always on.
    let project = Project::new();
    let params = json!([
        {"name": "on", "opts": ["--on"], "secondary_opts": ["--no-on"], "is_flag": true},
        {"name": "tags", "opts": ["--tag"], "multiple": true},
    ]);
    for function in ["called", "factory"] {
        let shim = project.wrap("demo_mod", "app", function, params.clone());
        for (args, expected) in [
            (&["--tag", "a"][..], "app ['--tag', 'a']"),
            (&["--no-on"], "direct False"),
        ] {
            let out = project.run(&shim, args);
            assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
        }
    }
}

#[test]
fn click_does_not_pass_the_default_of_the_function() {
    // Click passes `()` for a list and its own default for a flag. Without this, `lint` got None
    // and `fix` ("all",) and True.
    let project = Project::new();
    let params = json!([
        {"name": "files", "opts": ["--file"], "multiple": true},
        {"name": "tags", "opts": ["--tag"], "multiple": true},
        {"name": "size", "opts": ["--size"], "nargs": 2},
        {"name": "on", "opts": ["--on"], "is_flag": true},
    ]);
    for (function, count, args, expected) in [
        ("lint", 2, &[][..], "direct [] []"),
        ("lint", 2, &["--tag", "a"], "direct [] ['a']"),
        // with annotations, it could also be a function for Typer
        ("fix", 4, &["--size", "1", "2"], "app ['--size', '1', '2']"),
    ] {
        for app in ["app", "main"] {
            let params = json!(params.as_array().unwrap()[..count]);
            let shim = project.wrap("click_mod", app, function, params);
            let out = project.run(&shim, args);
            assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
        }
    }
}

#[test]
fn defaults_are_the_ones_of_the_call() {
    // Failed before the fix: `Path.cwd()` was the folder in which `clapshim wrap` ran.
    let project = Project::new();
    let params = json!([
        {"name": "root", "opts": ["--root"], "type": "path", "default": "/wrapped"},
        {"name": "day", "opts": ["--day"], "default": "monday"},
        {"name": "tags", "opts": ["--tag"], "multiple": true, "default": ["monday"]},
        {"name": "level", "opts": ["--level"], "type": "int"},
    ]);
    let shim = project.wrap("demo_mod", "app", "pack", params);
    project.coerce("root", "path");
    let cwd = project.dir.path().join("here");
    std::fs::create_dir_all(&cwd).unwrap();
    for (args, env, expected) in [
        (
            &[][..],
            ("DEMO_DAY", "monday"),
            "direct here monday ['monday'] None",
        ),
        (
            &[],
            ("DEMO_DAY", "friday"),
            "direct here friday ['friday'] None",
        ),
        (
            &["--root", "x", "--day", "a", "--tag", "b"],
            ("DEMO_DAY", "friday"),
            "direct x a ['b'] None",
        ),
        // None at the time of the export: only the program knows the type
        (&["--day", "a"], ("DEMO_LEVEL", "3"), "app ['--day', 'a']"),
    ] {
        let mut command = project.command(&shim, args);
        let out = command.current_dir(&cwd).env(env.0, env.1).output();
        let out = out.unwrap();
        assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
    }
}

#[test]
fn the_program_converts_and_knows_its_defaults() {
    let project = Project::new();
    // Typer converts defaults, too. The manifest has them in the right form, unless they change.
    let params = json!([
        {"name": "root", "opts": ["--root"], "type": "path", "default": "."},
        {"name": "size", "opts": ["--size"], "type": "float", "default": 1},
    ]);
    let shim = project.wrap("demo_mod", "app", "convert", params);
    project.coerce("root", "path");
    let path = if cfg!(windows) { "Windows" } else { "Posix" };
    let expected = format!("direct {path}Path('.') 1.0");
    let out = project.run(&shim, &[]);
    assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
    // The defaults of Click's options are not in the function
    let params = json!([
        {"name": "day", "opts": ["--day"], "default": "monday"},
        {"name": "n", "opts": ["-n"], "type": "int", "default": 2},
    ]);
    let shim = project.wrap("click_mod", "app", "show", params);
    for (args, expected) in [
        (&["-n", "1"][..], "app ['-n', '1']"),
        (&["--day", "x"], "app ['--day', 'x']"),
        (&["--day", "x", "-n", "2"], "direct x 2"),
    ] {
        let out = project.run(&shim, args);
        assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
    }
}

#[test]
fn the_program_checks_and_changes_defaults() {
    // Failed before the fix: a traceback for `RED`, ['1', '2'] and `FAST` as they are in the
    // function, 5 as in the manifest, and [] instead of None.
    let project = Project::new();
    let color = json!({"name": "color", "opts": ["--color"], "default": "red",
        "choices": ["red"], "case_sensitive": false});
    let nums = json!({"name": "nums", "opts": ["--num"], "type": "int", "multiple": true,
        "default": [1, 2]});
    let mode = json!({"name": "mode", "opts": ["--mode"], "default": "fast",
        "choices": ["fast", "slow"], "case_sensitive": false});
    let level = json!({"name": "level", "opts": ["--level"], "type": "int", "default": 5,
        "min": 0, "max": 10, "clamp": true});
    let some = json!({"name": "some", "opts": ["--some"], "type": "int", "multiple": true,
        "min": 1, "max": 10, "clamp": true});
    let given = [
        "--color", "red", "--num", "3", "--mode", "slow", "--level", "4",
    ];
    let shim = project.wrap(
        "demo_mod",
        "app",
        "check",
        json!([color, nums, mode, level, some]),
    );
    project.coerce("color", "enum:demo_mod:Color");
    for (omitted, expected) in [
        (None, "direct Color.RED [3] slow 4 None"),
        (Some("--level"), "direct Color.RED [3] slow 5 None"),
        (Some("--color"), "app"),
        (Some("--num"), "app"),
        (Some("--mode"), "app"),
    ] {
        let args = given.chunks(2).filter(|pair| Some(pair[0]) != omitted);
        let args = args.flatten().copied().collect::<Vec<_>>();
        let out = project.run(&shim, &args);
        let error = text(&out.stderr);
        assert!(
            text(&out.stdout).starts_with(expected),
            "{omitted:?} {error}"
        );
    }
    let mut command = project.command(&shim, &given[..6]);
    let out = command.env("DEMO_LEVEL", "80").output().unwrap();
    assert!(
        text(&out.stdout).starts_with("app"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn defaults_that_click_does_not_use_are_no_error() {
    // Failed before the fix: `Path(False)`, and a path for each letter of `out.txt`
    let project = Project::new();
    let params = json!([
        {"name": "output", "opts": ["--output"], "type": "path", "default": "out"},
        {"name": "files", "opts": ["--file"], "type": "path", "multiple": true},
    ]);
    let shim = project.wrap("click_mod", "app", "build", params);
    project.coerce("output", "path");
    project.coerce("files", "list:path");
    for args in [&["--file", "x"][..], &["--output", "x"]] {
        let out = project.run(&shim, args);
        let expected = format!("app ['{}', 'x']", args[0]);
        assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
    }
}

#[test]
fn a_module_that_needs_the_application_is_run_by_it() {
    // Failed before the fix: "cannot import name 'build' from partially initialized module", as
    // `circular_app` imports the commands at its end and they import from it.
    let project = Project::new();
    let app = "VERBOSE = 1\nfrom circular_cmds import build\n\n\ndef main():\n    build('app')\n";
    let commands = "from circular_app import VERBOSE\n\n\ndef build(name):\n    print(name)\n";
    std::fs::write(project.python_path().join("circular_app.py"), app).unwrap();
    std::fs::write(project.python_path().join("circular_cmds.py"), commands).unwrap();
    let params = json!([{"name": "name", "opts": ["--name"], "nargs": 1}]);
    let shim = project.wrap("circular_app", "main", "build", params);
    for module in ["circular_cmds", "missing"] {
        project.change(|manifest| manifest["command"]["dispatch"]["module"] = json!(module));
        let out = project.run(&shim, &["--name", "x"]);
        assert_eq!(text(&out.stdout), "app", "{}", text(&out.stderr));
        assert_eq!(out.status.code(), Some(0));
    }
}

#[test]
fn a_typer_command_does_not_load_the_whole_application() {
    // Without this, it did as soon as cyclopts was installed.
    let project = Project::new();
    let params = json!([{"name": "on", "opts": ["--on"], "is_flag": true}]);
    let shim = project.wrap("lazy_mod", "app", "show", params);
    let path = project.dir.path().join("share/clapshim/demo.json");
    let manifest = std::fs::read_to_string(&path).unwrap();
    let entrypoint = |module| format!(r#""entrypoint":{{"attr":"app","module":"{module}"}}"#);
    let changed = manifest.replace(&entrypoint("lazy_mod"), &entrypoint("lazy_app"));
    assert_ne!(changed, manifest);
    std::fs::write(&path, changed).unwrap();
    let out = project.run(&shim, &[]);
    assert_eq!(
        text(&out.stdout),
        "direct None False",
        "{}",
        text(&out.stderr)
    );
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
