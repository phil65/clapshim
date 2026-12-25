use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::time::Instant;

use clap_complete::Shell;

use crate::builder;
use crate::manifest::{Error, Manifest, Result, WrapRecord, manifest_path_for};

const ORIG_SUFFIX: &str = ".clapshim-orig";

pub fn backup_path_for(bin_dir: &Path, cmd_name: &str) -> PathBuf {
    bin_dir.join(format!(".{cmd_name}{ORIG_SUFFIX}"))
}

/// Locate the executable `<cmd_name>` on `PATH` (or inside an explicit `bin_dir`).
pub fn find_command_in_path(cmd_name: &str) -> Result<PathBuf> {
    let path_var = std::env::var_os("PATH")
        .ok_or_else(|| Error::Message("PATH environment variable is not set".to_string()))?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(cmd_name);
        if candidate.exists() {
            return Ok(candidate);
        }
        #[cfg(windows)]
        {
            let exe = dir.join(format!("{cmd_name}.exe"));
            if exe.exists() {
                return Ok(exe);
            }
        }
    }
    Err(Error::Message(format!(
        "command '{cmd_name}' not found on PATH"
    )))
}

/// Inspect a Python console script's shebang (or `#!/bin/sh` + `'''exec'` trampoline) to find
/// the venv Python interpreter, falling back to `<bin_dir>/python` or `python3`.
pub fn detect_python_for_script(script_path: &Path) -> String {
    if let Ok(raw) = std::fs::read_to_string(script_path) {
        let mut lines = raw.lines();
        if let Some(first_line) = lines.next()
            && let Some(shebang) = first_line.strip_prefix("#!")
        {
            let trimmed = shebang.trim();
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let is_sh_trampoline = parts.first().is_some_and(|p| p.ends_with("/sh"));
            if is_sh_trampoline {
                // Handle `uv` / `pip` long-path trampoline: `'''exec' "/path/to/python" "$0" "$@"`
                if let Some(second_line) = lines.next()
                    && let Some(rest) = second_line.strip_prefix("'''exec'")
                {
                    let candidate = rest.trim().trim_start_matches('"');
                    if let Some(end) = candidate.find('"') {
                        let py = &candidate[..end];
                        if Path::new(py).is_file() {
                            return py.to_string();
                        }
                    }
                }
            } else if parts.len() == 1 && Path::new(parts[0]).is_file() {
                return parts[0].to_string();
            } else if parts.len() >= 2 && parts[0].ends_with("/env") {
                return parts[1].to_string();
            }
        }
    }
    if let Some(bin_dir) = script_path.parent() {
        for name in ["python", "python3", "python.exe"] {
            let candidate = bin_dir.join(name);
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
    }
    "python3".to_string()
}

fn find_sibling_clinspector_site_packages() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let prefix = exe.parent()?.parent()?;
    let lib_dir = prefix.join("lib");
    if let Ok(entries) = std::fs::read_dir(&lib_dir) {
        for entry in entries.flatten() {
            let sp = entry.path().join("site-packages");
            if sp
                .join("clinspector")
                .join("synthesis")
                .join("synth_clap.py")
                .is_file()
            {
                return Some(sp);
            }
        }
    }
    let win_sp = prefix.join("Lib").join("site-packages");
    if win_sp
        .join("clinspector")
        .join("synthesis")
        .join("synth_clap.py")
        .is_file()
    {
        return Some(win_sp);
    }
    None
}

fn resolve_clinspector_via_uv() -> Option<PathBuf> {
    let out = ProcessCommand::new("uv")
        .args([
            "run",
            "--no-project",
            "--with",
            "clinspector>=2.3.0",
            "python",
            "-c",
            "import clinspector.synthesis.synth_clap, pathlib; print(pathlib.Path(clinspector.__file__).parent.parent)",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let path = PathBuf::from(line);
    path.is_dir().then_some(path)
}

fn prepend_pythonpath(extra: &Path) -> OsString {
    let mut paths = vec![extra.to_path_buf()];
    if let Some(existing) = std::env::var_os("PYTHONPATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap_or_else(|_| extra.as_os_str().to_os_string())
}

#[allow(clippy::too_many_arguments)]
fn run_synth_clap(
    python: &str,
    cmd_name: &str,
    app_spec: Option<&str>,
    allow_direct: bool,
    from_help: bool,
    script_path: Option<&Path>,
    out_path: &Path,
    extra_pythonpath: Option<&Path>,
) -> Result<std::process::Output> {
    let mut cmd = ProcessCommand::new(python);
    cmd.args(["-m", "clinspector.synthesis.synth_clap", cmd_name, "-o"])
        .arg(out_path);
    if let Some(app) = app_spec {
        cmd.args(["--app", app]);
    }
    if !allow_direct {
        cmd.arg("--no-direct");
    }
    if from_help {
        cmd.arg("--from-help");
    }
    if let Some(sp) = script_path {
        cmd.arg("--script-path").arg(sp);
    }
    if let Some(extra) = extra_pythonpath {
        cmd.env("PYTHONPATH", prepend_pythonpath(extra));
    }
    Ok(cmd.output()?)
}

fn run_from_help_via_host_python(
    cmd_name: &str,
    script_path: &Path,
    out_path: &Path,
) -> Option<std::process::Output> {
    // 1. Try current PYTHONPATH / python3 if it's Python >= 3.14 with clinspector
    if let Ok(out) = run_synth_clap(
        "python3",
        cmd_name,
        None,
        false,
        true,
        Some(script_path),
        out_path,
        find_sibling_clinspector_site_packages().as_deref(),
    ) && out.status.success()
    {
        return Some(out);
    }
    // 2. Fallback: run clinspector on Python >= 3.14 via `uv`
    let mut cmd = ProcessCommand::new("uv");
    cmd.args([
        "run",
        "--no-project",
        "--python",
        ">=3.14",
        "--with",
        "clinspector>=2.4.1",
        "python",
        "-m",
        "clinspector.synthesis.synth_clap",
        cmd_name,
        "--from-help",
        "--script-path",
    ])
    .arg(script_path)
    .arg("-o")
    .arg(out_path);
    cmd.output().ok()
}

/// Run `python -m clinspector.synthesis.synth_clap` to export a command's manifest JSON.
///
/// 1. Tries `<python> -m clinspector.synthesis.synth_clap` directly.
/// 2. If `clinspector` is missing in `<python>`, injects it on `PYTHONPATH` from `clapshim`'s
///    sibling `site-packages` or `uv`.
/// 3. If `<python>` still fails (e.g. target venv is Python < 3.14) and `script_path` is known,
///    falls back to running `synth_clap --from-help` on Python >= 3.14.
#[allow(clippy::too_many_arguments)]
pub fn export_manifest_via_python(
    python: &str,
    cmd_name: &str,
    app_spec: Option<&str>,
    allow_direct: bool,
    from_help: bool,
    script_path: Option<&Path>,
    out_path: &Path,
) -> Result<Manifest> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut output = run_synth_clap(
        python,
        cmd_name,
        app_spec,
        allow_direct,
        from_help,
        script_path,
        out_path,
        None,
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let missing_clinspector = stderr.contains("No module named 'clinspector")
            || stderr.contains("No module named clinspector");
        if missing_clinspector
            && let Some(extra_sp) =
                find_sibling_clinspector_site_packages().or_else(resolve_clinspector_via_uv)
        {
            output = run_synth_clap(
                python,
                cmd_name,
                app_spec,
                allow_direct,
                from_help,
                script_path,
                out_path,
                Some(&extra_sp),
            )?;
        }
    }
    if !output.status.success()
        && app_spec.is_none()
        && let Some(sp) = script_path
        && let Some(fallback_out) = run_from_help_via_host_python(cmd_name, sp, out_path)
        && fallback_out.status.success()
    {
        output = fallback_out;
    }
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Message(format!(
            "failed to export manifest for '{cmd_name}' using `{python}`:\n{stderr}\n\
             (hint: install `clinspector>=2.4.1` or make `uv` available on PATH)"
        )));
    }
    Manifest::load(out_path)
}

#[derive(Debug)]
pub struct WrapOptions<'a> {
    pub cmd_name: &'a str,
    pub bin_dir: Option<&'a Path>,
    pub python: Option<&'a str>,
    pub app_spec: Option<&'a str>,
    pub allow_direct: bool,
    pub from_help: bool,
    pub force: bool,
}

/// Wrap an installed Python CLI `<cmd_name>` with a native `clapshim` symlink.
pub fn wrap_command(opts: WrapOptions<'_>) -> Result<(PathBuf, Manifest)> {
    let target_path = if let Some(dir) = opts.bin_dir {
        dir.join(opts.cmd_name)
    } else {
        find_command_in_path(opts.cmd_name)?
    };
    let bin_dir = target_path
        .parent()
        .ok_or_else(|| Error::Message(format!("invalid command path: {}", target_path.display())))?
        .to_path_buf();

    let backup_path = backup_path_for(&bin_dir, opts.cmd_name);
    let already_wrapped = backup_path.exists();
    if already_wrapped && !opts.force {
        return Err(Error::Message(format!(
            "'{}' is already wrapped (use `--force` or `clapshim refresh {}`)",
            opts.cmd_name, opts.cmd_name
        )));
    }

    let source_script = if already_wrapped {
        &backup_path
    } else {
        &target_path
    };
    let python = opts
        .python
        .map(ToString::to_string)
        .unwrap_or_else(|| detect_python_for_script(source_script));

    let manifest_path = manifest_path_for(&bin_dir, opts.cmd_name);
    let mut manifest = export_manifest_via_python(
        &python,
        opts.cmd_name,
        opts.app_spec,
        opts.allow_direct,
        opts.from_help,
        Some(source_script),
        &manifest_path,
    )?;
    // Record backup script path so `--from-help` / opaque scripts can still exec via passthrough.
    manifest.original_script = Some(backup_path.to_string_lossy().into_owned());
    manifest.wrap_options = Some(WrapRecord {
        app: opts.app_spec.map(ToString::to_string),
        no_direct: !opts.allow_direct,
        from_help: opts.from_help,
    });
    std::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;

    if !already_wrapped {
        if !target_path.exists() {
            return Err(Error::Message(format!(
                "command script not found at {}",
                target_path.display()
            )));
        }
        std::fs::rename(&target_path, &backup_path)?;
    } else if target_path.exists() || target_path.symlink_metadata().is_ok() {
        std::fs::remove_file(&target_path)?;
    }

    let current_exe = std::env::current_exe()?;
    install_shim_link(&current_exe, &target_path)?;

    Ok((manifest_path, manifest))
}

/// Re-export the manifest of a wrapped command with the options it was wrapped with; the
/// `no_direct` / `from_help` flags given here are added to them.
pub fn refresh_command(
    cmd_name: &str,
    bin_dir: Option<&Path>,
    python: Option<&str>,
    no_direct: bool,
    from_help: bool,
) -> Result<(PathBuf, Manifest)> {
    let target_path = if let Some(dir) = bin_dir {
        dir.join(cmd_name)
    } else {
        find_command_in_path(cmd_name)?
    };
    let dir = target_path.parent().ok_or_else(|| {
        Error::Message(format!("invalid command path: {}", target_path.display()))
    })?;
    let recorded = Manifest::load(&manifest_path_for(dir, cmd_name))
        .map(|m| m.recorded_wrap_options())
        .unwrap_or_default();
    wrap_command(WrapOptions {
        cmd_name,
        bin_dir: Some(dir),
        python,
        app_spec: recorded.app.as_deref(),
        allow_direct: !(no_direct || recorded.no_direct),
        from_help: from_help || recorded.from_help,
        force: true,
    })
}

fn install_shim_link(shim_exe: &Path, target_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(shim_exe, target_path)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::copy(shim_exe, target_path)?;
    }
    Ok(())
}

/// Restore the original Python CLI script and remove the `clapshim` manifest.
pub fn unwrap_command(cmd_name: &str, bin_dir: Option<&Path>) -> Result<PathBuf> {
    let target_path = if let Some(dir) = bin_dir {
        dir.join(cmd_name)
    } else {
        find_command_in_path(cmd_name)?
    };
    let dir = target_path.parent().ok_or_else(|| {
        Error::Message(format!("invalid command path: {}", target_path.display()))
    })?;
    let backup_path = backup_path_for(dir, cmd_name);
    if !backup_path.exists() {
        return Err(Error::Message(format!(
            "'{}' does not appear to be wrapped (missing {})",
            cmd_name,
            backup_path.display()
        )));
    }
    if target_path.exists() || target_path.symlink_metadata().is_ok() {
        std::fs::remove_file(&target_path)?;
    }
    std::fs::rename(&backup_path, &target_path)?;
    let manifest_path = manifest_path_for(dir, cmd_name);
    if manifest_path.exists() {
        let _ = std::fs::remove_file(&manifest_path);
    }
    Ok(target_path)
}

/// Generate shell completions directly from a wrapped command's manifest.
pub fn print_completions(manifest: &Manifest, shell: Shell) {
    let mut cmd = builder::build_command(manifest);
    let bin_name = manifest.name.clone();
    clap_complete::generate(shell, &mut cmd, bin_name, &mut std::io::stdout());
}

/// Return a 1-line dynamic completion registration snippet (`CompleteEnv`) for `shell`.
pub fn dynamic_completion_snippet(cmd_name: &str, shell: Shell) -> String {
    match shell {
        Shell::Bash => format!("source <(COMPLETE=bash {cmd_name})\n"),
        Shell::Zsh => format!("source <(COMPLETE=zsh {cmd_name})\n"),
        Shell::Fish => format!("COMPLETE=fish {cmd_name} | source\n"),
        Shell::PowerShell => {
            format!(
                "$env:COMPLETE='powershell'; {cmd_name} | Out-String | Invoke-Expression; Remove-Item Env:COMPLETE\n"
            )
        }
        Shell::Elvish => format!("eval (E:COMPLETE=elvish {cmd_name} | slurp)\n"),
        _ => format!("source <(COMPLETE=bash {cmd_name})\n"),
    }
}

/// Install shell completion script (static or dynamic) into the standard user completion directory.
pub fn install_completions(manifest: &Manifest, shell: Shell, dynamic: bool) -> Result<PathBuf> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .ok_or_else(|| Error::Message("could not determine HOME directory".to_string()))?;

    let target = match shell {
        Shell::Bash => home
            .join(".local")
            .join("share")
            .join("bash-completion")
            .join("completions")
            .join(&manifest.name),
        Shell::Zsh => home.join(".zfunc").join(format!("_{}", manifest.name)),
        Shell::Fish => home
            .join(".config")
            .join("fish")
            .join("completions")
            .join(format!("{}.fish", manifest.name)),
        Shell::Elvish => home
            .join(".config")
            .join("elvish")
            .join("lib")
            .join(format!("{}.elv", manifest.name)),
        Shell::PowerShell => home
            .join(".config")
            .join("powershell")
            .join(format!("{}.ps1", manifest.name)),
        _ => {
            return Err(Error::Message(format!(
                "automatic install not supported for shell '{shell}'"
            )));
        }
    };

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if dynamic {
        let mut snippet = dynamic_completion_snippet(&manifest.name, shell);
        if shell == Shell::Zsh {
            // zsh only registers files with the first line, and calls the file on the first Tab
            let function = manifest.name.replace('-', "_");
            snippet = format!(
                "#compdef {}\n{snippet}_clap_dynamic_completer_{function} \"$@\"\n",
                manifest.name
            );
        }
        std::fs::write(&target, snippet)?;
    } else {
        let mut buf = Vec::new();
        let mut cmd = builder::build_command(manifest);
        let bin_name = manifest.name.clone();
        clap_complete::generate(shell, &mut cmd, bin_name, &mut buf);
        std::fs::write(&target, buf)?;
    }
    Ok(target)
}

#[derive(Debug, Clone)]
pub struct DoctorEntry {
    pub name: String,
    pub issues: Vec<String>,
}

/// Quote a path for a suggested shell command, if it needs it.
fn shell_quote(path: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/\\:._-+@".contains(c);
    if !path.is_empty()
        && path
            .chars()
            .all(|c| plain(c) && (cfg!(windows) || c != '\\'))
    {
        path.to_string()
    } else if cfg!(windows) {
        format!("\"{path}\"")
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Check health of every wrapped command in `bin_dir` (symlink, backup, Python interpreter, freshness).
pub fn doctor(bin_dir: &Path) -> Result<Vec<DoctorEntry>> {
    let items = list_wrapped(bin_dir)?;
    let mut reports = Vec::with_capacity(items.len());
    for (_, manifest) in items {
        let mut issues = Vec::new();
        let cmd_path = bin_dir.join(&manifest.name);
        if cmd_path.symlink_metadata().is_err() {
            issues.push(format!("missing shim binary at {}", cmd_path.display()));
        }
        let backup = backup_path_for(bin_dir, &manifest.name);
        if !backup.exists() {
            issues.push(format!("missing original backup at {}", backup.display()));
        }
        let py_path = Path::new(&manifest.python);
        if py_path.is_absolute() && !py_path.is_file() {
            issues.push(format!("Python interpreter missing: {}", manifest.python));
        }
        if manifest.is_stale() {
            issues.push(format!(
                "manifest is stale (watched Python file changed); run `clapshim refresh {} --bin-dir {}`",
                manifest.name,
                shell_quote(&bin_dir.to_string_lossy()),
            ));
        }
        reports.push(DoctorEntry {
            name: manifest.name,
            issues,
        });
    }
    Ok(reports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn detects_uv_tool_share_path_and_sh_trampoline() {
        let tmp = TempDir::new().unwrap();
        let fake_py_dir = tmp
            .path()
            .join("share")
            .join("uv")
            .join("tools")
            .join("demo")
            .join("bin");
        std::fs::create_dir_all(&fake_py_dir).unwrap();
        let fake_py = fake_py_dir.join("python");
        std::fs::write(&fake_py, "").unwrap();

        // Direct shebang containing `/share/` must NOT be mistaken for `/sh`
        let direct_script = tmp.path().join("direct_cli");
        std::fs::write(
            &direct_script,
            format!("#!{}\nimport sys\n", fake_py.display()),
        )
        .unwrap();
        assert_eq!(
            detect_python_for_script(&direct_script),
            fake_py.to_string_lossy()
        );

        // `#!/bin/sh` + `'''exec' "/path/to/python" "$0" "$@"` trampoline
        let tramp_script = tmp.path().join("tramp_cli");
        std::fs::write(
            &tramp_script,
            format!(
                "#!/bin/sh\n'''exec' \"{}\" \"$0\" \"$@\"\n' '''\n",
                fake_py.display()
            ),
        )
        .unwrap();
        assert_eq!(
            detect_python_for_script(&tramp_script),
            fake_py.to_string_lossy()
        );
    }
}

/// List all wrapped commands whose manifests exist under `<bin_dir>/../share/clapshim/`.
pub fn list_wrapped(bin_dir: &Path) -> Result<Vec<(PathBuf, Manifest)>> {
    let share_dir = bin_dir
        .parent()
        .unwrap_or(bin_dir)
        .join("share")
        .join("clapshim");
    let mut items = Vec::new();
    if !share_dir.is_dir() {
        return Ok(items);
    }
    for entry in std::fs::read_dir(&share_dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json")
            && let Ok(manifest) = Manifest::load(&path)
        {
            items.push((path, manifest));
        }
    }
    items.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    Ok(items)
}

#[derive(Debug, Clone)]
pub struct BenchResult {
    pub python_median_ms: f64,
    pub shim_median_ms: f64,
    pub speedup: f64,
}

fn measure_median_ms(exe: &Path, args: &[String], runs: usize) -> Result<f64> {
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t0 = Instant::now();
        let _ = ProcessCommand::new(exe)
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.total_cmp(b));
    Ok(samples[samples.len() / 2])
}

/// Benchmark the original Python script (`.clapshim-orig`) against the wrapped `clapshim` binary.
pub fn bench_command(
    cmd_name: &str,
    bin_dir: Option<&Path>,
    runs: usize,
    args: &[String],
) -> Result<BenchResult> {
    let target_path = if let Some(dir) = bin_dir {
        dir.join(cmd_name)
    } else {
        find_command_in_path(cmd_name)?
    };
    let dir = target_path.parent().ok_or_else(|| {
        Error::Message(format!("invalid command path: {}", target_path.display()))
    })?;
    let backup_path = backup_path_for(dir, cmd_name);
    if !backup_path.exists() {
        return Err(Error::Message(format!(
            "'{cmd_name}' is not wrapped in {} (run `clapshim wrap {cmd_name}` first)",
            dir.display()
        )));
    }
    let runs = runs.max(1);
    let python_median_ms = measure_median_ms(&backup_path, args, runs)?;
    let shim_median_ms = measure_median_ms(&target_path, args, runs)?;
    let speedup = if shim_median_ms > 0.0 {
        python_median_ms / shim_median_ms
    } else {
        0.0
    };
    Ok(BenchResult {
        python_median_ms,
        shim_median_ms,
        speedup,
    })
}
