use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;

use clap_complete::Shell;

use crate::builder;
use crate::manifest::{Error, Manifest, Result, manifest_path_for};

const ORIG_SUFFIX: &str = ".clapshim-orig";

fn backup_path_for(bin_dir: &Path, cmd_name: &str) -> PathBuf {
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

/// Inspect a Python console script's shebang to find the venv Python interpreter, falling back
/// to `<bin_dir>/python` or `python3`.
pub fn detect_python_for_script(script_path: &Path) -> String {
    if let Ok(raw) = std::fs::read_to_string(script_path)
        && let Some(first_line) = raw.lines().next()
        && let Some(shebang) = first_line.strip_prefix("#!")
    {
        let trimmed = shebang.trim();
        // Handle `#!/bin/sh` or `#!/usr/bin/env python3` vs direct `#!/path/to/.venv/bin/python`
        if !trimmed.is_empty() && !trimmed.contains("/sh") {
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            if parts.len() == 1 && Path::new(parts[0]).is_file() {
                return parts[0].to_string();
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

/// Run `python -m clinspector.synthesis.synth_clap` to export a command's manifest JSON.
pub fn export_manifest_via_python(
    python: &str,
    cmd_name: &str,
    app_spec: Option<&str>,
    allow_direct: bool,
    out_path: &Path,
) -> Result<Manifest> {
    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut cmd = ProcessCommand::new(python);
    cmd.args(["-m", "clinspector.synthesis.synth_clap", cmd_name, "-o"])
        .arg(out_path);
    if let Some(app) = app_spec {
        cmd.args(["--app", app]);
    }
    if !allow_direct {
        cmd.arg("--no-direct");
    }
    let output = cmd.output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Message(format!(
            "failed to export manifest for '{cmd_name}' using `{python}`:\n{stderr}\n\
             (hint: make sure `clinspector` is installed in that environment)"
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
    let manifest = export_manifest_via_python(
        &python,
        opts.cmd_name,
        opts.app_spec,
        opts.allow_direct,
        &manifest_path,
    )?;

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
