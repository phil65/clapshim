//! Finds the calls the original program has to parse itself.
//!
//! The manifest doesn't tell everything about a command line, and `clap` reads some valid ones
//! differently from the Python frameworks. [`passthrough_reason`] walks over the arguments first
//! and names the first such thing. Everything else stays with `clap`, also the errors about
//! unknown options and commands, missing arguments and invalid values.

use std::ops::ControlFlow;

use crate::manifest::{CommandSpec, Nargs, ParamSpec};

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
        parents: Vec::new(),
        given: Vec::new(),
        words: 0,
        options_after_words: false,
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
    parents: Vec<&'a CommandSpec>,
    /// The options found so far, of all commands, and whether matched via `secondary_opts`.
    given: Vec<(&'a ParamSpec, bool)>,
    /// Number of positional arguments of `command` found so far.
    words: usize,
    /// Whether an option followed a positional argument of `command`.
    options_after_words: bool,
}

impl<'a> Scan<'a> {
    fn run(&mut self) -> Step {
        let args = self.args;
        while let Some(token) = args.get(self.next) {
            self.next += 1;
            if token == "--" {
                if !self.command.subcommands.is_empty() && self.next < args.len() {
                    return for_python("`--` before the subcommand");
                }
                while let Some(word) = args.get(self.next) {
                    self.next += 1;
                    self.word(word)?;
                }
            } else if is_option(token) || has_unusual_prefix(self.command, token) {
                self.options_after_words |= self.words > 0;
                self.option(token)?;
            } else if let Some(sub) = self.command.subcommands.get(token) {
                self.parents.push(self.command);
                self.command = sub;
                self.words = 0;
                self.options_after_words = false;
            } else {
                self.word(token)?;
            }
        }
        self.finish()
    }

    fn option(&mut self, token: &str) -> Step {
        // `-o` and `-out` can be this option, a shortened one or a group of flags
        if has_unusual_option(self.command) && !token.starts_with("--") && token != "-h" {
            return for_python(format!("'{token}' can be an option clap doesn't know"));
        }
        if !token.starts_with("--") {
            return self.short_options(token);
        }
        let (name, value) = match token.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (token, None),
        };
        if let Some((param, is_secondary)) = find_option(self.command, name) {
            self.found(param, is_secondary)?;
            return match value {
                _ if is_flag(param) => GO_ON,
                Some(value) => check_number(param, value),
                None => self.values(param),
            };
        }
        if name != "--help" && is_abbreviation(self.command, name) {
            return for_python(format!("'{name}' is the beginning of an option"));
        }
        if name != "--help" && self.command.ignore_unknown_options {
            return for_python(format!("the program gets unknown options like '{name}'"));
        }
        FOR_CLAP
    }

    /// `-v`, `-vq`, `-j4`, `-j 4`
    fn short_options(&mut self, token: &str) -> Step {
        let mut chars = token.chars();
        chars.next();
        while let Some(ch) = chars.next() {
            let Some((param, is_secondary)) = find_option(self.command, &format!("-{ch}")) else {
                if is_negative_number(token) {
                    return for_python(format!("'{token}' can be a number"));
                }
                if self.command.ignore_unknown_options {
                    return for_python(format!("the program gets unknown options like '{token}'"));
                }
                return FOR_CLAP; // `-h`, or unknown
            };
            self.found(param, is_secondary)?;
            if !is_flag(param) {
                let value = chars.as_str();
                if value.starts_with('=') {
                    return for_python(format!("the '=' in '{token}' can belong to the value"));
                }
                return match value {
                    "" => self.values(param),
                    value => check_number(param, value),
                };
            }
        }
        GO_ON
    }

    fn found(&mut self, param: &'a ParamSpec, is_secondary: bool) -> Step {
        if !is_known_to_clap(param) {
            return for_python(format!("clap doesn't know the option '{}'", param.name));
        }
        // The framework runs these first, whatever else is missing or wrong
        if param.is_eager || is_version(param) {
            return for_python(format!("option '{}' comes before the others", param.name));
        }
        let repeated = self
            .given
            .iter()
            .any(|(given, _)| std::ptr::eq(*given, param));
        if repeated && !param.multiple && !param.count {
            return for_python(format!("option '{}' is given twice", param.name));
        }
        self.given.push((param, is_secondary));
        GO_ON
    }

    /// Takes the values that follow the option `param`.
    fn values(&mut self, param: &ParamSpec) -> Step {
        let (min, max) = value_range(param);
        if max == 0 {
            // an argparse action of the program without values
            return for_python(format!("the program itself handles '{}'", param.name));
        }
        if takes_the_rest(param) {
            return for_python(format!("'{}' takes all other arguments", param.name));
        }
        let args = self.args;
        let mut count = 0;
        while let Some(value) = args.get(self.next).filter(|_| count < max) {
            if is_option(value) {
                if count < min || is_negative_number(value) {
                    return for_python(format!("'{value}' can be a value of '{}'", param.name));
                }
                break;
            }
            check_number(param, value)?;
            self.next += 1;
            count += 1;
        }
        if count < min { FOR_CLAP } else { GO_ON }
    }

    /// A positional argument.
    fn word(&mut self, word: &str) -> Step {
        self.words += 1;
        let params: Vec<&ParamSpec> = positionals(self.command).collect();
        let room: usize = params
            .iter()
            .fold(0, |sum, p| sum.saturating_add(value_range(p).1));
        let takes_more = |p: &ParamSpec| p.allow_positional;
        if self.words > room
            && (self.command.allow_extra_args || self.command.params.iter().any(takes_more))
        {
            return for_python(format!(
                "the program can take more arguments, like '{word}'"
            ));
        }
        if params.is_empty() {
            return FOR_CLAP; // an unknown command or an argument too many
        }
        if let Some(index) = params.iter().position(|p| takes_the_rest(p)) {
            let before: usize = params[..index].iter().map(|p| value_range(p).0).sum();
            // the rest starts after the last one before it, `ls` in `run ls --help`
            if self.words >= before {
                return for_python(format!(
                    "'{}' takes all other arguments",
                    params[index].name
                ));
            }
        }
        if self.options_after_words && params.iter().any(|p| value_range(p) != (1, 1)) {
            return for_python("arguments on both sides of an option");
        }
        if is_order_ambiguous(&params) {
            return for_python("clap would assign the arguments in another way");
        }
        for param in params {
            check_number(param, word)?;
        }
        GO_ON
    }

    /// All arguments are read, and there was nothing special.
    fn finish(&self) -> Step {
        if has_unusual_option(self.command) {
            return for_python("the command has options clap doesn't know");
        }
        // argparse and Click programs can do something without a command, or print their help
        let words = positionals(self.command).count();
        if !self.command.subcommands.is_empty() && self.words <= words {
            return for_python("no subcommand");
        }
        // The frameworks have their own rules for these: words for yes and no, empty ones, lists
        let mut params = self
            .parents
            .iter()
            .chain([&self.command])
            .flat_map(|c| &c.params);
        if let Some(name) = params.find_map(|param| {
            // Secondary switch flags (`--no-debug`) are a separate clap Arg, so clap still
            // evaluates the primary flag's envvar unless the primary flag itself was passed.
            let given_primary = self
                .given
                .iter()
                .any(|(given, is_secondary)| std::ptr::eq(*given, param) && !is_secondary);
            let name = param
                .envvar
                .as_deref()
                .filter(|name| !given_primary && !name.is_empty())?;
            std::env::var_os(name).map(|_| name)
        }) {
            return for_python(format!("the environment variable '{name}' is set"));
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

fn find_option<'a>(command: &'a CommandSpec, name: &str) -> Option<(&'a ParamSpec, bool)> {
    options(command).find_map(|p| {
        if p.opts.iter().any(|n| n == name) {
            Some((p, false))
        } else if p.secondary_opts.iter().any(|n| n == name) {
            Some((p, true))
        } else {
            None
        }
    })
}

fn is_flag(param: &ParamSpec) -> bool {
    param.is_flag || param.count
}

/// `--version` of argparse isn't marked as eager.
fn is_version(param: &ParamSpec) -> bool {
    param.is_flag && param.opts.iter().any(|o| o == "--version" || o == "-V")
}

/// The smallest and the largest number of values of an option or argument.
fn value_range(param: &ParamSpec) -> (usize, usize) {
    match &param.nargs {
        None => (1, 1),
        Some(Nargs::Int(n)) => usize::try_from(*n).map_or((0, usize::MAX), |n| (n, n)),
        Some(Nargs::Str(s)) if s == "?" => (0, 1),
        Some(Nargs::Str(s)) if s == "+" => (1, usize::MAX),
        Some(Nargs::Str(_)) => (0, usize::MAX),
    }
}

/// Whether clap fills these positional arguments in another way than the frameworks. It gives
/// each the values it can take, in order, and only leaves one for a single last argument.
fn is_order_ambiguous(params: &[&ParamSpec]) -> bool {
    let several = params.iter().position(|p| value_range(p).1 > 1);
    let after = several.map_or(0, |index| params.len() - index - 1);
    let is_last_single = params.last().is_some_and(|p| value_range(p) == (1, 1));
    let optional = |p: &&ParamSpec| !p.required && value_range(p).1 == 1;
    let optional = params.iter().position(optional);
    after > 1
        || after == 1 && !is_last_single
        || optional.is_some_and(|index| params[index..].iter().any(|p| p.required))
}

/// argparse accepts the beginning of an option name. Click rejects it and suggests the name.
fn is_abbreviation(command: &CommandSpec, name: &str) -> bool {
    let known = options(command).flat_map(names).map(String::as_str);
    name.len() > 2 && known.chain(["--help"]).any(|n| n.starts_with(name))
}

fn is_negative_number(token: &str) -> bool {
    let digits = token.strip_prefix('-').unwrap_or_default();
    let digits = digits.strip_prefix('.').unwrap_or(digits);
    digits.starts_with(|c: char| c.is_ascii_digit())
}

/// Numbers that Python reads and clap rejects (`1_000`, more digits than an `i64` has), or that
/// JSON doesn't have (`inf`, `nan`).
fn check_number(param: &ParamSpec, value: &str) -> Step {
    let Some(plain) = without_digit_separators(value.trim()) else {
        return GO_ON;
    };
    let only_for_python = match param.value_type.as_deref() {
        _ if param.choices.is_some() => false,
        Some("int") => {
            let digits = plain.strip_prefix(['+', '-']).unwrap_or(&plain);
            let is_int = !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit());
            is_int && value.parse::<i64>().is_err()
        }
        Some("float") => match value.parse::<f64>() {
            Ok(number) => !number.is_finite(),
            Err(_) => plain.parse::<f64>().is_ok(),
        },
        _ => false,
    };
    if only_for_python {
        return for_python(format!("'{value}' is a number for Python"));
    }
    GO_ON
}

/// `1_000` as `1000`, `None` if an underscore isn't between two digits.
fn without_digit_separators(number: &str) -> Option<String> {
    let parts: Vec<&str> = number.split('_').collect();
    let is_digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let valid = |w: &[&str]| is_digit(w[0].chars().last()) && is_digit(w[1].chars().next());
    parts.windows(2).all(valid).then(|| parts.concat())
}

/// `nargs=argparse.REMAINDER`
fn takes_the_rest(param: &ParamSpec) -> bool {
    matches!(&param.nargs, Some(Nargs::Str(s)) if s == "...")
}

/// Whether clap can have an option with one of the main names of `param`: `--name` or `-n`, but
/// not `-name` or `+n`.
pub fn is_known_to_clap(param: &ParamSpec) -> bool {
    param.opts.iter().any(|o| is_usual_name(o))
        && (param.secondary_opts.is_empty()
            || param.secondary_opts.iter().any(|o| is_usual_name(o)))
}

fn is_usual_name(name: &str) -> bool {
    match name.strip_prefix("--") {
        Some(long) => !long.is_empty(),
        None => name.starts_with('-') && name.chars().count() == 2,
    }
}

fn has_unusual_option(command: &CommandSpec) -> bool {
    options(command).flat_map(names).any(|n| !is_usual_name(n))
}

fn has_unusual_prefix(command: &CommandSpec, token: &str) -> bool {
    let first = |s: &str| s.chars().next().filter(|c| *c != '-');
    let prefix = first(token);
    prefix.is_some() && options(command).flat_map(names).any(|n| first(n) == prefix)
}
