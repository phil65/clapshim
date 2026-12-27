//! The parts of a Cleo command line that aren't in the manifest, or in another form.
//!
//! The exporter lists the commands of the program only, with their full names (`cache clear`).
//! Every Cleo application also has a `list` command and options that all commands accept.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::manifest::{CommandSpec, ParamSpec};

/// How the usage line of each Cleo application ends.
const USAGE: &str = " [options] [--] <command> [<arguments>]";

/// Complete the command tree if it's a Cleo application.
pub fn complete(root: &mut CommandSpec) {
    if !root.usage.ends_with(USAGE) {
        return;
    }
    // The exporter has it here, but only `list` takes one
    root.params
        .retain(|p| p.name != "namespace" || !p.opts.is_empty());
    let list = root.subcommands.entry("list".to_string());
    list.or_insert_with(|| {
        let namespace = json!({"name": "namespace", "param_type_name": "argument"});
        spec(json!({
            "name": "list",
            "description": "Lists commands.",
            "has_callback": true,
            "params": [namespace],
        }))
    });
    for (name, command) in std::mem::take(&mut root.subcommands) {
        insert(&mut root.subcommands, &name, command);
    }
    add_global_options(root);
}

/// Put `cache clear` as `clear` into a group `cache`, which can be a command itself.
fn insert(commands: &mut BTreeMap<String, CommandSpec>, name: &str, mut command: CommandSpec) {
    let Some((namespace, rest)) = name.split_once(' ') else {
        command.name = name.to_string();
        if let Some(group) = commands.remove(name) {
            command.subcommands = group.subcommands;
        }
        commands.insert(command.name.clone(), command);
        return;
    };
    let group = commands.entry(namespace.to_string()).or_insert_with(|| {
        spec(json!({"name": namespace, "hidden": true})) // until it has a visible command
    });
    if !group.has_callback {
        group.hidden &= command.hidden;
    }
    insert(&mut group.subcommands, rest, command);
}

fn add_global_options(command: &mut CommandSpec) {
    for option in global_options() {
        let is_taken = |name| {
            command
                .params
                .iter()
                .any(|p| p.opts.contains(name) || p.secondary_opts.contains(name))
        };
        if !option.opts.iter().any(is_taken) {
            command.params.push(option);
        }
    }
    for sub in command.subcommands.values_mut() {
        add_global_options(sub);
    }
}

fn global_options() -> Vec<ParamSpec> {
    let option = |opts: Value, help: &str, extra: &str| {
        let mut param = json!({
            "name": opts[0],
            "opts": opts,
            "help": help,
            "help_heading": "Global options",
            "is_flag": true,
        });
        param[extra] = json!(true);
        serde_json::from_value(param).expect("valid parameter")
    };
    vec![
        option(
            json!(["--quiet", "-q"]),
            "Do not output any message",
            "is_flag",
        ),
        option(
            json!(["--verbose", "-v"]),
            "Increase the verbosity of messages",
            "count",
        ),
        option(
            json!(["--version", "-V"]),
            "Display this application version",
            "is_eager",
        ),
        option(json!(["--ansi"]), "Force ANSI output", "is_flag"),
        option(json!(["--no-ansi"]), "Disable ANSI output", "is_flag"),
        option(
            json!(["--no-interaction", "-n"]),
            "Do not ask any interactive question",
            "is_flag",
        ),
    ]
}

fn spec(command: Value) -> CommandSpec {
    serde_json::from_value(command).expect("valid command")
}
