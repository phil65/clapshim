pub mod builder;
pub mod codegen;
pub mod exec;
pub mod manifest;
pub mod wrap;

use std::process::ExitCode;

use crate::manifest::{DispatchSpec, Manifest};

/// Parse `raw_args` with `clap` according to `manifest`, handle `--help` / `--version` / errors
/// natively in Rust, and dispatch valid commands to Python (direct or passthrough).
pub fn dispatch_manifest(manifest: &Manifest, raw_args: &[String]) -> ExitCode {
    let skip_stale_check = std::env::var_os("CLAPSHIM_NO_STALE_CHECK").is_some();
    if !skip_stale_check && manifest.is_stale() {
        if std::env::var_os("CLAPSHIM_DEBUG").is_some() {
            eprintln!(
                "clapshim: manifest for '{}' is stale; passing through to Python",
                manifest.name
            );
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
            exec::exec_direct(manifest, module, qualname, &kwargs, coercions)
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
