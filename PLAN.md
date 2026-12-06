# `clapshim` — Roadmap & Implementation Plan

Phased improvements for `clapshim` (and its companion exporter `clinspector.synthesis.synth_clap`).
Every phase ends green on `mbx fmt --all --check`, `mbx clippy --all-targets -- -D warnings`, and
`mbx test` (plus `ruff`, `ty`, and `pytest` in `clinspector`).

---

## Phase 0: Core Multicall Shim & Manifest Contract (Done)

- [x] Schema v1 JSON manifest exporter (`clinspector.synthesis.synth_clap`) with per-command
      direct-dispatch eligibility analysis, `Path`/`Enum` coercions, and watched-file `mtime`s.
- [x] Dynamic `clap` v4 builder supporting short/long aliases, negated `--no-*` flag pairs,
      count flags, choices, `ValueHint` paths, envvars, and short/long descriptions.
- [x] Unix `execvp` / Windows spawn for both direct lazy dispatch and lossless passthrough.
- [x] BusyBox `argv[0]` multicall router + `wrap`, `unwrap`, `refresh`, `list`, `completions`,
      `run`, and `compile` commands.
- [x] Unit & integration tests + live `mknodes` benchmark (~466× faster `--help`).

---

## Phase 1: Low-Hanging UX, Zero-Setup Wrapping & Diagnostics

- [x] **Zero-setup `wrap` (target venv doesn't need `clinspector`)**:
      If target Python lacks `clinspector.synthesis.synth_clap`, automatically retry using
      `uv run --with clinspector --python <target-python>` (or `clapshim`'s sibling `site-packages`
      via `PYTHONPATH`), so `clapshim wrap` works out-of-the-box on any venv or `uv tool`.
- [x] **Rich styled `clap` help + `help_heading` + `[deprecated]` badges**:
      - Apply `clap::builder::styling::Styles` (colored headers, flags, placeholders).
      - Carry Typer/Click `rich_help_panel` (`help_heading`) from `synth_clap.py` into
        `ParamSpec.help_heading` -> `clap::Arg::help_heading(...)`.
      - Mark `deprecated: true` commands with `[deprecated]` in help output.
- [x] **Actionable diagnostics & built-in benchmark**:
      - Record `reason` on passthrough `DispatchSpec` entries in `synth_clap.py` (e.g.
        `"option callback"`, `"ancestor callback"`, `"extra parameter 'ctx'"`, `"unsupported type"`).
      - Add `clapshim list --verbose` showing per-subcommand dispatch mode and passthrough reason.
      - Add `clapshim bench <command> [--runs N]` comparing original `.clapshim-orig` vs wrapped
        `<command>` median wall-clock time on `--help`.

---

## Phase 2: Opaque CLI Fallback & Dynamic Native Completions

- [ ] **`--from-help` fallback via `clinspector.parse_help_text`**:
      When entrypoint discovery cannot find a Click/Typer/Cleo/Cappa/Cyclopts/argparse object
      (e.g. `ArgumentParser` built inside `main()`, `fire`, or custom scripts), recursively run
      `<cmd> --help` and parse it via `clinspector.parse_help_text` into a passthrough manifest.
- [ ] **Dynamic Rust shell completions (`clap_complete::CompleteEnv`)**:
      Support dynamic 2 ms completions (`COMPLETE=<shell> <cmd>`) for subcommands, flags, choices,
      and filesystem paths, plus `clapshim completions --install <cmd>` and intercepting Typer's
      `--show-completion` / `--install-completion`.

---

## Phase 3: Hygiene, Self-Healing & Distribution

- [ ] **`clapshim doctor`**: verify symlink integrity, Python interpreter availability, manifest
      freshness, and broken wraps across venvs / `~/.local/bin` (`uv tool`).
- [ ] **Opt-in background auto-refresh (`CLAPSHIM_AUTO_REFRESH=1`)**: when a watched source file's
      `mtime` changes, pass through immediately and refresh the manifest asynchronously.
- [ ] **Release automation**:
      - `.github/workflows/release_python.yml` (`maturin` `bindings = "bin"` wheels for Linux
        x86_64/aarch64, macOS x86_64/aarch64, Windows x64 -> PyPI Trusted Publishing).
      - `.github/workflows/release_cli.yml` (standalone archives + `SHA256SUMS.txt` on GitHub
        Releases) and crates.io publish.
