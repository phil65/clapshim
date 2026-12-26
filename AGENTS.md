# AGENTS.md (`clapshim`)

## Overview

`clapshim` is a single native Rust multicall binary (`clap` + `clap_complete` + `serde_json`) that
gives any Python CLI (Typer, Click, Cleo, Cappa, Cyclopts, argparse) ~2–4 ms `--help`, `--version`,
flag validation, native shell completions, and hybrid direct/pass-through Python execution.

Manifests (schema v1) are exported by `clinspector.synthesis.synth_clap`.

The docs site (`docs/`, `zensical.toml`, published by `docs.yml` to <https://phil65.github.io/clapshim/>)
includes sections of the README (`<!-- --8<-- [start:name] -->` markers): edit the text there.
Preview with `uvx zensical serve`. Links between README sections use the site's URL.

## Layout

- `src/manifest.rs` — Schema v1 serde models (`Manifest`, `CommandSpec`, `ParamSpec`, `DispatchSpec`) and `mtime` staleness check.
- `src/builder.rs` — Dynamic `clap::Command` builder (using `clap`'s `string` feature) and resolved kwargs extractor for direct dispatch.
  Checks Click-style ranges (`min` / `max` / `min_open` / `max_open` / `clamp`, Click's error text),
  case-insensitive choices (passes the declared spelling) and passes a flag's `flag_value_json`.
  Options sharing one parameter (Click feature switches) get unique clap ids and always pass through.
- `src/cleo.rs` — Adds what the manifest of a Cleo application lacks: namespaces, `list`, global options.
- `src/scan.rs` — Walks over the arguments before `clap` parses them and finds the calls the program has to
  parse itself (reason with `CLAPSHIM_DEBUG=1`). Only for things clap is known to read differently:
  unknown options, missing arguments and invalid values stay errors of clapshim.
- `src/exec.rs` — Unix `execvp` / Windows spawn for direct lazy dispatch and lossless passthrough.
  Both Python snippets drop the cwd entry `python -c` adds to `sys.path` (a console script never
  imports from the cwd). Passthrough exits like `sys.exit(main())`; direct dispatch mirrors Click's
  standalone mode (return value ignored, `Exit` / `Abort` / `ClickException` -> exit code + message).
  Parameters that weren't given get the function's own default: the manifest has the one from `wrap`.
- `src/lib.rs` — `dispatch_manifest*`; `dispatch_os_args` (multicall entry) passes arguments that are
  not valid Unicode straight to Python (`clap` can't parse them; `env::args()` would panic).
- `src/env_defaults.rs` — removes defaults from the exported manifest that are the value of a variable.
- `src/wrap.rs` — `wrap` / `unwrap` / `refresh` / `list` / `completions` management commands.
  `wrap` records its options (`--app`, `--no-direct`, `--from-help`) in the manifest's
  `wrap_options`; `refresh` (also the background auto-refresh) reuses them.
- `src/shebang.rs` — the first line of a script: its Python (also after `env` or in the `/bin/sh` form of
  `uv` / `pip`) and Python's options, which the manifest keeps in `python_options`.
- `src/codegen.rs` — `compile` standalone Rust project emitter (`include_str!`). The generated crate
  depends on the generator's own `clapshim` version and reads `args_os()` (`dispatch_os_args`).
- `src/main.rs` — `argv[0]` multicall router + management CLI.
- `tests/integration.rs` — end-to-end tests exercising `--help`, direct dispatch, passthrough, multicall symlinks, staleness fallback, completions, and codegen.

## Commands

Always build through `mbx` (`mr_boxington`):

```bash
mbx fmt --all --check
mbx clippy --all-targets -- -D warnings
mbx test
```

## Conventions

- Rust edition 2024, MSRV 1.95.
- Keep `clapshim` dependency-light and fast to compile/start (~2 MB release binary, ~2 ms startup).
- Preserve 100% compatibility: whenever a command cannot safely use direct dispatch (or watched
  source files are stale), always fall back cleanly to passthrough execution.
