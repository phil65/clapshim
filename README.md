# `clapshim`

Instant native Rust [`clap`](https://docs.rs/clap) frontend, argument validator, and shell-completion
shim for **any Python CLI** (Typer, Click, Cleo, Cappa, Cyclopts, argparse), powered by
[`clinspector`](https://github.com/phil65/clinspector).

Documentation: <https://phil65.github.io/clapshim/> · Rust API: <https://docs.rs/clapshim>

## Why?

<!-- --8<-- [start:why] -->

Python CLIs often take **300–800 ms** just to print `--help`, reject a typo'd flag, or answer a
`<Tab>` shell completion — because the entrypoint eagerly imports the whole app before parsing args.

`clapshim` introspects an installed Python CLI once via `clinspector` into a tiny JSON manifest and
installs a BusyBox-style multicall symlink to a single prebuilt native Rust binary:

- **`--help`, `--version`, validation errors, and shell completions**: served natively by Rust `clap`
  in **~2–4 ms** — Python never starts.
- **Hybrid command dispatch**:
  - **Direct lazy dispatch**: eligible leaf commands (`str`/`int`/`float`/`bool`/`Path`/`Enum`) call
    `module.func(**kwargs)` directly, skipping Click/Typer/Rich entirely.
  - **Lossless pass-through**: commands with Click `Context`, group callbacks, option callbacks, or
    custom `ParamType`s automatically `execvp()` the original Python entrypoint verbatim.
- **Zero stale-help bugs in dev**: checks `mtime` of watched CLI source files (~50 µs) and falls
  back to Python automatically if you edited a command.
- **Optional standalone Rust codegen**: `clapshim compile` emits a single-binary Cargo crate with
  the manifest embedded via `include_str!`.

<!-- --8<-- [end:why] -->

## Usage

<!-- --8<-- [start:usage] -->

```bash
# Wrap any installed Python CLI in your current venv / PATH (falls back to --help parsing if opaque)
clapshim wrap mknodes
clapshim wrap my-opaque-script --from-help

# Instant native --help (~2 ms, zero Python!)
mknodes --help
mknodes build --help

# Native static or ~2 ms dynamic shell completions (bash, zsh, fish, powershell, elvish)
clapshim completions mknodes zsh --install
clapshim completions mknodes zsh --dynamic

# Inspect wrapped commands, dispatch reasons, health, and live speedup
clapshim list --verbose
clapshim doctor
clapshim bench mknodes

# Refresh manifests after upgrading or editing a CLI
clapshim refresh --all

# Restore the original Python console script cleanly
clapshim unwrap mknodes

# Emit (and optionally build) a standalone single-binary Rust shim
clapshim compile mknodes --out ./mknodes-shim --build
```

<!-- --8<-- [end:usage] -->

### Environment Variables

<!-- --8<-- [start:environment] -->

- `CLAPSHIM_AUTO_REFRESH=1`: asynchronously refresh stale manifests in the background after falling back to Python.
- `CLAPSHIM_PASSTHROUGH=1`: force pass-through to the original Python entrypoint.
- `CLAPSHIM_NO_STALE_CHECK=1`: skip watched-file `mtime` checks.
- `CLAPSHIM_DEBUG=1`: log fallback reasons to stderr.

<!-- --8<-- [end:environment] -->

## Development

```bash
mbx fmt --all --check
mbx clippy --all-targets -- -D warnings
mbx test
```
