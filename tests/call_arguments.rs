//! Calls the original program accepts have to reach it, also when `clap` would read them differently.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

fn clapshim_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_clapshim"))
}

/// A wrapped program: passthrough calls print `python [args]`, direct calls `direct {kwargs}`.
struct Program {
    dir: TempDir,
}

impl Program {
    fn new(command: Value) -> Self {
        Self::with_entrypoint(command, "main")
    }

    fn with_entrypoint(command: Value, attr: &str) -> Self {
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("prog_mod.py"),
            r#"import inspect
import json
import sys


def main():
    print("python", json.dumps(sys.argv[1:]))


def direct(**kwargs):
    print("direct", json.dumps(kwargs, sort_keys=True))


# The commands of the tests have these parameters
direct.__signature__ = inspect.Signature([
    inspect.Parameter(name, inspect.Parameter.KEYWORD_ONLY, default=default)
    for name, default in {"debug": False, "verbose": False, "words": []}.items()
])
"#,
        )
        .unwrap();
        let manifest = json!({
            "schema_version": 1,
            "name": "demo",
            "version": "1.0",
            "python": "python3",
            "entrypoint": {"module": "prog_mod", "attr": attr},
            "command": command,
        });
        std::fs::write(dir.path().join("demo.json"), manifest.to_string()).unwrap();
        Self { dir }
    }

    fn output(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        Command::new(clapshim_bin())
            .env("PYTHONPATH", self.dir.path())
            .envs(envs.iter().copied())
            .arg("run")
            .arg(self.dir.path().join("demo.json"))
            .arg("--")
            .args(args)
            .output()
            .unwrap()
    }

    /// What the program prints; `rejected` if `clap` reports an error, `help` for its help.
    fn call_with_env(&self, args: &[&str], envs: &[(&str, &str)]) -> String {
        let out = self.output(args, envs);
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        match out.status.code() {
            Some(0) if stdout.contains("Usage: demo") => "help".to_string(),
            Some(0) => stdout,
            Some(2) => "rejected".to_string(),
            code => panic!(
                "{args:?}: {code:?} {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        }
    }

    fn call(&self, args: &[&str]) -> String {
        self.call_with_env(args, &[])
    }

    /// Asserts that each call reaches the original program with exactly these arguments.
    fn assert_passed(&self, calls: &[&[&str]]) {
        for args in calls {
            let expected = format!("python {}", python_json(args));
            assert_eq!(self.call(args), expected, "{args:?}");
        }
    }

    fn completions(&self, shell: &str) -> String {
        let out = Command::new(clapshim_bin())
            .arg("completions")
            .arg(self.dir.path().join("demo.json"))
            .arg(shell)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn assert_rejected(&self, calls: &[&[&str]]) {
        for args in calls {
            assert_eq!(self.call(args), "rejected", "{args:?}");
        }
    }
}

/// `args` as Python's `json.dumps` prints them.
fn python_json(args: &[&str]) -> String {
    let items: Vec<String> = args.iter().map(|a| json!(a).to_string()).collect();
    format!("[{}]", items.join(", "))
}

fn passthrough(params: Value) -> Value {
    json!({"name": "demo", "dispatch": {"mode": "passthrough"}, "params": params})
}

fn direct(params: Value) -> Value {
    json!({
        "name": "demo",
        "dispatch": {"mode": "direct", "module": "prog_mod", "qualname": "direct"},
        "params": params,
    })
}

/// A group without own callback, like the exporter writes it.
fn group(params: Value, subcommands: Value) -> Value {
    json!({"name": "demo", "params": params, "subcommands": subcommands})
}

#[test]
fn subcommands_are_called_by_the_name_they_are_registered_with() {
    // Failed before the fix: `group.add_command(list_items, "ls")` was only callable as
    // `demo list-items`, which Click rejects.
    let demo = Program::new(group(
        json!([]),
        json!({"ls": {"name": "list-items", "has_callback": true, "params": []}}),
    ));
    demo.assert_passed(&[&["ls"]]);
    demo.assert_rejected(&[&["list-items"]]);
}

#[test]
fn a_help_command_of_the_program_replaces_the_one_of_clap() {
    // Failed before the fix: clap's `help` command answered `demo help`, `--help` listed both,
    // and the bash completions panicked.
    let demo = Program::new(group(
        json!([]),
        json!({
            "help": {"name": "help", "description": "Own help", "has_callback": true,
                     "params": [{"name": "topic", "opts": ["--topic"]}]},
            "run": {"name": "run", "has_callback": true, "params": []},
        }),
    ));
    demo.assert_passed(&[&["help"], &["help", "--topic", "x"]]);
    let help = String::from_utf8(demo.output(&["--help"], &[]).stdout).unwrap();
    assert_eq!(help.matches("\n  help ").count(), 1, "{help}");
    let bash = demo.completions("bash");
    assert!(bash.contains("--topic"), "{bash}");
}

#[test]
fn defaults_the_option_itself_does_not_accept_are_no_error() {
    // Failed before the fix: clap checks defaults, so every call without the option was an error
    // about a value nobody typed. argparse doesn't check them.
    let demo = Program::new(passthrough(json!([
        {"name": "mode", "opts": ["--mode"], "help": "How fast", "nargs": 1,
         "choices": ["fast", "slow"], "default": "auto"},
        {"name": "level", "opts": ["--level"], "nargs": 1, "type": "int",
         "min": 1, "max": 9, "default": 0},
        {"name": "file", "param_type_name": "argument", "required": true},
    ])));
    demo.assert_passed(&[&["x"], &["--mode", "fast", "x"], &["--level", "3", "x"]]);
    demo.assert_rejected(&[&["--mode", "auto", "x"], &["--level", "0", "x"]]);
    let help = String::from_utf8(demo.output(&["--help"], &[]).stdout).unwrap();
    let line = "How fast [default: auto] [possible values: fast, slow]";
    assert!(help.contains(line), "{help}");
    assert!(help.contains("[default: 0]"), "{help}");
}

#[test]
fn eager_options_reach_the_program_without_the_required_arguments() {
    // Failed before the fix: clap checks for the subcommand and required arguments first, the
    // frameworks handle `--version` and other eager options before that.
    let version = json!({"name": "version", "opts": ["-V", "--version"], "is_flag": true,
                         "is_eager": true, "expose_value": false});
    let file = json!({"name": "file", "param_type_name": "argument", "required": true});
    let demo = Program::new(group(
        json!([version, {"name": "dir", "opts": ["--dir"], "nargs": 1}]),
        json!({
            "cat": {"name": "cat", "has_callback": true, "params": [version, file]},
            // argparse's `action="version"`, which isn't marked as eager
            "arg": {"name": "arg", "has_callback": true, "params": [
                {"name": "version", "opts": ["--version"], "is_flag": true}, file]},
        }),
    ));
    demo.assert_passed(&[
        &["--version"],
        &["--dir", "x", "-V"],
        &["cat", "--version"],
        &["arg", "--version"],
    ]);
    // Not an option here, and other errors are still found by clap
    demo.assert_passed(&[&["cat", "--", "--version"]]);
    demo.assert_rejected(&[&["cat"], &["cat", "--typo"], &["typo", "--version"]]);
    assert_eq!(demo.call(&["cat", "--help"]), "help");
}

#[test]
fn programs_can_be_called_without_a_subcommand() {
    // Failed before the fix: the manifest doesn't say whether a subcommand is required, and
    // clapshim reported an error for each call without one.
    let demo = Program::new(group(
        json!([{"name": "dir", "opts": ["--dir"], "nargs": 1}]),
        json!({
            "status": {"name": "status", "has_callback": true, "params": []},
            "sub": {"name": "sub", "params": [], "subcommands": {
                "deep": {"name": "deep", "has_callback": true, "params": []}}},
        }),
    ));
    demo.assert_passed(&[
        &[],
        &["--dir", "status"],
        &["--dir", "x", "sub"],
        &["sub", "deep"],
    ]);
    demo.assert_rejected(&[&["typo"], &["sub", "typo"], &["--dir"], &["--typo"]]);
    assert_eq!(demo.call(&["--help"]), "help");
    assert_eq!(demo.call(&["sub", "--help"]), "help");
}

#[test]
fn options_are_read_like_the_frameworks_do() {
    // Failed before the fix: each of these calls was an error of clap.
    let params = json!([
        {"name": "num", "opts": ["--num"], "nargs": 1, "type": "int", "default": 0},
        {"name": "limit", "opts": ["--limit"], "nargs": 1, "type": "float"},
        {"name": "name", "opts": ["-n", "--name"], "nargs": 1},
        {"name": "pair", "opts": ["--pair"], "nargs": 2, "type": "int"},
        {"name": "many", "opts": ["--many"], "nargs": "+", "type": "int"},
        {"name": "tag", "opts": ["--tag"], "nargs": 1, "multiple": true},
        {"name": "verbose", "opts": ["-v", "--verbose"], "is_flag": true},
        {"name": "count", "opts": ["-c"], "is_flag": true, "count": true},
        {"name": "word", "param_type_name": "argument", "nargs": "?"},
    ]);
    let calls: &[&[&str]] = &[
        // the last one wins
        &["--name", "a", "--name=b"],
        &["-v", "--verbose"],
        &["-vv"],
        // values that look like options
        &["--num", "-5"],
        &["--name", "-x"],
        &["-n", "--verbose"],
        &["--name", "--"],
        &["--pair", "1", "-2"],
        &["--many", "1", "-2"],
        &["-5"],
        // argparse takes the beginning of a name
        &["--verb"],
        &["--na", "x"],
        &["--na=x"],
        // numbers of Python
        &["--num", "99999999999999999999"],
        &["--num=1_000"],
        &["--pair", "1", "1_0"],
        &["--limit", "1_000.5"],
        &["--limit", " 1_0"],
    ];
    for command in [passthrough(params.clone()), direct(params)] {
        let demo = Program::new(command);
        demo.assert_passed(calls);
        // still found by clap
        demo.assert_rejected(&[
            &["--typo"],
            &["-x"],
            &["--name"],
            &["--num", "abc"],
            &["--num", "_1"],
            &["--num", "1__0"],
            &["--num", "1.5"],
            &["--limit", "abc"],
            &["--pair", "1"],
            &["one", "two"],
        ]);
        assert_eq!(demo.call(&["--name", "x", "--help"]), "help");
        assert_eq!(demo.call(&["-vh"]), "help");
    }
}

#[test]
fn plain_calls_are_still_dispatched_directly() {
    let demo = Program::new(direct(json!([
        {"name": "num", "opts": ["--num"], "nargs": 1, "type": "int", "default": 0},
        {"name": "limit", "opts": ["-l", "--limit"], "nargs": 1, "type": "float", "default": 1.5},
        {"name": "tag", "opts": ["--tag"], "nargs": 1, "multiple": true, "default": []},
        {"name": "count", "opts": ["-c"], "is_flag": true, "count": true, "default": 0},
        {"name": "files", "param_type_name": "argument", "nargs": -1, "required": true},
        {"name": "target", "param_type_name": "argument", "nargs": 1, "required": true},
    ])));
    let args = [
        "--num", "7", "-l2.5", "--tag", "a", "--tag=b", "-cc", "x", "y", "z",
    ];
    let kwargs = r#"direct {"count": 2, "files": ["x", "y"], "limit": 2.5, "num": 7, "tag": ["a", "b"], "target": "z"}"#;
    assert_eq!(demo.call(&args), kwargs);
}

#[test]
fn numbers_json_does_not_have_reach_the_program() {
    // Failed before the fix: the command ran with the default value instead.
    let demo = Program::new(direct(json!([
        {"name": "limit", "opts": ["--limit"], "nargs": 1, "type": "float", "default": 1.5},
        {"name": "rest", "param_type_name": "argument", "nargs": -1, "type": "float"},
    ])));
    demo.assert_passed(&[
        &["--limit", "inf"],
        &["--limit=-inf"],
        &["--limit", "nan"],
        &["1", "inf"],
    ]);
}

#[test]
fn arguments_on_both_sides_of_an_option_are_kept() {
    // Failed before the fix: clap reported that `files` "cannot be used multiple times".
    let jobs = json!({"name": "jobs", "opts": ["-j"], "nargs": 1, "type": "int", "default": 1});
    let files = json!({"name": "files", "param_type_name": "argument", "nargs": -1});
    let target = json!({"name": "target", "param_type_name": "argument", "required": true});
    let call = ["a", "-j", "2", "b"];
    let demo = Program::new(direct(json!([jobs, files])));
    demo.assert_passed(&[&call]);
    assert_eq!(
        demo.call(&["a", "b", "-j", "2"]),
        r#"direct {"files": ["a", "b"], "jobs": 2}"#
    );
    // Failed before the fix: `target` was `a`
    demo_with_target(&jobs, &files, &target).assert_passed(&[&call]);
    // Two single arguments can be on both sides
    let single = json!({"name": "source", "param_type_name": "argument", "required": true});
    assert_eq!(
        demo_with_target(&jobs, &single, &target).call(&call),
        r#"direct {"jobs": 2, "source": "a", "target": "b"}"#
    );
}

fn demo_with_target(jobs: &Value, first: &Value, target: &Value) -> Program {
    Program::new(direct(json!([jobs, first, target])))
}

#[test]
fn arguments_clap_would_assign_differently_reach_the_program() {
    // Failed before the fix: argparse leaves out the optional argument, and gives the first of
    // several lists only what the others don't need; clap reported a missing argument.
    let arg = |name: &str, nargs: Value, required: bool| json!({"name": name, "param_type_name": "argument", "nargs": nargs, "required": required});
    let optional_first = [arg("mode", json!("?"), false), arg("file", json!(1), true)];
    Program::new(passthrough(json!(optional_first))).assert_passed(&[&["x"], &["x", "y"]]);
    let lists = [arg("src", json!("+"), true), arg("dst", json!("+"), true)];
    Program::new(passthrough(json!(lists))).assert_passed(&[&["x", "y"]]);
}

#[test]
fn environment_variables_are_read_by_the_program() {
    // Failed before the fix: clap takes only `true` and `false` for a flag, reports an error
    // for empty variables, and doesn't split them for lists.
    let demo = Program::new(json!({
        "name": "demo",
        "has_callback": true,
        "params": [{"name": "root", "opts": ["--root"], "is_flag": true, "envvar": "DEMO_ROOT"}],
        "subcommands": {"run": {
            "name": "run",
            "has_callback": true,
            "dispatch": {"mode": "direct", "module": "prog_mod", "qualname": "direct"},
            "params": [
                {"name": "debug", "opts": ["--debug"], "is_flag": true, "default": false,
                 "envvar": "DEMO_DEBUG"},
                {"name": "n", "opts": ["--n"], "nargs": 1, "type": "int", "required": true,
                 "envvar": "DEMO_N"},
                {"name": "words", "opts": ["--words"], "multiple": true, "default": [],
                 "envvar": "DEMO_WORDS"},
            ],
        }},
    }));
    let python = r#"python ["run"]"#;
    for env in [
        ("DEMO_DEBUG", "1"),
        ("DEMO_DEBUG", ""),
        ("DEMO_N", ""),
        ("DEMO_N", "3"),
        ("DEMO_WORDS", "a b"),
        ("DEMO_ROOT", "yes"),
    ] {
        assert_eq!(demo.call_with_env(&["run"], &[env]), python, "{env:?}");
        assert_eq!(
            demo.call_with_env(&["run", "--help"], &[env]),
            "help",
            "{env:?}"
        );
        assert_eq!(
            demo.call_with_env(&["run", "--typo"], &[env]),
            "rejected",
            "{env:?}"
        );
    }
    // The command line comes first, so the variable doesn't matter
    assert_eq!(
        demo.call_with_env(&["run", "--n", "4"], &[("DEMO_N", "x")]),
        r#"direct {"debug": false, "n": 4, "words": []}"#
    );
    demo.assert_rejected(&[&["run"]]);
}

#[test]
fn arguments_for_another_program_are_forwarded() {
    // Failed before the fix: `argparse.REMAINDER` took one value, options among the arguments
    // were an error, and `--help` printed the help of the wrong program.
    let demo = Program::new(group(
        json!([]),
        json!({"run": {"name": "run", "has_callback": true, "params": [
            {"name": "verbose", "opts": ["-v"], "is_flag": true},
            {"name": "prog", "param_type_name": "argument", "nargs": 1, "required": true},
            {"name": "rest", "param_type_name": "argument", "nargs": "...", "required": true},
        ]}}),
    ));
    demo.assert_passed(&[
        &["run", "ls"],
        &["run", "ls", "-l"],
        &["run", "ls", "a", "b"],
        &["run", "ls", "--help"],
        &["run", "-v", "ls", "a", "--help"],
        &["run", "--", "ls", "-l"],
    ]);
    demo.assert_rejected(&[&["run"], &["run", "-x", "ls"]]);
    assert_eq!(demo.call(&["run", "--help"]), "help");
    assert_eq!(demo.call(&["run", "-v", "--help", "ls"]), "help");

    let option = json!([{"name": "cmd", "opts": ["--cmd"], "nargs": "..."}]);
    Program::new(passthrough(option)).assert_passed(&[&["--cmd", "ls", "--help"]]);
}

#[test]
fn options_with_unusual_names_are_no_positional_arguments() {
    // Failed before the fix: clap has no `-out` or `+w`, so the options became positional:
    // `convert a.txt b.txt` ran with out=b.txt, and `convert a.txt -out c.txt` was an error.
    let files = json!({"name": "files", "param_type_name": "argument", "nargs": -1});
    let out = json!({"name": "out", "opts": ["-out"], "nargs": 1, "help": "Target"});
    let demo = Program::new(direct(json!([files, out])));
    demo.assert_passed(&[
        &["a.txt", "b.txt"],
        &["a.txt", "-out", "c.txt"],
        &["-ou", "c.txt"],
    ]);
    demo.assert_rejected(&[&["--typo"]]);
    let help = String::from_utf8(demo.output(&["-h"], &[]).stdout).unwrap();
    assert!(help.contains("Usage: demo [files]...\n"), "{help}");
    assert!(help.contains("Other options:\n  -out  Target"), "{help}");

    let demo = Program::new(direct(json!([
        {"name": "write", "opts": ["+w"], "secondary_opts": ["-w"], "is_flag": true},
        // the second name isn't usual
        {"name": "all", "opts": ["--all"], "secondary_opts": ["-no-all"], "is_flag": true},
    ])));
    demo.assert_passed(&[&[], &["+w"], &["-w"], &["--all"], &["-no-all"]]);
    demo.assert_rejected(&[&["typo"]]);
}

#[test]
fn an_equals_sign_after_a_short_option_is_kept() {
    // Failed before the fix: `-d=x` gave `x`. Click takes `=x`, argparse `x`, but `=x` in `-vd=x`.
    let demo = Program::new(direct(json!([
        {"name": "sep", "opts": ["-d", "--sep"], "nargs": 1},
        {"name": "verbose", "opts": ["-v"], "is_flag": true, "default": false},
    ])));
    demo.assert_passed(&[&["-d=x"], &["-vd=x"], &["-d="]]);
    let kwargs = r#"direct {"sep": "a=b", "verbose": false}"#;
    for args in [&["-da=b"][..], &["-d", "a=b"], &["--sep=a=b"]] {
        assert_eq!(demo.call(args), kwargs);
    }
}

#[test]
fn cleo_applications_have_namespaces_list_and_global_options() {
    // Failed before the fix: `cache clear` was one name with a space, `list` and the options every
    // Cleo command takes were unknown, and the bash completions panicked.
    let command = |name: &str, params: Value| {
        let command = json!({"name": name, "description": "Do it", "has_callback": true,
                             "params": params});
        (name.to_string(), command)
    };
    let target = json!({"name": "target", "param_type_name": "argument"});
    let fast = json!({"name": "fast", "opts": ["-f", "--fast"], "is_flag": true});
    let mut commands: serde_json::Map<String, Value> = [
        command("build", json!([target, fast])),
        command("cache clear", json!([])),
        command("cache list", json!([target])),
        command("env", json!([])),
        command("env info", json!([])),
        command("help", json!([target])),
    ]
    .into_iter()
    .collect();
    commands.insert(
        "old one".to_string(),
        json!({"name": "old one", "hidden": true, "has_callback": true}),
    );
    let demo = Program::new(json!({
        "name": "demo",
        "usage": "demo [options] [--] <command> [<arguments>]",
        "params": [{"name": "namespace", "param_type_name": "argument"}],
        "subcommands": commands,
    }));
    demo.assert_passed(&[
        &["build"],
        &["build", "-n", "x"],
        &["-n", "build"],
        &["build", "-vvv", "--no-ansi", "x"],
        &["build", "-fv"],
        &["build", "x", "--version"],
        &["cache", "clear"],
        &["cache", "clear", "-q"],
        &["cache", "list", "x"],
        &["env"],
        &["env", "info"],
        &["old", "one"],
        &["list"],
        &["list", "cache"],
        &["help", "build"],
        &[],
        &["--version"],
    ]);
    demo.assert_rejected(&[
        &["typo"],
        &["cache", "typo"],
        &["build", "--typo"],
        &["build", "x", "y"],
    ]);
    let help = String::from_utf8(demo.output(&["--help"], &[]).stdout).unwrap();
    assert!(help.contains("\n  cache"), "{help}");
    assert!(help.contains("Global options:\n  -q, --quiet"), "{help}");
    assert!(
        !help.contains("namespace") && !help.contains("\n  old"),
        "{help}"
    );
    assert!(demo.completions("bash").contains("--no-interaction"));
}

#[test]
fn undeclared_arguments_are_forwarded_where_the_program_takes_them() {
    // Failed before the fix: the settings were ignored, and clap rejected these arguments.
    let word = json!({"name": "word", "param_type_name": "argument"});
    let mut run = direct(json!([word]));
    run["ignore_unknown_options"] = json!(true);
    let demo = Program::new(run.clone());
    demo.assert_passed(&[&["--unknown"], &["-xy"], &["-h"]]);
    demo.assert_rejected(&[&["a", "b"]]);
    assert_eq!(demo.call(&["a"]), r#"direct {"word": "a"}"#);
    assert_eq!(demo.call(&["--help"]), "help");

    run["ignore_unknown_options"] = json!(false);
    run["allow_extra_args"] = json!(true);
    let demo = Program::new(run);
    demo.assert_passed(&[&["a", "b"]]);
    demo.assert_rejected(&[&["a", "--unknown"]]);

    // Cyclopts: `def hello(name)` takes `hello Bob` and `hello --name Bob`
    let demo = Program::new(direct(json!([
        {"name": "name", "opts": ["--name"], "nargs": 1, "required": true, "allow_positional": true},
    ])));
    demo.assert_passed(&[&["Bob"]]);
    demo.assert_rejected(&[&[]]);
    assert_eq!(demo.call(&["--name", "Bob"]), r#"direct {"name": "Bob"}"#);
}

#[test]
fn entry_points_with_extras_can_be_run() {
    // Failed before the fix: `module 'mcp.cli' has no attribute 'app [cli]'`
    let demo = Program::with_entrypoint(passthrough(json!([])), "main [cli]");
    demo.assert_passed(&[&[]]);
}
