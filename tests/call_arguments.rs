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
        let dir = TempDir::new().unwrap();
        std::fs::write(
            dir.path().join("prog_mod.py"),
            r#"import json
import sys


def main():
    print("python", json.dumps(sys.argv[1:]))


def direct(**kwargs):
    print("direct", json.dumps(kwargs, sort_keys=True))
"#,
        )
        .unwrap();
        let manifest = json!({
            "schema_version": 1,
            "name": "demo",
            "version": "1.0",
            "python": "python3",
            "entrypoint": {"module": "prog_mod", "attr": "main"},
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
