//! Names and values of a manifest that end up in shell scripts, file names and `Cargo.toml`.
//!
//! `clap_complete` writes most of them without quotes or escapes. A choice such as `$(...)` can be
//! the name of a file or a theme, and it would be a command in the completion script.

use clap::Command;

use crate::builder;
use crate::manifest::{CommandSpec, Error, Manifest, ParamSpec, Result};

/// Refuses a command name that shells, paths or TOML files read as more than a name.
pub fn check_name(manifest: &Manifest) -> Result<()> {
    let name = manifest.name.as_str();
    let is_plain = |c: char| c.is_alphanumeric() || "-_.+@".contains(c);
    if name.is_empty() || name.starts_with(['.', '-']) || !name.chars().all(is_plain) {
        return Err(Error::Message(format!(
            "the command name {name:?} has characters that aren't possible here"
        )));
    }
    Ok(())
}

/// The command for a completion script, or for a shell that inserts words as they are: without the
/// options, subcommands and values that have special characters.
pub fn command_for_shell(manifest: &Manifest, shell: &str) -> Command {
    // zsh gets the values with escapes, and elvish doesn't get them
    let has_escapes = matches!(shell, "zsh" | "elvish");
    let mut manifest = manifest.clone();
    manifest.command.name.clone_from(&manifest.name);
    keep_plain(&mut manifest.command, has_escapes);
    builder::build_command(&manifest)
}

fn is_plain(word: &str) -> bool {
    let is_plain = |c: char| c.is_alphanumeric() || "-_.:/+@%,=".contains(c);
    !word.is_empty() && word.chars().all(is_plain)
}

/// zsh shows the name of a value and doesn't insert it, so it can have spaces and brackets.
fn is_label(text: &str) -> bool {
    let is_special = |c: char| c.is_control() || "'\"`$\\".contains(c);
    !text.is_empty() && !text.contains(is_special)
}

fn keep_plain(spec: &mut CommandSpec, keep_choices: bool) {
    spec.params.retain_mut(|param| {
        let is_positional = param.param_type_name == "argument" || param.opts.is_empty();
        param.opts.retain(|word| is_plain(word));
        param.secondary_opts.retain(|word| is_plain(word));
        if !keep_choices {
            keep_plain_choices(param);
        }
        if !param.metavar.as_deref().is_some_and(is_label) {
            param.metavar = None;
        }
        is_label(&param.name) && (is_positional || !param.opts.is_empty())
    });
    spec.subcommands
        .retain(|name, sub| is_plain(name) && is_plain(&sub.name));
    for sub in spec.subcommands.values_mut() {
        keep_plain(sub, keep_choices);
    }
}

fn keep_plain_choices(param: &mut ParamSpec) {
    if let Some(choices) = &mut param.choices {
        choices.retain(|word| is_plain(word));
        if choices.is_empty() {
            param.choices = None;
        }
    }
}
