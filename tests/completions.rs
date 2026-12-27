//! Shell completions of clapshim and of the program itself.

use std::process::{Command, Output};

use serde_json::json;
use tempfile::TempDir;

/// Calls `clapshim ARGS` with a manifest of a program `my-tool` as `{}`.
fn clapshim(args: &[&str], envs: &[(&str, &str)]) -> (Output, TempDir) {
    let dir = TempDir::new().unwrap();
    let module = r#"import os
import sys


def main():
    print("program", sys.argv[1:])


def deploy():
    print("DEPLOYING")
"#;
    std::fs::write(dir.path().join("tool_mod.py"), module).unwrap();
    let manifest = json!({
        "schema_version": 1,
        "name": "my-tool",
        "python": "python3",
        "entrypoint": {"module": "tool_mod", "attr": "main"},
        "command": {
            "name": "my-tool",
            "dispatch": {"mode": "direct", "module": "tool_mod", "qualname": "deploy"},
        },
    });
    let path = dir.path().join("my-tool.json");
    std::fs::write(&path, manifest.to_string()).unwrap();
    let path = path.to_str().unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .args(args.iter().map(|a| if *a == "{}" { path } else { a }))
        .env("PYTHONPATH", dir.path())
        .env("HOME", dir.path())
        .envs(envs.iter().copied())
        .output()
        .unwrap();
    (out, dir)
}

#[test]
fn completion_scripts_of_the_program_ask_the_program() {
    // Failed before the fix: the call was a normal one, so each press of Tab ran the command.
    for variable in ["_MY_TOOL_COMPLETE", "_ARGCOMPLETE"] {
        let (out, _dir) = clapshim(&["run", "{}"], &[(variable, "bash_complete")]);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "program []");
    }
    // Click ignores an empty one, and the ones of other programs don't matter
    for envs in [("_MY_TOOL_COMPLETE", ""), ("_TOOL_COMPLETE", "x")] {
        let (out, _dir) = clapshim(&["run", "{}"], &[envs]);
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "DEPLOYING");
    }
}

#[test]
fn non_shell_complete_env_var_does_not_abort_command() {
    // Failed before the fix: `COMPLETE=1` caused `clapshim: completion error` and exit code 1.
    for value in ["1", "true", "", "unknown"] {
        let (out, _dir) = clapshim(&["run", "{}"], &[("COMPLETE", value)]);
        assert!(
            out.status.success(),
            "COMPLETE={value:?}: stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "DEPLOYING");
    }
    // Recognized shell names (including full paths) still trigger dynamic completions.
    for value in ["zsh", "/bin/zsh"] {
        let (out, _dir) = clapshim(&["run", "{}"], &[("COMPLETE", value)]);
        assert!(out.status.success(), "COMPLETE={value:?}: {out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("_clap_dynamic_completer_my_tool"),
            "COMPLETE={value:?}: {stdout}"
        );
    }
}

#[test]
fn installed_dynamic_zsh_completions_are_registered() {
    // Failed before the fix: without `#compdef`, zsh ignored the file.
    let args = ["completions", "{}", "zsh", "--install", "--dynamic"];
    let (out, dir) = clapshim(&args, &[]);
    assert!(out.status.success(), "{out:?}");
    let file = std::fs::read_to_string(dir.path().join(".zfunc/_my-tool")).unwrap();
    assert_eq!(
        file,
        "#compdef my-tool\nsource <(COMPLETE=zsh my-tool)\n_clap_dynamic_completer_my_tool \"$@\"\n"
    );
    // The function is the one that the sourced script has
    let (script, _dir) = clapshim(&["run", "{}"], &[("COMPLETE", "zsh")]);
    let script = String::from_utf8_lossy(&script.stdout);
    let function = "function _clap_dynamic_completer_my_tool()";
    assert!(script.contains(function), "{script}");

    // The printed snippet is for `.zshrc`
    let (out, _dir) = clapshim(&["completions", "{}", "zsh", "--dynamic"], &[]);
    let printed = String::from_utf8_lossy(&out.stdout);
    assert_eq!(printed, "source <(COMPLETE=zsh my-tool)\n");
}

#[test]
fn a_closed_pipe_is_no_panic() {
    // Failed before the fix: exit code 101 and a panic message, as in `completions my-tool zsh | head`
    let (_, dir) = clapshim(&["run", "{}", "--help"], &[]);
    let path = dir.path().join("my-tool.json");
    let path = path.to_str().unwrap();
    for args in [
        &["completions", path, "zsh"][..],
        &["completions", path, "zsh", "--dynamic"],
        &["run", path, "--show-completion"],
        &["list", "--bin-dir", path],
    ] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .args(args)
            .stdout(writer)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        assert!(out.stderr.is_empty(), "{out:?}");
    }
}
