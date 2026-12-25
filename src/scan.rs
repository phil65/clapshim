//! Finds the calls the original program has to parse itself.
//!
//! The manifest doesn't tell everything about a command line, and `clap` reads some valid ones
//! differently from the Python frameworks. [`passthrough_reason`] walks over the arguments first
//! and names the first such thing. Everything else stays with `clap`, also the errors about
//! unknown options and commands, missing arguments and invalid values.

use std::ops::ControlFlow;

use crate::manifest::{CommandSpec, ParamSpec};

/// `Break(Some(reason))`: the program has to parse the call. `Break(None)`: it's one for `clap`,
/// which prints the help or an error.
type Step = ControlFlow<Option<String>>;

const FOR_CLAP: Step = ControlFlow::Break(None);
const GO_ON: Step = ControlFlow::Continue(());

fn for_python(reason: impl Into<String>) -> Step {
    ControlFlow::Break(Some(reason.into()))
}

/// Why the original program has to parse `args` itself, `None` if `clap` can do it.
pub fn passthrough_reason(root: &CommandSpec, args: &[String]) -> Option<String> {
    let mut scan = Scan {
        args,
        next: 0,
        command: root,
        words: 0,
    };
    match scan.run() {
        ControlFlow::Break(reason) => reason,
        ControlFlow::Continue(()) => None,
    }
}

struct Scan<'a> {
    args: &'a [String],
    /// Index of the next argument.
    next: usize,
    /// The command found so far.
    command: &'a CommandSpec,
    /// Number of positional arguments of `command` found so far.
    words: usize,
}

impl<'a> Scan<'a> {
    fn run(&mut self) -> Step {
        let args = self.args;
        while let Some(token) = args.get(self.next) {
            self.next += 1;
            if token == "--" {
                while let Some(word) = args.get(self.next) {
                    self.next += 1;
                    self.word(word)?;
                }
            } else if is_option(token) {
                self.option(token)?;
            } else if let Some(sub) = self.command.subcommands.get(token) {
                self.command = sub;
                self.words = 0;
            } else {
                self.word(token)?;
            }
        }
        self.finish()
    }

    fn option(&mut self, token: &str) -> Step {
        if !token.starts_with("--") {
            return self.short_options(token);
        }
        let (name, value) = (
            token.split('=').next().unwrap_or(token),
            token.contains('='),
        );
        if let Some(param) = find_option(self.command, name) {
            self.found(param)?;
            if !value && !is_flag(param) {
                return self.skip_value();
            }
            return GO_ON;
        }
        FOR_CLAP
    }

    /// `-v`, `-vq`, `-j4`, `-j 4`
    fn short_options(&mut self, token: &str) -> Step {
        let mut chars = token.chars();
        chars.next();
        while let Some(ch) = chars.next() {
            let Some(param) = find_option(self.command, &format!("-{ch}")) else {
                return FOR_CLAP; // `-h`, or unknown
            };
            self.found(param)?;
            if !is_flag(param) {
                let value = chars.as_str();
                return if value.is_empty() {
                    self.skip_value()
                } else {
                    GO_ON
                };
            }
        }
        GO_ON
    }

    fn found(&mut self, param: &'a ParamSpec) -> Step {
        // The framework runs these first, whatever else is missing or wrong
        if param.is_eager || is_version(param) {
            return for_python(format!("option '{}' comes before the others", param.name));
        }
        GO_ON
    }

    /// The value of an option can look like anything, a command for example.
    fn skip_value(&mut self) -> Step {
        self.next += 1;
        if self.next > self.args.len() {
            FOR_CLAP
        } else {
            GO_ON
        }
    }

    /// A positional argument.
    fn word(&mut self, _word: &str) -> Step {
        self.words += 1;
        let params: Vec<&ParamSpec> = positionals(self.command).collect();
        if params.is_empty() {
            return FOR_CLAP; // an unknown command or an argument too many
        }
        GO_ON
    }

    /// All arguments are read, and there was nothing special.
    fn finish(&self) -> Step {
        // argparse and Click programs can do something without a command, or print their help
        let words = positionals(self.command).count();
        if !self.command.subcommands.is_empty() && self.words <= words {
            return for_python("no subcommand");
        }
        GO_ON
    }
}

fn is_option(token: &str) -> bool {
    token.starts_with('-') && token.len() > 1
}

fn positionals(command: &CommandSpec) -> impl Iterator<Item = &ParamSpec> {
    let params = command.params.iter();
    params.filter(|p| p.param_type_name == "argument" || p.opts.is_empty())
}

fn options(command: &CommandSpec) -> impl Iterator<Item = &ParamSpec> {
    let params = command.params.iter();
    params.filter(|p| p.param_type_name != "argument" && !p.opts.is_empty())
}

fn names(param: &ParamSpec) -> impl Iterator<Item = &String> {
    param.opts.iter().chain(&param.secondary_opts)
}

fn find_option<'a>(command: &'a CommandSpec, name: &str) -> Option<&'a ParamSpec> {
    options(command).find(|p| names(p).any(|n| n == name))
}

fn is_flag(param: &ParamSpec) -> bool {
    param.is_flag || param.count
}

/// `--version` of argparse isn't marked as eager.
fn is_version(param: &ParamSpec) -> bool {
    param.is_flag && param.opts.iter().any(|o| o == "--version" || o == "-V")
}
