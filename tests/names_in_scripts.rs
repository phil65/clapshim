//! Names and values of a manifest must stay text in completion scripts, paths and `Cargo.toml`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

/// Would create the file `ran`, in different quotes. No shell runs it here.
const COMMANDS: [&str; 5] = [
    "a$(touch ran)",
    "`touch ran`",
    "\"; touch ran;\"",
    "'; touch ran;'",
    "a\ntouch ran",
];

fn manifest(dir: &Path, name: &str, command: &Value) -> PathBuf {
    let manifest = json!({
        "schema_version": 1,
        "name": name,
        "python": "python3",
        "entrypoint": {"module": "demo", "attr": "app"},
        "command": command,
    });
    let path = dir.join("demo.json");
    std::fs::write(&path, manifest.to_string()).unwrap();
    path
}

fn clapshim(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .args(args)
        .env("HOME", home)
        .output()
        .unwrap()
}

fn option(name: &str, opts: &[&str], extra: &Value) -> Value {
    let mut option = json!({"name": name, "opts": opts});
    let extra = extra.as_object().unwrap().clone();
    option.as_object_mut().unwrap().extend(extra);
    option
}

#[test]
fn completion_scripts_only_have_plain_words() {
    let dir = TempDir::new().unwrap();
    for text in COMMANDS {
        let long = format!("--{text}");
        let choices = json!({"choices": [text, "dark", "c++", "utf-8"]});
        let mut command = json!({
            "name": "demo",
            "params": [
                option("theme", &["--theme"], &choices),
                option("bad", &[&long, "--good"], &json!({})),
                option("gone", &[&long], &json!({})),
                option("flag", &["--on"], &json!({"is_flag": true, "secondary_opts": [&long, "--no-on"]})),
                option("value", &["--value"], &json!({"metavar": text})),
                option("mode", &["--mode"], &json!({"metavar": "[a|b] ..."})),
                option(text, &["--other"], &json!({})),
            ],
            "subcommands": {"clear": {"name": "clear"}},
        });
        command["subcommands"][text] = json!({"name": text});
        let path = manifest(dir.path(), "demo", &command);
        for shell in ["bash", "fish", "zsh", "elvish", "powershell"] {
            let out = clapshim(dir.path(), &["completions", path.to_str().unwrap(), shell]);
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            let script = String::from_utf8(out.stdout).unwrap();
            // zsh gets the value of `--theme` with escapes, and only that
            let count = script.matches("touch ran").count();
            assert_eq!(count, 0, "{shell} {text}: {script}");
            let escaped = script.contains("touch\\ ran");
            assert_eq!(escaped, shell == "zsh", "{shell} {text}: {script}");
            for word in ["good", "no-on", "value", "clear"] {
                assert!(
                    script.contains(word),
                    "{shell}: {word} is missing in {script}"
                );
            }
            assert_eq!(script.contains("[a|b] ..."), shell == "zsh", "{shell}");
            for word in ["dark", "c++", "utf-8"] {
                let has_values = shell != "elvish" && shell != "powershell";
                assert_eq!(script.contains(word), has_values, "{shell} {word}");
            }
        }
    }
}

#[test]
fn a_name_is_no_command_path_or_toml() {
    let dir = TempDir::new().unwrap();
    let home = dir.path().join("a/b/c/d/e/home");
    std::fs::create_dir_all(&home).unwrap();
    let out_dir = dir.path().join("crate");
    let command = json!({"name": "demo"});
    for name in COMMANDS
        .into_iter()
        .chain(["", ".", "..", "-x", "../../../../../x", "/x", "a b"])
    {
        let path = manifest(dir.path(), name, &command);
        let path = path.to_str().unwrap();
        let mut calls = vec![vec!["compile", path, "--out", out_dir.to_str().unwrap()]];
        for shell in ["bash", "fish", "zsh", "elvish", "powershell"] {
            calls.push(vec!["completions", path, shell]);
            for option in ["--dynamic", "--install"] {
                calls.push(vec!["completions", path, shell, option]);
            }
            calls.push(vec!["completions", path, shell, "--dynamic", "--install"]);
        }
        for args in calls {
            let out = clapshim(&home, &args);
            assert_eq!(out.status.code(), Some(1), "{args:?}");
            assert_eq!(String::from_utf8(out.stdout).unwrap(), "", "{args:?}");
        }
        // The answer to `source <(COMPLETE=bash demo)`
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .args(["run", path])
            .env("COMPLETE", "bash")
            .output()
            .unwrap();
        assert_eq!(
            (out.status.code(), out.stdout),
            (Some(1), vec![]),
            "{name:?}"
        );
    }
    assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

    for name in ["demo", "python3.14", "g++", "my-tool_2", "größe"] {
        let path = manifest(dir.path(), name, &command);
        let path = path.to_str().unwrap();
        for args in [
            vec!["completions", path, "bash", "--dynamic"],
            vec!["completions", path, "bash", "--install"],
            vec!["compile", path, "--out", out_dir.to_str().unwrap()],
        ] {
            let out = clapshim(&home, &args);
            assert!(out.status.success(), "{args:?}");
        }
    }
}

#[test]
fn bash_gets_only_plain_words_from_the_dynamic_completion() {
    // bash inserts a word without quotes, so the next Enter would run it. fish and zsh add them.
    let dir = TempDir::new().unwrap();
    let choices = json!({"choices": ["a$(touch ran)", "dark"]});
    let command = json!({"name": "demo", "params": [option("theme", &["--theme"], &choices)]});
    let path = manifest(dir.path(), "demo", &command);
    for (shell, expected) in [
        ("bash", &["dark"][..]),
        ("fish", &["a$(touch ran)", "dark"]),
        ("zsh", &["a$(touch ran)", "dark"]),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .args([
                "run",
                path.to_str().unwrap(),
                "--",
                "--",
                "demo",
                "--theme",
                "",
            ])
            .env("COMPLETE", shell)
            .env("_CLAP_COMPLETE_INDEX", "2")
            .output()
            .unwrap();
        let words = String::from_utf8(out.stdout).unwrap();
        assert_eq!(words.lines().collect::<Vec<_>>(), expected, "{shell}");
    }
}
