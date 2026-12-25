//! Defaults that a program reads from the environment on import (`default=os.environ.get("TOKEN")`).
//! The value belongs to the environment of the export, so the manifest doesn't get it.

use std::path::Path;

use serde_json::Value;

use crate::manifest::{CommandSpec, DispatchSpec, ParamSpec};

/// Removes the defaults that are the value of a variable of this process. Only the program knows the
/// one of a call, so it runs as a whole.
pub fn remove(spec: &mut CommandSpec) {
    let variables: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(_, value)| !value.is_empty() && !is_existing_path(value))
        .collect();
    remove_values(spec, &variables);
}

/// `Path.cwd()` and `Path.home()` are the values of `PWD` and `HOME`.
fn is_existing_path(value: &str) -> bool {
    let path = Path::new(value);
    path.is_absolute() && path.exists()
}

fn remove_values(spec: &mut CommandSpec, variables: &[(String, String)]) {
    for param in &mut spec.params {
        let Some((name, value)) = variables
            .iter()
            .find(|(_, value)| has_default(param, value))
        else {
            continue;
        };
        param.default = None;
        param.required = false; // the default was enough
        // argparse writes it for `%(default)s`
        param.help = param
            .help
            .take()
            .map(|help| replace_word(&help, value, &format!("${name}")));
        if matches!(spec.dispatch, DispatchSpec::Direct { .. }) {
            spec.dispatch = DispatchSpec::Passthrough {
                reason: Some(format!(
                    "default of parameter '{}' is the value of ${name}",
                    param.name
                )),
            };
        }
    }
    for sub in spec.subcommands.values_mut() {
        remove_values(sub, variables);
    }
}

fn has_default(param: &ParamSpec, value: &str) -> bool {
    match &param.default {
        Some(Value::String(default)) => default == value,
        Some(Value::Array(items)) => items.iter().any(|item| item == value),
        _ => false,
    }
}

/// Replaces `word` where it isn't a part of a longer one.
fn replace_word(text: &str, word: &str, new: &str) -> String {
    let is_part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let mut result = String::with_capacity(text.len());
    let mut end = 0;
    for (start, _) in text.match_indices(word) {
        let after = start + word.len();
        if !is_part(text[..start].chars().next_back()) && !is_part(text[after..].chars().next()) {
            result.push_str(&text[end..start]);
            result.push_str(new);
            end = after;
        }
    }
    result + &text[end..]
}
