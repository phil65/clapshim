# Commands

| Command | |
|---|---|
| `clapshim wrap COMMAND` | wrap an installed Python CLI |
| `clapshim unwrap COMMAND` | restore the original script |
| `clapshim refresh COMMAND`, `clapshim refresh --all` | write the manifest again after an upgrade or edit |
| `clapshim list` | the wrapped commands, their version and whether they are `fresh` or `stale` |
| `clapshim doctor` | check link, backup, Python interpreter and freshness; exits with 1 if something is wrong |
| `clapshim bench COMMAND [ARGS]…` | time the wrapped command against the original (default arguments: `--help`) |
| `clapshim completions COMMAND SHELL` | print or install shell completions |
| `clapshim run MANIFEST [ARGS]…` | run a manifest file without wrapping anything |
| `clapshim compile COMMAND --out DIR` | write a Cargo project with the manifest built in |

`completions` and `compile` also take a manifest file instead of a command: a path with a folder
(`./demo`), or a name that ends in `.json`.

## Finding the command

`wrap`, `unwrap`, `bench`, `completions`, `compile` and `refresh COMMAND` look the command up on the `PATH`.
`list`, `doctor` and `refresh --all` work on one folder: the active virtual environment's, else the one
clapshim itself is in. `--bin-dir DIR` names the folder for all of them.

## `wrap`

| Option | |
|---|---|
| `--python PYTHON` | the interpreter to inspect the CLI with (default: the one in the script's first line) |
| `--app MODULE:ATTR` | the CLI object, if it isn't found |
| `--no-direct` | always run the original entry point |
| `--from-help` | read the `--help` output instead of inspecting the Python object |
| `-f`, `--force` | wrap again |

`refresh` uses the options the command was wrapped with; it takes `--python`, `--no-direct` and `--from-help`
to change or add them (`--python` not with `--all`).

## `completions`

`SHELL` is `bash`, `zsh`, `fish`, `powershell` or `elvish`.

| Option | |
|---|---|
| `--install` | write the file instead of printing it |
| `--dynamic` | a short hook that asks the command itself on each <kbd>Tab</kbd>, so it follows `refresh` |

| Shell | `--install` writes |
|---|---|
| bash | `~/.local/share/bash-completion/completions/COMMAND` |
| zsh | `~/.zfunc/_COMMAND` (the folder has to be in your `fpath`) |
| fish | `~/.config/fish/completions/COMMAND.fish` |
| powershell | `~/.config/powershell/COMMAND.ps1` |
| elvish | `~/.config/elvish/lib/COMMAND.elv` |

Commands, options and values with spaces or characters such as `$` are left out where the shell would read them as
more than a word.

## Other options

| Option | |
|---|---|
| `list -v`, `--verbose` | how each subcommand is run |
| `bench -n`, `--runs N` | runs per side (default 5) |
| `compile -o`, `--out DIR` | where to write the project (required) |
| `compile --build` | also run `cargo build --release` there |
