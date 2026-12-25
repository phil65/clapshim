//! The first line of a script: which program runs it.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;

/// The interpreter of a Python script.
#[derive(Debug, PartialEq, Eq)]
pub struct Python {
    /// `/usr/bin/python3`, or `python3` after `env`
    pub path: String,
    /// The options for Python: `-sP`
    pub options: Vec<String>,
    /// The program of the first line and its argument, if it isn't `path` itself
    env: Option<(String, String)>,
}

impl Python {
    /// Reads the first line of `script`. `None` for a program that isn't a Python script, or if the
    /// line has more than options (`python3 -m demo`).
    pub fn of(script: &Path) -> Option<Self> {
        let mut lines = BufReader::new(File::open(script).ok()?).lines();
        let first = lines.next()?.ok()?;
        let line = first.strip_prefix("#!")?.trim();
        let (program, argument) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        if program.ends_with("/sh") {
            // `uv` and `pip` write `'''exec' "/path/to/python" "$0" "$@"` for a long path
            let second = lines.next()?.ok()?;
            let quoted = second.strip_prefix("'''exec'")?.trim();
            let path = quoted.trim_start_matches('"').split('"').next()?;
            return is_python(path).then(|| Self {
                path: path.to_string(),
                options: Vec::new(),
                env: None,
            });
        }
        let is_env = program.ends_with("/env");
        // `env -S NAME=value python3 -u`
        let is_for_env = |word: &&str| is_env && (word.starts_with('-') || word.contains('='));
        let mut words = line
            .split_whitespace()
            .skip(usize::from(is_env))
            .skip_while(is_for_env);
        let path = words.next().filter(|path| is_python(path))?.to_string();
        let options: Vec<String> = words.map(ToString::to_string).collect();
        options.iter().all(|word| is_option(word)).then(|| Self {
            path,
            options,
            env: is_env.then(|| (program.to_string(), argument.trim().to_string())),
        })
    }

    /// Whether the interpreter is there, as far as it's known (`env` looks it up on the `PATH`).
    pub fn exists(&self) -> bool {
        self.env.is_some() || Path::new(&self.path).is_file()
    }

    /// Starts Python like the system does for the script.
    pub fn command(&self) -> Command {
        match &self.env {
            Some((env, argument)) => {
                let mut command = Command::new(env);
                command.arg(argument);
                command
            }
            None => {
                let mut command = Command::new(&self.path);
                command.args(&self.options);
                command
            }
        }
    }
}

/// The program of the first line if it's nothing but that, and no shell: `/opt/demo/bin/py`
pub fn single_program(script: &Path) -> Option<String> {
    let first = BufReader::new(File::open(script).ok()?).lines().next()?;
    let line = first.ok()?;
    let program = line.strip_prefix("#!")?.trim();
    let is_single = !program.contains(char::is_whitespace) && !program.ends_with("/sh");
    is_single.then(|| program.to_string())
}

/// Whether a program is a Python interpreter, by its name: `python3.14`, `/opt/bin/pypy3`
fn is_python(program: &str) -> bool {
    let name = Path::new(program).file_name().and_then(|n| n.to_str());
    let is_known = |name: &str| {
        let mut names = ["python", "pypy", "graalpy"].iter();
        names.any(|known| name.starts_with(known))
    };
    name.is_some_and(is_known)
}

/// Whether other options can follow: `-sP` or `-Xutf8`, but not `-m` or `-c`.
fn is_option(word: &str) -> bool {
    let Some(option) = word.strip_prefix('-') else {
        return false;
    };
    let has_value = option.len() > 1 && option.starts_with(['X', 'W']);
    has_value || !option.is_empty() && option.chars().all(|c| "bBdEIOPqRsSuv".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_python_and_its_options() {
        let dir = tempfile::TempDir::new().unwrap();
        let script = dir.path().join("demo");
        for (lines, expected) in [
            ("#!/usr/bin/python3", Some(("/usr/bin/python3", vec![]))),
            (
                "#!/usr/bin/python3 -sP",
                Some(("/usr/bin/python3", vec!["-sP"])),
            ),
            (
                "#! /opt/pypy3 -Xutf8 -u",
                Some(("/opt/pypy3", vec!["-Xutf8", "-u"])),
            ),
            ("#!/usr/bin/env python3", Some(("python3", vec![]))),
            (
                "#!/usr/bin/env -S A=1 python3 -u -s",
                Some(("python3", vec!["-u", "-s"])),
            ),
            (
                "#!/bin/sh\n'''exec' \"/a b/python\" \"$0\" \"$@\"\n' '''",
                Some(("/a b/python", vec![])),
            ),
            ("#!/bin/sh\necho python", None),
            ("#!/usr/bin/env -S uv run --script", None),
            ("#!/usr/bin/python3 -m demo", None),
            ("#!/usr/bin/python3 -X utf8", None),
            ("import sys", None),
            ("", None),
        ] {
            std::fs::write(&script, format!("{lines}\n")).unwrap();
            let python = Python::of(&script).map(|python| (python.path, python.options));
            let expected = expected.map(|(path, options)| {
                let options = options.into_iter().map(ToString::to_string);
                (path.to_string(), options.collect::<Vec<_>>())
            });
            assert_eq!(python, expected, "{lines}");
        }
    }
}
