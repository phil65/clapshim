# AGENTS.md (`clapshim`)

## Overview

`clapshim` is a single native Rust multicall binary (`clap` + `clap_complete` + `serde_json`) that
gives any Python CLI (Typer, Click, Cleo, Cappa, Cyclopts, argparse) ~2–4 ms `--help`, `--version`,
flag validation, native shell completions, and hybrid direct/pass-through Python execution.

Manifests (schema v1) are exported by `clinspector.synthesis.synth_clap`.

## Layout

- `src/manifest.rs` — Schema v1 serde models (`Manifest`, `CommandSpec`, `ParamSpec`, `DispatchSpec`) and `mtime` staleness check.
- `src/builder.rs` — Dynamic `clap::Command` builder (using `clap`'s `string` feature) and resolved kwargs extractor for direct dispatch.
- `src/exec.rs` — Unix `execvp` / Windows spawn for direct lazy dispatch and lossless passthrough.
- `src/wrap.rs` — `wrap` / `unwrap` / `refresh` / `list` / `completions` management commands.
- `src/codegen.rs` — `compile` standalone Rust project emitter (`include_str!`).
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
