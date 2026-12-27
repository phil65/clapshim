pub mod builder;
mod cleo;
pub mod codegen;
mod env_defaults;
pub mod escape;
pub mod exec;
pub mod manifest;
pub mod scan;
pub mod shebang;
pub mod wrap;

use std::io::Write;
use std::path::Path;
use std::process::{Command as ProcessCommand, ExitCode, Stdio};

use clap_complete::{CompleteEnv, Shell};

use crate::manifest::{DispatchSpec, Manifest};

/// Whether the call comes from a completion script the program has generated itself: Click and Typer
/// set `_NAME_COMPLETE`, argcomplete `_ARGCOMPLETE`. NAME is the name the program is called by,
/// which is another one for a link.
fn is_program_completion(manifest: &Manifest) -> bool {
    let program = std::env::args_os().next().map(std::path::PathBuf::from);
    let called = program
        .as_deref()
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy().into_owned());
    let called = called.as_deref().map(without_exe);
    [Some(manifest.name.as_str()), called]
        .into_iter()
        .flatten()
        .map(completion_variable)
        .chain(["_ARGCOMPLETE".to_string()])
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// The name of a program without `.exe`, or `.EXE` from the `PATHEXT` of Windows.
pub fn without_exe(name: &str) -> &str {
    match name
        .len()
        .checked_sub(4)
        .and_then(|at| name.split_at_checked(at))
    {
        Some((stem, ending)) if ending.eq_ignore_ascii_case(".exe") => stem,
        _ => name,
    }
}

/// `_MY_TOOL_COMPLETE` for `my-tool`
fn completion_variable(name: &str) -> String {
    format!("_{}_COMPLETE", name.replace(['-', '.'], "_").to_uppercase())
}

fn detect_shell(explicit: Option<&str>) -> Shell {
    let raw = explicit
        .map(ToString::to_string)
        .or_else(|| {
            std::env::var("SHELL").ok().and_then(|s| {
                Path::new(&s)
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
            })
        })
        .unwrap_or_default();
    match raw.to_ascii_lowercase().as_str() {
        "bash" => Shell::Bash,
        "zsh" => Shell::Zsh,
        "fish" => Shell::Fish,
        "powershell" | "pwsh" => Shell::PowerShell,
        "elvish" => Shell::Elvish,
        _ => Shell::Bash,
    }
}

/// Writes to stdout. `print!` panics if nobody reads it any more, as in `clapshim list | head`.
pub fn print_bytes(output: &[u8]) {
    let mut stdout = std::io::stdout().lock();
    if let Err(err) = stdout.write_all(output).and_then(|()| stdout.flush())
        && err.kind() != std::io::ErrorKind::BrokenPipe
    {
        eprintln!("clapshim: {err}");
    }
}

/// First argument of a background refresh. The executable may be a copy of clapshim with the name of
/// the wrapped command (on Windows), so the name can't tell what to do.
pub const REFRESH_MARKER: &str = "--clapshim-background";

/// First argument of the process that starts the background refresh and ends at once.
pub const DETACH_MARKER: &str = "--clapshim-detach";

/// Set in a background refresh and all its child processes, which must not start another one.
pub const REFRESHING_VAR: &str = "CLAPSHIM_REFRESHING";

fn maybe_spawn_background_refresh(manifest: &Manifest, bin_dir: Option<&Path>) {
    let enabled = std::env::var("CLAPSHIM_AUTO_REFRESH")
        .map(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"))
        .unwrap_or(false);
    if !enabled || std::env::var_os(REFRESHING_VAR).is_some() {
        return;
    }
    if let Some(mut cmd) = background_refresh(manifest, bin_dir) {
        // The program replaces this process and must not get a child it hasn't started: `os.wait()`
        // would return it. So another process starts the refresh.
        let _ = cmd.status();
    }
}

/// Starts the background refresh with the arguments after [`DETACH_MARKER`].
pub fn start_detached_refresh(args: impl Iterator<Item = std::ffi::OsString>) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = ProcessCommand::new(exe)
            .arg(REFRESH_MARKER)
            .args(args)
            .spawn();
    }
}

/// The command for a background refresh, `None` for a manifest that isn't installed in a `bin_dir`:
/// a program made with `clapshim compile` has it built in and would only call itself.
fn background_refresh(manifest: &Manifest, bin_dir: Option<&Path>) -> Option<ProcessCommand> {
    let bin_dir = bin_dir?;
    let exe = std::env::current_exe().and_then(|exe| exe.canonicalize());
    let mut cmd = ProcessCommand::new(exe.ok()?);
    cmd.args([DETACH_MARKER, "refresh", &manifest.name, "--bin-dir"])
        .arg(bin_dir)
        .env(REFRESHING_VAR, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Some(cmd)
}

/// Parse `raw_args` with `clap` according to `manifest`, handle dynamic completions / `--help` /
/// `--version` / errors natively in Rust, and dispatch valid commands to Python.
pub fn dispatch_manifest(manifest: &Manifest, raw_args: &[String]) -> ExitCode {
    dispatch_manifest_with_dir(manifest, raw_args, None)
}

/// Same as [`dispatch_manifest_with_dir`] for raw OS arguments (`std::env::args_os()`).
///
/// Arguments that are not valid Unicode (e.g. a Latin-1 file name on Unix) can't be parsed by
/// the `clap` frontend, so they go to the Python entrypoint unchanged, like the original
/// console script would receive them.
pub fn dispatch_os_args(
    manifest: &Manifest,
    raw_args: &[std::ffi::OsString],
    bin_dir: Option<&Path>,
) -> ExitCode {
    let utf8: Option<Vec<String>> = raw_args
        .iter()
        .map(|arg| arg.to_str().map(ToString::to_string))
        .collect();
    if let Some(args) = utf8 {
        return dispatch_manifest_with_dir(manifest, &args, bin_dir);
    }
    match exec::exec_passthrough(manifest, raw_args) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("clapshim: {err}");
            ExitCode::from(1)
        }
    }
}

/// Same as [`dispatch_manifest`], also passing the originating `bin_dir` for optional
/// background auto-refresh when `CLAPSHIM_AUTO_REFRESH=1`.
pub fn dispatch_manifest_with_dir(
    manifest: &Manifest,
    raw_args: &[String],
    bin_dir: Option<&Path>,
) -> ExitCode {
    // 0. The completion scripts of Click, Typer and argcomplete expect answers of the program
    if is_program_completion(manifest) {
        return match exec::exec_passthrough(manifest, raw_args) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("clapshim: {err}");
                ExitCode::from(1)
            }
        };
    }

    // 1. Dynamic Rust completions (`COMPLETE=<shell> <cmd>`) — ~2 ms, zero Python!
    if let Some(shell) = std::env::var_os("COMPLETE")
        && let Some(shell_name) = Path::new(&shell).file_stem().and_then(|s| s.to_str())
        && clap_complete::env::Shells::builtins()
            .completer(shell_name)
            .is_some()
    {
        if let Err(err) = escape::check_name(manifest) {
            eprintln!("clapshim: {err}");
            return ExitCode::from(1);
        }
        // fish, zsh and elvish escape a word when they insert it
        let has_escapes = ["fish", "zsh", "elvish"].contains(&shell_name);
        let command = || match has_escapes {
            true => builder::build_command(manifest),
            false => escape::command_for_shell(manifest, "bash"),
        };
        let mut os_args: Vec<std::ffi::OsString> = Vec::with_capacity(raw_args.len() + 1);
        os_args.push(manifest.name.clone().into());
        os_args.extend(raw_args.iter().map(Into::into));
        let handled = CompleteEnv::with_factory(command)
            .try_complete(os_args, std::env::current_dir().ok().as_deref());
        match handled {
            Ok(true) => return ExitCode::SUCCESS,
            Ok(false) => {}
            Err(err) => {
                eprintln!("clapshim: completion error: {err}");
                return ExitCode::from(1);
            }
        }
    }

    // 2. Intercept Typer's `--show-completion [shell]` with fast native completions
    if raw_args.first().map(String::as_str) == Some("--show-completion") && raw_args.len() <= 2 {
        let shell = detect_shell(raw_args.get(1).map(String::as_str));
        return match wrap::print_completions(manifest, shell) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("clapshim: {err}");
                ExitCode::from(1)
            }
        };
    }

    // 3. Staleness check on watched Python source files (~50 us)
    let skip_stale_check = std::env::var_os("CLAPSHIM_NO_STALE_CHECK").is_some();
    if !skip_stale_check && manifest.is_stale() {
        if std::env::var_os("CLAPSHIM_DEBUG").is_some() {
            eprintln!(
                "clapshim: manifest for '{}' is stale; passing through to Python",
                manifest.name
            );
        }
        maybe_spawn_background_refresh(manifest, bin_dir);
        return match exec::exec_passthrough(manifest, raw_args) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("clapshim: {err}");
                ExitCode::from(1)
            }
        };
    }

    // 4. Calls that only the program itself can parse
    if let Some(reason) = scan::passthrough_reason(&manifest.command, raw_args) {
        if std::env::var_os("CLAPSHIM_DEBUG").is_some() {
            eprintln!("clapshim: {reason}; passing through to Python");
        }
        return match exec::exec_passthrough(manifest, raw_args) {
            Ok(code) => code,
            Err(err) => {
                eprintln!("clapshim: {err}");
                ExitCode::from(1)
            }
        };
    }

    let cmd = builder::build_command(manifest);
    let argv: Vec<String> = std::iter::once(manifest.name.clone())
        .chain(raw_args.iter().cloned())
        .collect();

    let matches = match cmd.try_get_matches_from(&argv) {
        Ok(m) => m,
        Err(err) => {
            let _ = err.print();
            let code = err.exit_code().clamp(0, 255) as u8;
            return ExitCode::from(code);
        }
    };

    let force_passthrough = std::env::var_os("CLAPSHIM_PASSTHROUGH").is_some();
    let (leaf_spec, leaf_matches) = builder::resolve_matched(&manifest.command, &matches);
    // Variables are for the program to read; its environment has them anyway
    let force_passthrough = force_passthrough || builder::has_env_values(leaf_spec, leaf_matches);

    // Options sharing one parameter (Click feature switches) only pass through; older
    // clinspector versions marked such commands direct.
    let force_passthrough = force_passthrough || builder::has_shared_params(leaf_spec);
    let result = match (&leaf_spec.dispatch, force_passthrough) {
        (
            DispatchSpec::Direct {
                module,
                qualname,
                coercions,
            },
            false,
        ) => {
            let kwargs = builder::extract_kwargs(leaf_spec, leaf_matches);
            let mut coercions = coercions.clone();
            for (name, is_checked) in builder::params_not_given(leaf_spec, leaf_matches) {
                let tag = coercions.entry(name).or_insert_with(|| "raw".to_string());
                tag.insert_str(0, if is_checked { "checked:" } else { "default:" });
            }
            exec::exec_direct(manifest, raw_args, module, qualname, &kwargs, &coercions)
        }
        _ => exec::exec_passthrough(manifest, raw_args),
    };

    match result {
        Ok(code) => code,
        Err(err) => {
            eprintln!("clapshim: {err}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ending_of_a_windows_program_is_not_part_of_the_name() {
        // Failed before the fix: Python's `shutil.which("demo")` returns `demo.EXE` on Windows
        for name in ["demo", "demo.exe", "demo.EXE"] {
            assert_eq!(without_exe(name), "demo");
        }
        assert_eq!(without_exe("äöü"), "äöü");
        assert_eq!(without_exe("exe"), "exe");
    }

    #[test]
    fn only_installed_manifests_are_refreshed() {
        let manifest: Manifest = serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "name": "demo",
            "python": "python3",
            "entrypoint": {"module": "demo", "attr": "main"},
            "command": {"name": "demo"},
        }))
        .unwrap();
        // Failed before the fix: a compiled program started itself with `refresh demo`
        assert!(background_refresh(&manifest, None).is_none());
        let cmd = background_refresh(&manifest, Some(Path::new("bin"))).unwrap();
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, [DETACH_MARKER, "refresh", "demo", "--bin-dir", "bin"]);
    }
}
