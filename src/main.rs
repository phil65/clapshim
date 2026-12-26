use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use clap_complete::Shell;

use clapshim::codegen;
use clapshim::manifest::{CommandSpec, DispatchSpec, Manifest, manifest_path_for};
use clapshim::wrap::{self, WrapOptions};

/// `println!` without a panic if the pipe is closed.
macro_rules! out {
    ($($arg:tt)*) => {
        clapshim::print_bytes(format!("{}\n", format_args!($($arg)*)).as_bytes())
    };
}

#[derive(Debug, Parser)]
#[command(
    name = "clapshim",
    version,
    styles = clapshim::builder::clap_styles(),
    about = "Instant native Rust clap frontend & shell-completion shim for any Python CLI"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Wrap an installed Python CLI with a native clapshim symlink
    Wrap {
        /// Installed command name (e.g. mknodes, poetry)
        command: String,
        /// Explicit bin directory containing the command (defaults to PATH lookup)
        #[arg(long)]
        bin_dir: Option<PathBuf>,
        /// Explicit Python interpreter to run clinspector with
        #[arg(long)]
        python: Option<String>,
        /// Explicit `module:attr` pointing to the CLI app object
        #[arg(long)]
        app: Option<String>,
        /// Disable direct lazy dispatch (always pass through to Python entrypoint)
        #[arg(long)]
        no_direct: bool,
        /// Parse `--help` output heuristically instead of introspecting the Python object
        #[arg(long)]
        from_help: bool,
        /// Overwrite an existing wrap
        #[arg(short, long)]
        force: bool,
    },
    /// Restore the original Python CLI script and remove its manifest
    Unwrap {
        /// Wrapped command name
        command: String,
        /// Explicit bin directory containing the command (defaults to PATH lookup)
        #[arg(long)]
        bin_dir: Option<PathBuf>,
    },
    /// Refresh manifest(s) after editing or upgrading a wrapped Python CLI
    Refresh {
        /// Wrapped command name (omit with `--all` to refresh every wrapped command)
        command: Option<String>,
        /// Refresh all wrapped commands in the bin directory
        #[arg(long)]
        all: bool,
        /// Explicit bin directory (defaults to PATH lookup / current executable dir)
        #[arg(long)]
        bin_dir: Option<PathBuf>,
        /// Explicit Python interpreter to run clinspector with
        #[arg(long, conflicts_with = "all")]
        python: Option<String>,
        /// Disable direct lazy dispatch
        #[arg(long)]
        no_direct: bool,
        /// Parse `--help` output heuristically instead of introspecting the Python object
        #[arg(long)]
        from_help: bool,
    },
    /// List wrapped commands and their dispatch / staleness status
    List {
        /// Explicit bin directory (defaults to current executable dir)
        #[arg(long)]
        bin_dir: Option<PathBuf>,
        /// Show per-subcommand dispatch mode and passthrough reasons
        #[arg(short, long)]
        verbose: bool,
    },
    /// Benchmark a wrapped command against its original Python script
    Bench {
        /// Wrapped command name
        command: String,
        /// Number of iterations per side (default: 5)
        #[arg(short = 'n', long, default_value_t = 5)]
        runs: usize,
        /// Explicit bin directory containing the wrapped command
        #[arg(long)]
        bin_dir: Option<PathBuf>,
        /// Arguments passed to both executables (defaults to `--help`)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Check health of wrapped commands (symlinks, backups, Python interpreter, freshness)
    Doctor {
        /// Explicit bin directory (defaults to active venv / current executable dir)
        #[arg(long)]
        bin_dir: Option<PathBuf>,
    },
    /// Print or install native shell completions for a wrapped command (or a manifest file)
    Completions {
        /// Wrapped command name or path to a manifest JSON file
        target: String,
        /// Target shell
        #[arg(value_enum)]
        shell: Shell,
        /// Emit/install dynamic `CompleteEnv` completion hook (~2 ms live completions)
        #[arg(long)]
        dynamic: bool,
        /// Write completion file to the standard user shell completions directory
        #[arg(long)]
        install: bool,
        /// Explicit bin directory for resolving wrapped command manifests
        #[arg(long)]
        bin_dir: Option<PathBuf>,
    },
    /// Run a manifest JSON directly without symlinking (great for testing)
    Run {
        /// Path to manifest JSON file
        manifest: PathBuf,
        /// Arguments forwarded to the wrapped CLI
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Generate (and optionally compile) a standalone Rust crate embedding a manifest
    Compile {
        /// Wrapped command name or path to a manifest JSON file
        target: String,
        /// Output directory for the generated Cargo project
        #[arg(short, long)]
        out: PathBuf,
        /// Also run `cargo build --release` in the generated directory
        #[arg(long)]
        build: bool,
        /// Explicit bin directory for resolving wrapped command manifests
        #[arg(long)]
        bin_dir: Option<PathBuf>,
    },
}

fn invoked_name() -> Option<String> {
    command_name(Path::new(&std::env::args_os().next()?))
}

fn command_name(path: &Path) -> Option<String> {
    let file_name = path.file_name()?.to_string_lossy();
    Some(clapshim::without_exe(&file_name).to_string())
}

fn resolve_bin_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(dir) = explicit {
        return dir.to_path_buf();
    }
    if let Ok(venv) = std::env::var("VIRTUAL_ENV") {
        let candidate = PathBuf::from(&venv).join("bin");
        if candidate.is_dir() {
            return candidate;
        }
        let scripts = PathBuf::from(&venv).join("Scripts");
        if scripts.is_dir() {
            return scripts;
        }
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn is_json(extension: &std::ffi::OsStr) -> bool {
    extension.eq_ignore_ascii_case("json")
}

fn load_target_manifest(
    target: &str,
    bin_dir: Option<&Path>,
) -> clapshim::manifest::Result<Manifest> {
    let as_path = Path::new(target);
    // `demo` is the command, also next to a file or folder `demo`; `./demo` or `demo.json` a file
    let is_path = as_path.components().count() > 1 || as_path.extension().is_some_and(is_json);
    if is_path && as_path.is_file() {
        return Manifest::load(as_path);
    }
    if let Some(dir) = bin_dir {
        let candidate = manifest_path_for(dir, target);
        if candidate.is_file() {
            return Manifest::load(&candidate);
        }
    }
    if let Ok(found) = wrap::find_command_in_path(target)
        && let Some(dir) = found.parent()
    {
        let candidate = manifest_path_for(dir, target);
        if candidate.is_file() {
            return Manifest::load(&candidate);
        }
    }
    let dir = resolve_bin_dir(bin_dir);
    Manifest::load(&manifest_path_for(&dir, target))
}

fn count_dispatch_modes(spec: &CommandSpec) -> (usize, usize) {
    let mut direct = 0;
    let mut passthrough = 0;
    if spec.subcommands.is_empty() {
        match spec.dispatch {
            DispatchSpec::Direct { .. } => direct += 1,
            DispatchSpec::Passthrough { .. } => passthrough += 1,
        }
    } else {
        for sub in spec.subcommands.values() {
            let (d, p) = count_dispatch_modes(sub);
            direct += d;
            passthrough += p;
        }
    }
    (direct, passthrough)
}

fn print_command_dispatch(spec: &CommandSpec, prefix: &str) {
    if spec.subcommands.is_empty() {
        let label = if prefix.is_empty() {
            spec.name.as_str()
        } else {
            prefix
        };
        match &spec.dispatch {
            DispatchSpec::Direct {
                module, qualname, ..
            } => {
                out!("  {label:<24} direct       -> {module}:{qualname}");
            }
            DispatchSpec::Passthrough { reason } => {
                let why = reason.as_deref().unwrap_or("unspecified");
                out!("  {label:<24} passthrough  ({why})");
            }
        }
    } else {
        for (name, sub) in &spec.subcommands {
            let next = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix} {name}")
            };
            print_command_dispatch(sub, &next);
        }
    }
}

fn main() -> ExitCode {
    // Multicall check: if invoked via a symlink whose basename isn't `clapshim`, act as that CLI!
    let marker = std::env::args_os()
        .nth(1)
        .filter(|_| std::env::var_os(clapshim::REFRESHING_VAR).is_some());
    if marker.as_deref() == Some(clapshim::DETACH_MARKER.as_ref()) {
        clapshim::start_detached_refresh(std::env::args_os().skip(2));
        return ExitCode::SUCCESS;
    }
    let is_refresh = marker.as_deref() == Some(clapshim::REFRESH_MARKER.as_ref());
    if let Some(prog) = invoked_name()
        && prog != "clapshim"
        && !is_refresh
    {
        return run_multicall(&prog);
    }

    let cli = Cli::parse_from(std::env::args_os().take(1).chain(
        // the marker isn't one of the arguments
        std::env::args_os().skip(if is_refresh { 2 } else { 1 }),
    ));
    match run_management(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("clapshim: {err}");
            ExitCode::from(1)
        }
    }
}

/// The manifest next to a command and the command's folder. The command can also be a link to the
/// wrapped one (`~/.local/bin/d -> ~/project/.venv/bin/demo`), or its folder can be a link.
fn find_wrapped_command(mut path: PathBuf) -> Option<(PathBuf, PathBuf)> {
    // as many links as Linux follows
    for _ in 0..40 {
        let dir = path.parent()?.to_path_buf();
        let name = command_name(&path)?;
        for dir in [Some(dir.clone()), dir.canonicalize().ok()]
            .into_iter()
            .flatten()
        {
            let manifest_path = manifest_path_for(&dir, &name);
            if manifest_path.is_file() {
                return Some((manifest_path, dir));
            }
        }
        path = dir.join(std::fs::read_link(&path).ok()?);
    }
    None
}

fn run_multicall(prog: &str) -> ExitCode {
    // `args_os`: `args()` panics on arguments that are not valid Unicode
    let raw_args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    // Resolve manifest relative to the symlink location (argv[0] on PATH or literal path),
    // NOT canonicalized current_exe() which points to the shared `clapshim` binary!
    let invoked_path = std::env::args_os().next().map(PathBuf::from).and_then(|p| {
        if p.parent().is_some_and(|d| !d.as_os_str().is_empty()) {
            Some(p)
        } else {
            wrap::find_command_in_path(prog).ok()
        }
    });

    let found = invoked_path.and_then(find_wrapped_command).or_else(|| {
        let dir = resolve_bin_dir(None);
        let p = manifest_path_for(&dir, prog);
        p.is_file().then_some((p, dir))
    });

    let Some((path, bin_dir)) = found else {
        eprintln!(
            "clapshim: no manifest found for '{prog}' (run `clapshim wrap {prog}` or `clapshim unwrap {prog}`)"
        );
        return ExitCode::from(1);
    };

    match Manifest::load(&path) {
        Ok(manifest) => clapshim::dispatch_os_args(&manifest, &raw_args, Some(&bin_dir)),
        Err(err) => {
            let name = path.file_stem().unwrap_or_default().to_string_lossy();
            let original = wrap::backup_path_for(&bin_dir, &name);
            if !wrap::has_original(&original) {
                eprintln!("clapshim: failed to load {}: {err}", path.display());
                return ExitCode::from(1);
            }
            eprintln!(
                "clapshim: failed to load {}: {err}; running the original script (repair it with \
                 `clapshim refresh {name}`)",
                path.display()
            );
            clapshim::exec::exec_original(&original, &name, &raw_args).unwrap_or_else(|err| {
                eprintln!("clapshim: {err}");
                ExitCode::from(1)
            })
        }
    }
}

fn run_management(cli: Cli) -> clapshim::manifest::Result<ExitCode> {
    match cli.command {
        Commands::Wrap {
            command,
            bin_dir,
            python,
            app,
            no_direct,
            from_help,
            force,
        } => {
            let (manifest_path, manifest) = wrap::wrap_command(WrapOptions {
                cmd_name: &command,
                bin_dir: bin_dir.as_deref(),
                python: python.as_deref(),
                app_spec: app.as_deref(),
                allow_direct: !no_direct,
                from_help,
                force,
            })?;
            let (direct, passthrough) = count_dispatch_modes(&manifest.command);
            out!(
                "Wrapped '{}' -> {} (commands: {} direct, {} passthrough)",
                manifest.name,
                manifest_path.display(),
                direct,
                passthrough
            );
            Ok(ExitCode::SUCCESS)
        }
        Commands::Unwrap { command, bin_dir } => {
            let restored = wrap::unwrap_command(&command, bin_dir.as_deref())?;
            out!("Restored original '{}'", restored.display());
            Ok(ExitCode::SUCCESS)
        }
        Commands::Refresh {
            command,
            all,
            bin_dir,
            python,
            no_direct,
            from_help,
        } => {
            if all {
                let dir = resolve_bin_dir(bin_dir.as_deref());
                let mut has_failed = false;
                for (name, _, _) in wrap::wrapped_manifests(&dir)? {
                    match wrap::refresh_command(&name, Some(&dir), None, no_direct, from_help) {
                        Ok((mp, updated)) => {
                            out!("Refreshed '{}' -> {}", updated.name, mp.display());
                        }
                        Err(err) => {
                            has_failed = true;
                            eprintln!("clapshim: can't refresh '{name}': {err}");
                        }
                    }
                }
                Ok(ExitCode::from(u8::from(has_failed)))
            } else if let Some(cmd) = command {
                let (mp, updated) = wrap::refresh_command(
                    &cmd,
                    bin_dir.as_deref(),
                    python.as_deref(),
                    no_direct,
                    from_help,
                )?;
                out!("Refreshed '{}' -> {}", updated.name, mp.display());
                Ok(ExitCode::SUCCESS)
            } else {
                Err(clapshim::manifest::Error::Message(
                    "specify a command name or `--all`".to_string(),
                ))
            }
        }
        Commands::List { bin_dir, verbose } => {
            let dir = resolve_bin_dir(bin_dir.as_deref());
            let items = wrap::wrapped_manifests(&dir)?;
            if items.is_empty() {
                out!("No wrapped commands found for {}", dir.display());
                return Ok(ExitCode::SUCCESS);
            }
            for (name, _, manifest) in items {
                let manifest = match manifest {
                    Ok(manifest) => manifest,
                    Err(err) => {
                        out!("{name:<20} {:<10} unreadable ({err})", "-");
                        continue;
                    }
                };
                let (direct, passthrough) = count_dispatch_modes(&manifest.command);
                let status = if manifest.is_stale() {
                    "stale"
                } else {
                    "fresh"
                };
                out!(
                    "{:<20} {:<10} {:<7} ({} direct, {} passthrough)",
                    manifest.name,
                    manifest.version.as_deref().unwrap_or("-"),
                    status,
                    direct,
                    passthrough
                );
                if verbose {
                    print_command_dispatch(&manifest.command, "");
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Bench {
            command,
            runs,
            bin_dir,
            args,
        } => {
            let bench_args = if args.is_empty() {
                vec!["--help".to_string()]
            } else {
                args
            };
            let res = wrap::bench_command(&command, bin_dir.as_deref(), runs, &bench_args)?;
            out!(
                "{} {} (median of {} runs):",
                command,
                bench_args.join(" "),
                runs.max(1)
            );
            out!("  Python   : {:7.1} ms", res.python_median_ms);
            out!("  clapshim : {:7.2} ms", res.shim_median_ms);
            out!("  Speedup  : {:7.0}x", res.speedup);
            Ok(ExitCode::SUCCESS)
        }
        Commands::Doctor { bin_dir } => {
            let dir = resolve_bin_dir(bin_dir.as_deref());
            let entries = wrap::doctor(&dir)?;
            if entries.is_empty() {
                out!("No wrapped commands found for {}", dir.display());
                return Ok(ExitCode::SUCCESS);
            }
            let mut has_issues = false;
            for entry in entries {
                if entry.issues.is_empty() {
                    out!("ok   {}", entry.name);
                } else {
                    has_issues = true;
                    out!("warn {}", entry.name);
                    for issue in entry.issues {
                        out!("       - {issue}");
                    }
                }
            }
            Ok(if has_issues {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            })
        }
        Commands::Completions {
            target,
            shell,
            dynamic,
            install,
            bin_dir,
        } => {
            let manifest = load_target_manifest(&target, bin_dir.as_deref())?;
            clapshim::escape::check_name(&manifest)?;
            if install {
                let path = wrap::install_completions(&manifest, shell, dynamic)?;
                out!(
                    "Installed {shell} completions for '{}' -> {}",
                    manifest.name,
                    path.display()
                );
            } else if dynamic {
                clapshim::print_bytes(
                    wrap::dynamic_completion_snippet(&manifest.name, shell).as_bytes(),
                );
            } else {
                wrap::print_completions(&manifest, shell)?;
            }
            Ok(ExitCode::SUCCESS)
        }
        Commands::Run { manifest, args } => {
            let m = Manifest::load(&manifest)?;
            Ok(clapshim::dispatch_manifest(&m, &args))
        }
        Commands::Compile {
            target,
            out,
            build,
            bin_dir,
        } => {
            let manifest = load_target_manifest(&target, bin_dir.as_deref())?;
            codegen::generate_standalone_project(&manifest, &out, build)?;
            out!(
                "Generated standalone crate for '{}' in {}",
                manifest.name,
                out.display()
            );
            Ok(ExitCode::SUCCESS)
        }
    }
}
