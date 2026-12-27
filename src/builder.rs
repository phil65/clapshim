use clap::builder::styling::{AnsiColor, Effects, Styles};
use clap::builder::{BoolishValueParser, PossibleValuesParser, ValueParser};
use clap::parser::ValueSource;
use clap::{Arg, ArgAction, ArgMatches, Command, ValueHint};
use serde_json::{Map, Number, Value};

use crate::manifest::{CommandSpec, Manifest, Nargs, ParamSpec};
use crate::scan::is_known_to_clap;

const HELP_ARG_ID: &str = "__clapshim_help";
const NEG_PREFIX: &str = "__clapshim_neg_";
const DUP_SEP: &str = "__clapshim_dup_";

/// The clap argument id of each parameter of `spec`, in order.
///
/// Click options may share one parameter (feature switches: `--upper` / `--lower` both set
/// `transform`), and parameters may be named `help` or `version` (which clap reserves for its
/// built-in flags); clap needs unique ids, so collisions get a suffix.
pub fn arg_ids(spec: &CommandSpec) -> Vec<String> {
    let mut seen = std::collections::HashSet::from(["help", "version", HELP_ARG_ID]);
    spec.params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            if seen.insert(p.name.as_str()) {
                p.name.clone()
            } else {
                format!("{}{DUP_SEP}{i}", p.name)
            }
        })
        .collect()
}

/// Whether several parameters of `spec` set the same Python parameter. Such commands can't be
/// dispatched directly (which option wins is Click's business): they pass through.
pub fn has_shared_params(spec: &CommandSpec) -> bool {
    let mut seen = std::collections::HashSet::new();
    !spec.params.iter().all(|p| seen.insert(p.name.as_str()))
}

/// Whether an option of `spec` got its value from an environment variable.
pub fn has_env_values(spec: &CommandSpec, matches: &ArgMatches) -> bool {
    let from_env = Some(ValueSource::EnvVariable);
    arg_ids(spec)
        .iter()
        .any(|id| matches.value_source(id) == from_env)
}

/// Shared modern CLI color palette (matches `uv` / `cargo` style).
pub fn clap_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::BrightCyan.on_default() | Effects::BOLD)
        .usage(AnsiColor::BrightCyan.on_default() | Effects::BOLD)
        .literal(AnsiColor::BrightGreen.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::Cyan.on_default())
        .valid(AnsiColor::Green.on_default())
        .invalid(AnsiColor::Red.on_default() | Effects::BOLD)
        .error(AnsiColor::Red.on_default() | Effects::BOLD)
}

/// Build a dynamic `clap::Command` tree from a `Manifest`.
pub fn build_command(manifest: &Manifest) -> Command {
    let mut cmd = build_subcommand(&manifest.command, manifest.version.as_deref());
    cmd = cmd.name(manifest.name.clone()).styles(clap_styles());
    cmd
}

fn build_subcommand(spec: &CommandSpec, version: Option<&str>) -> Command {
    let mut cmd = Command::new(spec.name.clone()).styles(clap_styles());

    if !spec.description.is_empty() {
        let trimmed = spec.description.trim();
        let prefix = if spec.deprecated { "[deprecated] " } else { "" };
        if let Some((first_para, _)) = trimmed.split_once("\n\n") {
            let short = format!(
                "{prefix}{}",
                first_para.split_whitespace().collect::<Vec<_>>().join(" ")
            );
            let long = format!("{prefix}{trimmed}");
            cmd = cmd.about(short).long_about(long);
        } else {
            cmd = cmd.about(format!("{prefix}{trimmed}"));
        }
    } else if spec.deprecated {
        cmd = cmd.about("[deprecated]".to_string());
    }
    let mut after_help = other_options_help(spec);
    if let Some(epilog) = &spec.epilog
        && !epilog.is_empty()
    {
        after_help.push(epilog.clone());
    }
    if !after_help.is_empty() {
        cmd = cmd.after_help(after_help.join("\n\n"));
    }
    if spec.hidden {
        cmd = cmd.hide(true);
    }

    let has_opt = |pred: fn(&str) -> bool| {
        spec.params
            .iter()
            .any(|p| p.opts.iter().chain(&p.secondary_opts).any(|o| pred(o)))
    };
    let uses_version_flag = has_opt(|o| o == "-V" || o == "--version");
    if let Some(v) = version
        && !uses_version_flag
    {
        cmd = cmd.version(v.to_string());
    }

    let uses_short_h = has_opt(|o| o == "-h");
    let uses_long_help = has_opt(|o| o == "--help");
    if uses_long_help {
        cmd = cmd.disable_help_flag(true);
    } else if uses_short_h {
        cmd = cmd.disable_help_flag(true).arg(
            Arg::new(HELP_ARG_ID)
                .long("help")
                .action(ArgAction::Help)
                .help("Print help"),
        );
    }

    for (param, id) in spec.params.iter().zip(arg_ids(spec)) {
        for arg in build_args(param, &id) {
            cmd = cmd.arg(arg);
        }
    }

    if !spec.subcommands.is_empty() {
        for sub in spec.subcommands.values() {
            cmd = cmd.subcommand(build_subcommand(sub, None));
        }
        if !spec.has_callback {
            cmd = cmd.subcommand_required(true).arg_required_else_help(true);
        }
        // clap's own `help` command would hide the program's (Cleo always has one)
        if spec.subcommands.contains_key("help") {
            cmd = cmd.disable_help_subcommand(true);
        }
    }

    cmd
}

/// The options clap can't have (`-out`, `+w`), for the end of the help.
fn other_options_help(spec: &CommandSpec) -> Vec<String> {
    let is_option = |p: &&ParamSpec| p.param_type_name != "argument" && !p.opts.is_empty();
    let lines: Vec<String> = spec
        .params
        .iter()
        .filter(is_option)
        .filter(|p| !p.hidden && !is_known_to_clap(p))
        .map(|p| {
            let names = [p.opts.join(", "), p.secondary_opts.join(", ")];
            let names = names.join(" / ");
            let names = names.trim_end_matches(" / ");
            let help = p.help.as_deref().unwrap_or_default();
            format!("  {names}  {help}").trim_end().to_string()
        })
        .collect();
    match lines.is_empty() {
        true => Vec::new(),
        false => vec![format!("Other options:\n{}", lines.join("\n"))],
    }
}

fn neg_arg_id(name: &str) -> String {
    format!("{NEG_PREFIX}{name}")
}

fn apply_opt_flags(mut arg: Arg, opts: &[String]) -> Arg {
    let mut has_short = false;
    let mut has_long = false;
    for opt in opts {
        if let Some(long_name) = opt.strip_prefix("--") {
            if !has_long {
                arg = arg.long(long_name.to_string());
                has_long = true;
            } else {
                arg = arg.visible_alias(long_name.to_string());
            }
        } else if let Some(short_str) = opt.strip_prefix('-')
            && short_str.chars().count() == 1
            && let Some(ch) = short_str.chars().next()
        {
            if !has_short {
                arg = arg.short(ch);
                has_short = true;
            } else {
                arg = arg.visible_short_alias(ch);
            }
        }
    }
    arg
}

fn build_args(param: &ParamSpec, id: &str) -> Vec<Arg> {
    let mut out = Vec::new();
    let is_positional = param.param_type_name == "argument" || param.opts.is_empty();
    // Without a name, clap would take it for a positional argument
    if !is_positional && !is_known_to_clap(param) {
        return out;
    }

    let mut arg = Arg::new(id.to_string()).hide_env_values(true);
    if !is_positional {
        arg = apply_opt_flags(arg, &param.opts);
    }

    let help = param.help.as_deref().unwrap_or_default();
    let help = match unchecked_default(param) {
        Some(def) if !def.is_empty() => format!("{help} [default: {def}]").trim_start().to_string(),
        _ => help.to_string(),
    };
    if !help.is_empty() {
        arg = arg.help(help);
    }
    if let Some(heading) = &param.help_heading
        && !heading.is_empty()
    {
        arg = arg.help_heading(heading.clone());
    }
    if param.hidden {
        arg = arg.hide(true);
    }
    if let Some(mv) = &param.metavar
        && !mv.is_empty()
    {
        arg = arg.value_name(mv.clone());
    } else if id != param.name && !param.is_flag && !param.count {
        arg = arg.value_name(param.name.to_uppercase());
    }
    if let Some(ev) = &param.envvar
        && !ev.is_empty()
    {
        arg = arg.env(ev.clone());
    }

    let has_secondary = param.is_flag && !param.count && !param.secondary_opts.is_empty();
    let neg_id = neg_arg_id(id);

    if param.count {
        arg = arg.action(ArgAction::Count);
    } else if param.is_flag {
        arg = arg.action(ArgAction::SetTrue);
        if has_secondary {
            arg = arg.overrides_with(neg_id.clone());
        }
    } else {
        arg = configure_value_arg(arg, param);
    }

    out.push(arg);

    if has_secondary {
        let mut neg = Arg::new(neg_id)
            .action(ArgAction::SetTrue)
            .overrides_with(id.to_string());
        neg = apply_opt_flags(neg, &param.secondary_opts);
        if let Some(heading) = &param.help_heading
            && !heading.is_empty()
        {
            neg = neg.help_heading(heading.clone());
        }
        if param.hidden {
            neg = neg.hide(true);
        }
        out.push(neg);
    }

    out
}

fn configure_value_arg(mut arg: Arg, param: &ParamSpec) -> Arg {
    if param.multiple {
        arg = arg.action(ArgAction::Append);
    } else {
        arg = arg.action(ArgAction::Set);
    }

    if let Some(nargs) = &param.nargs {
        match nargs {
            Nargs::Int(n) if *n < 0 => {
                arg = arg.num_args(0..);
            }
            Nargs::Int(n) if *n > 1 => {
                arg = arg.num_args(*n as usize);
            }
            Nargs::Str(s) => match s.as_str() {
                "*" | "..." => arg = arg.num_args(0..),
                "+" => arg = arg.num_args(1..),
                "?" => arg = arg.num_args(0..=1),
                _ => {}
            },
            _ => {}
        }
    }

    if param.required && param.default.is_none() {
        arg = arg.required(true);
    }

    if let Some(choices) = &param.choices
        && !choices.is_empty()
    {
        arg = arg
            .value_parser(PossibleValuesParser::new(choices.clone()))
            .ignore_case(!param.case_sensitive);
    } else if let Some(vt) = &param.value_type {
        let range = NumRange::from_param(param);
        match vt.as_str() {
            "int" => {
                arg = match range {
                    Some(range) => arg.value_parser(move |s: &str| range.parse_int(s)),
                    None => arg.value_parser(clap::value_parser!(i64)),
                };
            }
            "float" => {
                arg = match range {
                    Some(range) => arg.value_parser(move |s: &str| range.parse_float(s)),
                    None => arg.value_parser(clap::value_parser!(f64)),
                };
            }
            // Click's BOOL accepts the same words (1/0, true/false, t/f, yes/no, y/n, on/off)
            "bool" => {
                arg = arg.value_parser(BoolishValueParser::new());
            }
            "path" => {
                arg = arg.value_hint(ValueHint::AnyPath);
            }
            "file" => {
                arg = arg.value_hint(ValueHint::FilePath);
            }
            "directory" | "dir" => {
                arg = arg.value_hint(ValueHint::DirPath);
            }
            _ => {
                arg = arg.value_parser(ValueParser::string());
            }
        }
    }

    if let Some(def_str) = default_value(param)
        && accepts(param, &def_str)
    {
        arg = arg.default_value(def_str);
    }

    arg
}

/// The default of a value option as clap gets and shows it.
fn default_value(param: &ParamSpec) -> Option<String> {
    let takes_value = !param.is_flag && !param.count && !param.multiple;
    param
        .default
        .as_ref()
        .filter(|_| takes_value)
        .and_then(default_display_str)
}

/// A default the option itself doesn't accept (`choices=["fast"], default="auto"` in argparse,
/// which doesn't check it). clap would report it as an error, so it's only shown in the help.
fn unchecked_default(param: &ParamSpec) -> Option<String> {
    default_value(param).filter(|def| !accepts(param, def))
}

/// Whether the value parser of `param` takes `value`.
fn accepts(param: &ParamSpec, value: &str) -> bool {
    if let Some(choices) = param.choices.as_ref().filter(|c| !c.is_empty()) {
        return choices
            .iter()
            .any(|c| c == value || !param.case_sensitive && c.eq_ignore_ascii_case(value));
    }
    let range = NumRange::from_param(param);
    match (param.value_type.as_deref(), range) {
        (Some("int"), Some(range)) => range.parse_int(value).is_ok(),
        (Some("int"), None) => value.parse::<i64>().is_ok(),
        (Some("float"), Some(range)) => range.parse_float(value).is_ok(),
        (Some("float"), None) => value.parse::<f64>().is_ok(),
        (Some("bool"), _) => matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "t" | "yes" | "y" | "on" | "1" | "false" | "f" | "no" | "n" | "off" | "0"
        ),
        _ => true,
    }
}

/// A numeric range checked like Click's `IntRange` / `FloatRange` (and Typer's `min` / `max`).
#[derive(Debug, Clone)]
struct NumRange {
    min: Option<f64>,
    max: Option<f64>,
    min_open: bool,
    max_open: bool,
    clamp: bool,
    /// Click's description of the range, e.g. `0<=x<10` or `x>=1` (bounds as declared).
    label: String,
}

impl NumRange {
    fn from_param(param: &ParamSpec) -> Option<Self> {
        let bound = |n: &Option<Number>| n.as_ref().and_then(Number::as_f64);
        let (min, max) = (bound(&param.min), bound(&param.max));
        let op = |open: bool| if open { "<" } else { "<=" };
        let label = match (&param.min, &param.max) {
            (None, None) => return None,
            (None, Some(hi)) => format!("x{}{hi}", op(param.max_open)),
            (Some(lo), None) => format!("x{}{lo}", if param.min_open { ">" } else { ">=" }),
            (Some(lo), Some(hi)) => {
                format!("{lo}{}x{}{hi}", op(param.min_open), op(param.max_open))
            }
        };
        Some(Self {
            min,
            max,
            min_open: param.min_open,
            max_open: param.max_open,
            clamp: param.clamp,
            label,
        })
    }

    fn below_min(&self, v: f64) -> bool {
        self.min
            .is_some_and(|m| if self.min_open { v <= m } else { v < m })
    }

    fn above_max(&self, v: f64) -> bool {
        self.max
            .is_some_and(|m| if self.max_open { v >= m } else { v > m })
    }

    fn parse_int(&self, s: &str) -> Result<i64, String> {
        let v: i64 = s
            .trim()
            .parse()
            .map_err(|_| format!("'{s}' is not a valid integer."))?;
        if self.clamp {
            // Click clamps an open integer bound to the next integer inside the range
            if let Some(min) = self.min
                && self.below_min(v as f64)
            {
                return Ok(min as i64 + i64::from(self.min_open));
            }
            if let Some(max) = self.max
                && self.above_max(v as f64)
            {
                return Ok(max as i64 - i64::from(self.max_open));
            }
        }
        if self.below_min(v as f64) || self.above_max(v as f64) {
            return Err(format!("{v} is not in the range {}.", self.label));
        }
        Ok(v)
    }

    fn parse_float(&self, s: &str) -> Result<f64, String> {
        let v: f64 = s
            .trim()
            .parse()
            .map_err(|_| format!("'{s}' is not a valid float."))?;
        if self.clamp {
            if let Some(min) = self.min
                && self.below_min(v)
            {
                return Ok(min);
            }
            if let Some(max) = self.max
                && self.above_max(v)
            {
                return Ok(max);
            }
        }
        if self.below_min(v) || self.above_max(v) {
            // `{:?}` prints like Python's float repr: `1.0`, not `1`
            return Err(format!("{v:?} is not in the range {}.", self.label));
        }
        Ok(v)
    }
}

fn default_display_str(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Array(_) | Value::Object(_) => None,
        Value::Bool(b) => Some(b.to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) => Some(s.clone()),
    }
}

/// Walk `ArgMatches` and `CommandSpec` in lockstep to locate the matched leaf command and matches.
pub fn resolve_matched<'a>(
    spec: &'a CommandSpec,
    matches: &'a ArgMatches,
) -> (&'a CommandSpec, &'a ArgMatches) {
    if let Some((sub_name, sub_matches)) = matches.subcommand()
        && let Some(sub_spec) = spec.subcommands.get(sub_name)
    {
        return resolve_matched(sub_spec, sub_matches);
    }
    (spec, matches)
}

/// Extract parsed argument values for direct Python dispatch as a JSON object.
pub fn extract_kwargs(spec: &CommandSpec, matches: &ArgMatches) -> Map<String, Value> {
    let mut kwargs = Map::new();
    for (param, id) in spec.params.iter().zip(arg_ids(spec)) {
        if !param.expose_value {
            continue;
        }
        let val = extract_param_value(param, &id, matches);
        kwargs.insert(param.name.clone(), val);
    }
    kwargs
}

/// The parameters that weren't given, and whether the framework checks their value (a range or
/// choices: it can also change the value, to the bound or the declared spelling). Their default in the manifest is the one from the time of the
/// export (`Path.cwd()`), and `null` can stand for `None`, `False` or an empty list: only the
/// function knows.
pub fn params_not_given(spec: &CommandSpec, matches: &ArgMatches) -> Vec<(String, bool)> {
    let is_checked = |param: &ParamSpec| {
        param.choices.is_some() || param.min.is_some() || param.max.is_some() || param.clamp
    };
    let from_user = [
        Some(ValueSource::CommandLine),
        Some(ValueSource::EnvVariable),
    ];
    let is_given = |id: &str| from_user.contains(&matches.value_source(id));
    spec.params
        .iter()
        .zip(arg_ids(spec))
        .filter(|(param, _)| param.expose_value)
        .filter(|(param, id)| {
            let has_negation = param.is_flag && !param.secondary_opts.is_empty();
            !is_given(id) && !(has_negation && is_given(&neg_arg_id(id)))
        })
        .map(|(param, _)| (param.name.clone(), is_checked(param)))
        .collect()
}

fn is_multi(param: &ParamSpec) -> bool {
    param.multiple
        || matches!(&param.nargs, Some(Nargs::Int(n)) if *n != 1)
        || matches!(&param.nargs, Some(Nargs::Str(s)) if s == "*" || s == "+")
}

/// The choice a case-insensitive value stands for (Click passes the declared spelling).
fn canonical_choice(param: &ParamSpec, value: &str) -> Value {
    let canonical = (!param.case_sensitive)
        .then_some(param.choices.as_ref())
        .flatten()
        .and_then(|choices| choices.iter().find(|c| c.eq_ignore_ascii_case(value)));
    Value::String(canonical.map_or(value, String::as_str).to_string())
}

fn extract_param_value(param: &ParamSpec, id: &str, matches: &ArgMatches) -> Value {
    if param.count {
        let count = matches.get_count(id);
        if count > 0 {
            return Value::Number(u64::from(count).into());
        }
        return param
            .default
            .clone()
            .unwrap_or_else(|| Value::Number(0.into()));
    }

    if param.is_flag {
        // The value the flag stores when given; `flag_value_json` is missing in older manifests
        let stored = param.flag_value_json.clone().filter(|v| !v.is_null());
        let neg_id = neg_arg_id(id);
        let is_switch = !param.secondary_opts.is_empty();
        if is_switch && matches.get_flag(&neg_id) {
            return Value::Bool(false);
        }
        if matches.get_flag(id) {
            if is_switch {
                return Value::Bool(true);
            }
            // Click passes `flag_value`: False for `--no-color` (default True), "upper" for
            // `flag_value="upper"`
            return stored.unwrap_or(Value::Bool(param.flag_value));
        }
        // An unset non-bool flag without a default is None in Click, a bool flag False
        let unset = match stored {
            Some(Value::Bool(_)) | None => Value::Bool(false),
            Some(_) => Value::Null,
        };
        return param.default.clone().unwrap_or(unset);
    }

    let has_choices = param.choices.as_ref().is_some_and(|c| !c.is_empty());
    let vt = if has_choices {
        "str"
    } else {
        param.value_type.as_deref().unwrap_or("str")
    };

    if is_multi(param) {
        let items: Option<Vec<Value>> = match vt {
            "int" => matches
                .get_many::<i64>(id)
                .map(|vals| vals.map(|v| Value::Number((*v).into())).collect()),
            "float" => matches.get_many::<f64>(id).map(|vals| {
                vals.filter_map(|v| serde_json::Number::from_f64(*v).map(Value::Number))
                    .collect()
            }),
            "bool" => matches
                .get_many::<bool>(id)
                .map(|vals| vals.map(|v| Value::Bool(*v)).collect()),
            _ => matches
                .get_many::<String>(id)
                .map(|vals| vals.map(|v| canonical_choice(param, v)).collect()),
        };
        if let Some(list) = items {
            return Value::Array(list);
        }
        // An option for two values that wasn't given is None in Click, not an empty list
        let is_fixed = !param.multiple && matches!(&param.nargs, Some(Nargs::Int(n)) if *n > 1);
        let unset = match is_fixed {
            true => Value::Null,
            false => Value::Array(Vec::new()),
        };
        return param.default.clone().unwrap_or(unset);
    }

    match vt {
        "int" => matches
            .get_one::<i64>(id)
            .map(|v| Value::Number((*v).into()))
            .or_else(|| param.default.clone())
            .unwrap_or(Value::Null),
        "float" => matches
            .get_one::<f64>(id)
            .and_then(|v| serde_json::Number::from_f64(*v).map(Value::Number))
            .or_else(|| param.default.clone())
            .unwrap_or(Value::Null),
        "bool" => matches
            .get_one::<bool>(id)
            .map(|v| Value::Bool(*v))
            .or_else(|| param.default.clone())
            .unwrap_or(Value::Null),
        _ => matches
            .get_one::<String>(id)
            .map(|v| canonical_choice(param, v))
            .or_else(|| param.default.clone())
            .unwrap_or(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{DispatchSpec, Entrypoint};
    use serde_json::json;
    use std::collections::BTreeMap;

    fn sample_manifest() -> Manifest {
        let mut subcommands = BTreeMap::new();
        subcommands.insert(
            "build".to_string(),
            CommandSpec {
                name: "build".to_string(),
                description: "Build docs".to_string(),
                usage: String::new(),
                epilog: None,
                deprecated: false,
                hidden: false,
                has_callback: true,
                dispatch: DispatchSpec::Direct {
                    module: "demo.build".to_string(),
                    qualname: "run_build".to_string(),
                    coercions: BTreeMap::from([("out".to_string(), "path".to_string())]),
                },
                params: vec![
                    ParamSpec {
                        name: "out".to_string(),
                        param_type_name: "argument".to_string(),
                        opts: vec![],
                        secondary_opts: vec![],
                        help: Some("Output dir".to_string()),
                        help_heading: None,
                        default: None,
                        envvar: None,
                        value_type: Some("path".to_string()),
                        required: true,
                        is_flag: false,
                        flag_value: false,
                        count: false,
                        multiple: false,
                        nargs: Some(Nargs::Int(1)),
                        hidden: false,
                        metavar: None,
                        choices: None,
                        case_sensitive: true,
                        flag_value_json: None,
                        min: None,
                        max: None,
                        min_open: false,
                        max_open: false,
                        clamp: false,
                        is_eager: false,
                        expose_value: true,
                        allow_positional: false,
                    },
                    ParamSpec {
                        name: "strict".to_string(),
                        param_type_name: "option".to_string(),
                        opts: vec!["--strict".to_string()],
                        secondary_opts: vec!["--no-strict".to_string()],
                        help: Some("Fail on warnings".to_string()),
                        help_heading: Some("Build options".to_string()),
                        default: Some(Value::Bool(true)),
                        envvar: None,
                        value_type: Some("bool".to_string()),
                        required: false,
                        is_flag: true,
                        flag_value: true,
                        count: false,
                        multiple: false,
                        nargs: None,
                        hidden: false,
                        metavar: None,
                        choices: None,
                        case_sensitive: true,
                        flag_value_json: None,
                        min: None,
                        max: None,
                        min_open: false,
                        max_open: false,
                        clamp: false,
                        is_eager: false,
                        expose_value: true,
                        allow_positional: false,
                    },
                    ParamSpec {
                        name: "jobs".to_string(),
                        param_type_name: "option".to_string(),
                        opts: vec!["-j".to_string(), "--jobs".to_string()],
                        secondary_opts: vec![],
                        help: Some("Parallel jobs".to_string()),
                        help_heading: None,
                        default: Some(Value::Number(4.into())),
                        envvar: None,
                        value_type: Some("int".to_string()),
                        required: false,
                        is_flag: false,
                        flag_value: false,
                        count: false,
                        multiple: false,
                        nargs: Some(Nargs::Int(1)),
                        hidden: false,
                        metavar: None,
                        choices: None,
                        case_sensitive: true,
                        flag_value_json: None,
                        min: None,
                        max: None,
                        min_open: false,
                        max_open: false,
                        clamp: false,
                        is_eager: false,
                        expose_value: true,
                        allow_positional: false,
                    },
                    ParamSpec {
                        name: "verbose".to_string(),
                        param_type_name: "option".to_string(),
                        opts: vec!["-v".to_string()],
                        secondary_opts: vec![],
                        help: Some("Verbosity".to_string()),
                        help_heading: None,
                        default: Some(Value::Number(0.into())),
                        envvar: None,
                        value_type: Some("int".to_string()),
                        required: false,
                        is_flag: true,
                        flag_value: true,
                        count: true,
                        multiple: false,
                        nargs: None,
                        hidden: false,
                        metavar: None,
                        choices: None,
                        case_sensitive: true,
                        flag_value_json: None,
                        min: None,
                        max: None,
                        min_open: false,
                        max_open: false,
                        clamp: false,
                        is_eager: false,
                        expose_value: true,
                        allow_positional: false,
                    },
                ],
                subcommands: BTreeMap::new(),
                ignore_unknown_options: false,
                allow_extra_args: false,
            },
        );
        Manifest {
            schema_version: 1,
            name: "demo".to_string(),
            version: Some("1.0.0".to_string()),
            python: "python3".to_string(),
            python_options: Vec::new(),
            original_script: None,
            entrypoint: Entrypoint {
                module: "demo.cli".to_string(),
                attr: "main".to_string(),
            },
            watched_files: vec![],
            wrap_options: None,
            command: CommandSpec {
                name: "demo".to_string(),
                description: "Demo CLI".to_string(),
                usage: String::new(),
                epilog: None,
                deprecated: false,
                hidden: false,
                has_callback: false,
                dispatch: DispatchSpec::Passthrough { reason: None },
                params: vec![],
                subcommands,
                ignore_unknown_options: false,
                allow_extra_args: false,
            },
        }
    }

    #[test]
    fn builds_command_and_extracts_kwargs_including_negated_flag_and_count() {
        let manifest = sample_manifest();
        let cmd = build_command(&manifest);
        let matches = cmd
            .try_get_matches_from(["demo", "build", "dist", "--no-strict", "-j", "8", "-vv"])
            .expect("valid args");
        let (leaf, leaf_matches) = resolve_matched(&manifest.command, &matches);
        assert_eq!(leaf.name, "build");
        let kwargs = extract_kwargs(leaf, leaf_matches);
        assert_eq!(kwargs.get("out"), Some(&Value::String("dist".to_string())));
        assert_eq!(kwargs.get("strict"), Some(&Value::Bool(false)));
        assert_eq!(kwargs.get("jobs"), Some(&Value::Number(8.into())));
        assert_eq!(kwargs.get("verbose"), Some(&Value::Number(2.into())));
    }

    fn flag_and_bool_params() -> Vec<ParamSpec> {
        let base = sample_manifest().command.subcommands["build"].params[1].clone();
        vec![
            // Click `--no-color`, "color", is_flag=True, flag_value=False, default=True
            ParamSpec {
                name: "color".to_string(),
                opts: vec!["--no-color".to_string()],
                secondary_opts: vec![],
                default: Some(Value::Bool(true)),
                flag_value: false,
                ..base.clone()
            },
            // Click `--mode`, type=bool (a value option, not a flag)
            ParamSpec {
                name: "mode".to_string(),
                opts: vec!["--mode".to_string()],
                secondary_opts: vec![],
                default: Some(Value::Bool(false)),
                is_flag: false,
                flag_value: false,
                nargs: Some(Nargs::Int(1)),
                ..base
            },
        ]
    }

    #[test]
    fn flag_value_false_and_bool_options_reach_python_as_click_passes_them() {
        // Failed before the fix: `--no-color` (flag_value=False) passed True, and a `type=bool`
        // option passed the strings "true" / "false" (the default "false" is truthy in Python).
        let mut manifest = sample_manifest();
        let build = manifest.command.subcommands.get_mut("build").unwrap();
        build.params = flag_and_bool_params();
        let cases: [(&[&str], bool, bool); 4] = [
            (&[], true, false),
            (&["--no-color"], false, false),
            (&["--mode", "yes"], true, true),
            (&["--mode", "Off"], true, false),
        ];
        for (args, color, mode) in cases {
            let argv = ["demo", "build"].iter().chain(args);
            let matches = build_command(&manifest)
                .try_get_matches_from(argv)
                .expect("valid args");
            let (leaf, leaf_matches) = resolve_matched(&manifest.command, &matches);
            let kwargs = extract_kwargs(leaf, leaf_matches);
            assert_eq!(kwargs["color"], Value::Bool(color), "{args:?}");
            assert_eq!(kwargs["mode"], Value::Bool(mode), "{args:?}");
        }
        let bad =
            build_command(&manifest).try_get_matches_from(["demo", "build", "--mode", "maybe"]);
        assert!(bad.is_err());
    }

    #[test]
    fn renders_help_without_python() {
        let manifest = sample_manifest();
        let mut cmd = build_command(&manifest);
        let help = cmd.render_help().to_string();
        assert!(help.contains("Demo CLI"));
        assert!(help.contains("build"));
    }

    /// `build` with `params` instead of the sample ones.
    fn manifest_with(params: Vec<ParamSpec>) -> Manifest {
        let mut manifest = sample_manifest();
        manifest
            .command
            .subcommands
            .get_mut("build")
            .unwrap()
            .params = params;
        manifest
    }

    fn parse(manifest: &Manifest, args: &[&str]) -> Result<Map<String, Value>, clap::Error> {
        let argv = ["demo", "build"].iter().chain(args);
        let matches = build_command(manifest).try_get_matches_from(argv)?;
        let (leaf, leaf_matches) = resolve_matched(&manifest.command, &matches);
        Ok(extract_kwargs(leaf, leaf_matches))
    }

    /// A value option like the sample's `--jobs` (int, default 4).
    fn value_option(name: &str) -> ParamSpec {
        ParamSpec {
            name: name.to_string(),
            opts: vec![format!("--{name}")],
            default: None,
            ..sample_manifest().command.subcommands["build"].params[2].clone()
        }
    }

    /// A flag like the sample's `--strict`, without its `--no-strict` switch.
    fn flag(name: &str, stored: Value, default: Option<Value>) -> ParamSpec {
        ParamSpec {
            name: name.to_string(),
            opts: vec![format!("--{name}")],
            secondary_opts: vec![],
            default,
            flag_value: stored.as_bool().unwrap_or(true),
            flag_value_json: Some(stored),
            ..sample_manifest().command.subcommands["build"].params[1].clone()
        }
    }

    #[test]
    fn ranges_are_checked_and_clamped_like_click() {
        // Click: IntRange(0, 10, max_open=True), IntRange(1, 8, max_open=True, clamp=True),
        // FloatRange(0, 1, min_open=True)
        let manifest = manifest_with(vec![
            ParamSpec {
                min: Some(0.into()),
                max: Some(10.into()),
                max_open: true,
                ..value_option("n")
            },
            ParamSpec {
                min: Some(1.into()),
                max: Some(8.into()),
                max_open: true,
                clamp: true,
                ..value_option("jobs")
            },
            ParamSpec {
                value_type: Some("float".to_string()),
                min: Some(0.into()),
                max: Some(1.into()),
                min_open: true,
                ..value_option("ratio")
            },
        ]);
        let kwargs = parse(&manifest, &["--n", "9", "--jobs", "0", "--ratio", "1"]).unwrap();
        assert_eq!(kwargs["n"], json!(9));
        assert_eq!(kwargs["jobs"], json!(1));
        assert_eq!(kwargs["ratio"], json!(1.0));
        // clamped to the largest integer below the open bound
        assert_eq!(
            parse(&manifest, &["--jobs", "50"]).unwrap()["jobs"],
            json!(7)
        );

        let err = parse(&manifest, &["--n", "10"]).unwrap_err().to_string();
        assert!(err.contains("10 is not in the range 0<=x<10."), "{err}");
        let err = parse(&manifest, &["--ratio", "0"]).unwrap_err().to_string();
        assert!(err.contains("0.0 is not in the range 0<x<=1."), "{err}");
        assert!(parse(&manifest, &["--n", "abc"]).is_err());
    }

    #[test]
    fn case_insensitive_choices_pass_the_declared_spelling() {
        let choices = Some(vec!["json".to_string(), "Yaml".to_string()]);
        let manifest = manifest_with(vec![
            ParamSpec {
                value_type: Some("choice".to_string()),
                choices: choices.clone(),
                case_sensitive: false,
                ..value_option("fmt")
            },
            ParamSpec {
                value_type: Some("choice".to_string()),
                choices,
                ..value_option("strict_fmt")
            },
        ]);
        let kwargs = parse(&manifest, &["--fmt", "JSON", "--strict_fmt", "Yaml"]).unwrap();
        assert_eq!(kwargs["fmt"], json!("json"));
        assert_eq!(kwargs["strict_fmt"], json!("Yaml"));
        assert_eq!(
            parse(&manifest, &["--fmt", "yaml"]).unwrap()["fmt"],
            json!("Yaml")
        );
        assert!(parse(&manifest, &["--strict_fmt", "yaml"]).is_err());
    }

    #[test]
    fn flags_pass_their_flag_value() {
        // Click: `--shout` flag_value="!!" default="", `--level` flag_value=3 (no default),
        // `--no-color` flag_value=False default=True; older manifests have no flag_value_json
        let manifest = manifest_with(vec![
            flag("shout", json!("!!"), Some(json!(""))),
            flag("level", json!(3), None),
            flag("color", json!(false), Some(json!(true))),
            ParamSpec {
                flag_value_json: None,
                ..flag("old", json!(true), None)
            },
        ]);
        let given = parse(&manifest, &["--shout", "--level", "--color", "--old"]).unwrap();
        assert_eq!(given["shout"], json!("!!"));
        assert_eq!(given["level"], json!(3));
        assert_eq!(given["color"], json!(false));
        assert_eq!(given["old"], json!(true));
        let unset = parse(&manifest, &[]).unwrap();
        assert_eq!(unset["shout"], json!(""));
        assert_eq!(unset["level"], Value::Null);
        assert_eq!(unset["color"], json!(true));
        assert_eq!(unset["old"], json!(false));
    }

    #[test]
    fn options_sharing_a_parameter_build_and_parse() {
        // Click feature switch: `--upper` / `--lower` both set `transform`
        let manifest = manifest_with(vec![
            flag("transform", json!("upper"), None),
            ParamSpec {
                opts: vec!["--lower".to_string()],
                ..flag("transform", json!("lower"), Some(json!("lower")))
            },
        ]);
        let build = &manifest.command.subcommands["build"];
        assert!(has_shared_params(build));
        assert!(!has_shared_params(
            &sample_manifest().command.subcommands["build"]
        ));
        let mut cmd = build_command(&manifest);
        cmd.build(); // clap's debug assertions reject duplicate argument ids
        assert!(parse(&manifest, &["--lower"]).is_ok());
        assert!(parse(&manifest, &["--transform"]).is_ok());
    }

    #[test]
    fn params_named_help_or_version_do_not_collide_with_clap_builtins() {
        // 1. Parameter named `help` alongside `-h, --host`
        let manifest = manifest_with(vec![
            ParamSpec {
                opts: vec!["-h".to_string(), "--host".to_string()],
                value_type: Some("str".to_string()),
                ..value_option("host")
            },
            ParamSpec {
                opts: vec!["--help-topic".to_string()],
                value_type: Some("str".to_string()),
                ..value_option("help")
            },
        ]);
        let mut cmd = build_command(&manifest);
        cmd.build();
        let kwargs = parse(&manifest, &["-h", "localhost", "--help-topic", "auth"]).unwrap();
        assert_eq!(kwargs["host"], json!("localhost"));
        assert_eq!(kwargs["help"], json!("auth"));
        let help = cmd
            .find_subcommand_mut("build")
            .unwrap()
            .render_help()
            .to_string();
        assert!(help.contains("--help-topic <HELP>"), "{help}");
        assert!(!help.contains("__CLAPSHIM_DUP_"), "{help}");

        // 2. Parameter named `help` without `-h`, and parameter named `version` on versioned root
        let mut root_manifest = sample_manifest();
        root_manifest.command.subcommands.clear();
        root_manifest.command.params = vec![
            ParamSpec {
                opts: vec!["--help-topic".to_string()],
                value_type: Some("str".to_string()),
                ..value_option("help")
            },
            ParamSpec {
                opts: vec!["--target-version".to_string()],
                value_type: Some("str".to_string()),
                ..value_option("version")
            },
        ];
        let mut cmd = build_command(&root_manifest);
        cmd.build();
        let help = cmd.render_help().to_string();
        assert!(help.contains("--help-topic <HELP>"), "{help}");
        assert!(help.contains("--target-version <VERSION>"), "{help}");
        let matches = build_command(&root_manifest)
            .try_get_matches_from(["demo", "--help-topic", "cli", "--target-version", "2"])
            .unwrap();
        let kwargs = extract_kwargs(&root_manifest.command, &matches);
        assert_eq!(kwargs["help"], json!("cli"));
        assert_eq!(kwargs["version"], json!("2"));
    }

    #[test]
    fn secondary_opts_with_short_h_version_or_cleo_globals_do_not_collide() {
        // `-h` and `-V` in `secondary_opts` on a versioned root command
        let mut manifest = sample_manifest();
        manifest.command.subcommands.clear();
        manifest.command.params = vec![
            ParamSpec {
                name: "human".to_string(),
                opts: vec!["-H".to_string(), "--human".to_string()],
                secondary_opts: vec!["-h".to_string(), "--no-human".to_string()],
                ..flag("human", json!(true), Some(json!(false)))
            },
            ParamSpec {
                name: "verbose".to_string(),
                opts: vec!["-v".to_string(), "--verbose".to_string()],
                secondary_opts: vec!["-V".to_string(), "--quiet".to_string()],
                ..flag("verbose", json!(true), Some(json!(false)))
            },
        ];
        let mut cmd = build_command(&manifest);
        cmd.build();
        let help = cmd.render_help().to_string();
        assert_eq!(help.matches("  -h,").count(), 1, "{help}");
        assert_eq!(help.matches("  -V,").count(), 1, "{help}");
        let matches = build_command(&manifest)
            .try_get_matches_from(["demo", "-h", "-V"])
            .unwrap();
        let kwargs = extract_kwargs(&manifest.command, &matches);
        assert_eq!(kwargs["human"], json!(false));
        assert_eq!(kwargs["verbose"], json!(false));

        // Cleo global options must not duplicate a switch's `secondary_opts` (e.g. `--no-ansi`)
        let mut cleo_manifest = sample_manifest();
        cleo_manifest.command.usage = "demo [options] [--] <command> [<arguments>]".to_string();
        cleo_manifest
            .command
            .subcommands
            .get_mut("build")
            .unwrap()
            .params = vec![ParamSpec {
            name: "ansi".to_string(),
            opts: vec!["--ansi".to_string()],
            secondary_opts: vec!["--no-ansi".to_string()],
            ..flag("ansi", json!(true), Some(json!(true)))
        }];
        crate::cleo::complete(&mut cleo_manifest.command);
        let mut cmd = build_command(&cleo_manifest);
        cmd.build();
        let matches = build_command(&cleo_manifest)
            .try_get_matches_from(["demo", "build", "--no-ansi"])
            .unwrap();
        let (leaf, leaf_matches) = resolve_matched(&cleo_manifest.command, &matches);
        assert_eq!(extract_kwargs(leaf, leaf_matches)["ansi"], json!(false));
    }
}
