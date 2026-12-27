use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::time::Instant;

use clap_complete::Shell;

use crate::env_defaults;
use crate::escape;
use crate::manifest::{Error, Manifest, Result, WrapRecord, manifest_path_for, share_dir_for};
use crate::shebang::{self, Python};

const ORIG_SUFFIX: &str = ".clapshim-orig";

pub fn backup_path_for(bin_dir: &Path, cmd_name: &str) -> PathBuf {
    bin_dir.join(format!(".{cmd_name}{ORIG_SUFFIX}"))
}

/// The path of a command in a folder. On Windows (`has_ending`) it's `demo.exe`, also if there's a
/// file `demo` next to it, which Windows doesn't start.
fn command_in(dir: &Path, cmd_name: &str, has_ending: bool) -> PathBuf {
    let exe = dir.join(format!("{cmd_name}.exe"));
    if has_ending && exe.symlink_metadata().is_ok() {
        return exe;
    }
    dir.join(cmd_name)
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn find_command_in_paths(cmd_name: &str, path_var: &std::ffi::OsStr) -> Result<PathBuf> {
    for dir in std::env::split_paths(path_var) {
        let candidate = command_in(&dir, cmd_name, cfg!(windows));
        if is_executable_file(&candidate) {
            return Ok(candidate);
        }
    }
    Err(Error::Message(format!(
        "command '{cmd_name}' not found on PATH"
    )))
}

/// Locate the executable `<cmd_name>` on `PATH` (or inside an explicit `bin_dir`).
pub fn find_command_in_path(cmd_name: &str) -> Result<PathBuf> {
    let path_var = std::env::var_os("PATH")
        .ok_or_else(|| Error::Message("PATH environment variable is not set".to_string()))?;
    find_command_in_paths(cmd_name, &path_var)
}

/// Inspect a Python console script's shebang (or `#!/bin/sh` + `'''exec'` trampoline) to find
/// the venv Python interpreter, falling back to `<bin_dir>/python` or `python3`.
pub fn detect_python_for_script(script_path: &Path) -> String {
    if let Some(python) = Python::of(script_path)
        && python.exists()
    {
        return python.path;
    }
    if let Some(path) = shebang::single_program(script_path)
        && Path::new(&path).is_file()
    {
        return path; // a Python with another name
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
            "clinspector>=2.6.0",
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
        "clinspector>=2.6.0",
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
    create_private(out_path)?;
    // `Err` has the reason
    let export = |extra_pythonpath: Option<&Path>| -> std::result::Result<(), String> {
        let output = run_synth_clap(
            python,
            cmd_name,
            app_spec,
            allow_direct,
            from_help,
            script_path,
            out_path,
            extra_pythonpath,
        )
        .map_err(|err| format!("can't start the interpreter: {err}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).into_owned())
        }
    };
    let mut result = export(None);
    if let Err(stderr) = &result {
        let missing_clinspector = stderr.contains("No module named 'clinspector")
            || stderr.contains("No module named clinspector");
        if missing_clinspector
            && let Some(extra_sp) =
                find_sibling_clinspector_site_packages().or_else(resolve_clinspector_via_uv)
        {
            result = export(Some(&extra_sp));
        }
    }
    let exported_by_host = result.is_err()
        && app_spec.is_none()
        && script_path
            .and_then(|script| run_from_help_via_host_python(cmd_name, script, out_path))
            .is_some_and(|output| output.status.success());
    if let Err(stderr) = result
        && !exported_by_host
    {
        return Err(Error::Message(format!(
            "failed to export manifest for '{cmd_name}' using `{python}`:\n{stderr}\n\
             (hint: install `clinspector>=2.6.0` or make `uv` available on PATH)"
        )));
    }
    let mut manifest = Manifest::load(out_path)?;
    env_defaults::remove(&mut manifest.command);
    if exported_by_host {
        // It has the exporter's own interpreter, which can't run the program and may be temporary
        manifest.python = python.to_string();
    }
    Ok(manifest)
}

/// An empty file that only the user can read: the export has values of the user's environment.
fn create_private(path: &Path) -> Result<()> {
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?;
    Ok(())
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

/// The path of a command and its folder. They are absolute, because the manifest records them.
fn locate_command(cmd_name: &str, bin_dir: Option<&Path>) -> Result<(PathBuf, PathBuf)> {
    let path = match bin_dir {
        Some(dir) => command_in(dir, cmd_name, cfg!(windows)),
        None => find_command_in_path(cmd_name)?,
    };
    let path = std::path::absolute(path)?;
    let dir = path
        .parent()
        .ok_or_else(|| Error::Message(format!("invalid command path: {}", path.display())))?
        .to_path_buf();
    Ok((path, dir))
}

/// What is at the path of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Another program, without a backup
    NotWrapped,
    /// clapshim or nothing (also an empty file), and the backup of the original script
    Wrapped,
    /// A script that an update of the package has put over clapshim, and an outdated backup
    Updated,
    /// clapshim, but no backup
    NoOriginal,
}

fn state_of(target_path: &Path, backup_path: &Path) -> State {
    let is_empty = |path: &Path| path.metadata().map_or(true, |file| file.len() == 0);
    match (is_shim(target_path), has_original(backup_path)) {
        (true, false) => State::NoOriginal,
        (false, false) => State::NotWrapped,
        (false, true) if !is_empty(target_path) => State::Updated,
        (_, true) => State::Wrapped,
    }
}

/// Whether the backup is there and isn't clapshim itself.
pub fn has_original(backup_path: &Path) -> bool {
    backup_path.exists() && !is_shim(backup_path)
}

/// Whether it's clapshim: a link to it, or on Windows a copy.
fn is_shim(path: &Path) -> bool {
    let has_name = |link: PathBuf| link.ends_with("clapshim") || link.ends_with("clapshim.exe");
    if std::fs::read_link(path).is_ok_and(has_name) {
        return true; // also if clapshim is gone
    }
    // Another link, a file with a version in its name or a copy. A script can mention the suffix.
    std::fs::read(path).is_ok_and(|content| {
        let marker = ORIG_SUFFIX.as_bytes();
        let is_binary = !content.starts_with(b"#!") && content.iter().take(64).any(|b| *b == 0);
        is_binary && content.windows(marker.len()).any(|part| part == marker)
    })
}

/// Only one clapshim at a time changes the files of a folder, until this is dropped. Where a folder
/// can't be locked (Windows), it's none.
fn lock(dir: &Path) -> Option<std::fs::File> {
    let dir = std::fs::File::open(dir).ok()?;
    dir.lock().ok()?;
    Some(dir)
}

/// Wrap an installed Python CLI `<cmd_name>` with a native `clapshim` symlink.
pub fn wrap_command(opts: WrapOptions<'_>) -> Result<(PathBuf, Manifest)> {
    wrap_and_check(&opts, None, |_| Ok(()))
}

/// [`wrap_command`]; nothing changes if `check` rejects the new manifest. `known_python` has worked
/// before, but isn't an option of the user.
fn wrap_and_check(
    opts: &WrapOptions<'_>,
    known_python: Option<&str>,
    check: impl FnOnce(&Manifest) -> Result<()>,
) -> Result<(PathBuf, Manifest)> {
    let (target_path, bin_dir) = locate_command(opts.cmd_name, opts.bin_dir)?;

    let backup_path = backup_path_for(&bin_dir, opts.cmd_name);
    let state = state_of(&target_path, &backup_path);
    if state == State::Wrapped && !opts.force {
        return Err(Error::Message(format!(
            "'{}' is already wrapped (use `--force` or `clapshim refresh {}`)",
            opts.cmd_name, opts.cmd_name
        )));
    }
    if state == State::NoOriginal {
        return Err(Error::Message(format!(
            "'{}' is clapshim itself, and there is no original script at {} (install its package again)",
            opts.cmd_name,
            backup_path.display()
        )));
    }

    let shim_exe = permanent_clapshim(&target_path)?;

    let source_script = if state == State::Wrapped {
        &backup_path
    } else {
        &target_path
    };
    if !source_script.exists() {
        return Err(Error::Message(format!(
            "command script not found at {}",
            source_script.display()
        )));
    }
    let python = opts
        .python
        .or(known_python)
        .map(ToString::to_string)
        .unwrap_or_else(|| detect_python_for_script(source_script));

    let manifest_path = manifest_path_for(&bin_dir, opts.cmd_name);
    // Calls of the command read the manifest at any time, and a failed export must not destroy it
    let new_manifest = TempFile::next_to(&manifest_path);
    let mut manifest = export_manifest_via_python(
        &python,
        opts.cmd_name,
        opts.app_spec,
        opts.allow_direct,
        opts.from_help,
        Some(source_script),
        &new_manifest.0,
    )?;
    check(&manifest)?;
    // The help of a script has the name it was started with
    if let Some(backup) = source_script.file_name().and_then(|name| name.to_str())
        && state == State::Wrapped
    {
        let command = serde_json::to_string(&manifest.command)?;
        manifest.command = serde_json::from_str(&command.replace(backup, opts.cmd_name))?;
    }
    // Record backup script path so `--from-help` / opaque scripts can still exec via passthrough.
    manifest.original_script = Some(backup_path.to_string_lossy().into_owned());
    manifest.python_options = Python::of(source_script)
        .map(|python| python.options)
        .unwrap_or_default();
    manifest.wrap_options = Some(WrapRecord {
        app: opts.app_spec.map(ToString::to_string),
        no_direct: !opts.allow_direct,
        from_help: opts.from_help,
        python: opts.python.map(absolute_python).transpose()?,
    });
    // A new file: other users of the command have to read it, unlike the export
    std::fs::remove_file(&new_manifest.0)?;
    std::fs::write(&new_manifest.0, serde_json::to_string_pretty(&manifest)?)?;

    // The export takes time: another call or an update of the package may have been faster
    let _lock = lock(&bin_dir);
    let new_state = state_of(&target_path, &backup_path);
    let is_unwrapped = state != State::NotWrapped && new_state == State::NotWrapped;
    if is_unwrapped || new_state == State::NoOriginal {
        return Err(Error::Message(format!(
            "'{}' was changed by another call in the meantime",
            opts.cmd_name
        )));
    }
    // Everything that can fail comes first. The script is always at one of the two paths.
    let original = match new_state {
        State::NotWrapped | State::Updated => Some(second_name(&target_path, &backup_path)?),
        State::Wrapped | State::NoOriginal => None,
    };
    let shim = new_shim(&shim_exe, &target_path)?;
    std::fs::rename(&new_manifest.0, &manifest_path)?;
    if let Some(original) = original
        && !is_shim(&original.0)
    {
        std::fs::rename(&original.0, &backup_path)?;
    }
    if let Some(shim) = shim {
        std::fs::rename(&shim.0, &target_path)?;
    }
    Ok((manifest_path, manifest))
}

/// The same script as `path` under a temporary name next to `backup_path`: a hard link, or a copy
/// if the file system has none.
fn second_name(path: &Path, backup_path: &Path) -> Result<TempFile> {
    let second = TempFile::next_to(backup_path);
    if std::fs::hard_link(path, &second.0).is_ok() {
        return Ok(second);
    }
    #[cfg(unix)]
    if let Ok(link) = std::fs::read_link(path) {
        std::os::unix::fs::symlink(link, &second.0)?;
        return Ok(second);
    }
    std::fs::copy(path, &second.0)?;
    Ok(second)
}

/// `venv/bin/python` for a call from another folder; `python3.14` is looked up on the `PATH`.
fn absolute_python(python: &str) -> Result<String> {
    if Path::new(python).components().count() == 1 {
        return Ok(python.to_string());
    }
    Ok(std::path::absolute(python)?.to_string_lossy().into_owned())
}

/// The recorded options in a manifest that another version of clapshim has written.
fn wrap_options_of_other_schema(manifest_path: &Path) -> Option<WrapRecord> {
    let text = std::fs::read_to_string(manifest_path).ok()?;
    let mut manifest: serde_json::Value = serde_json::from_str(&text).ok()?;
    serde_json::from_value(manifest.get_mut("wrap_options")?.take()).ok()
}

/// Re-export the manifest of a wrapped command with the options it was wrapped with; the
/// `no_direct` / `from_help` flags given here are added to them. A manifest made from the
/// application isn't replaced with one made from the `--help` output, unless `from_help` is set.
pub fn refresh_command(
    cmd_name: &str,
    bin_dir: Option<&Path>,
    python: Option<&str>,
    no_direct: bool,
    from_help: bool,
) -> Result<(PathBuf, Manifest)> {
    let (path, dir) = locate_command(cmd_name, bin_dir)?;
    let manifest_path = manifest_path_for(&dir, cmd_name);
    let old = Manifest::load(&manifest_path).ok();
    let recorded = match &old {
        Some(old) => old.recorded_wrap_options(),
        None => wrap_options_of_other_schema(&manifest_path).unwrap_or_default(),
    };
    let is_file = |python: &&str| Path::new(python).is_file();
    let is_name = |python: &&str| Path::new(python).components().count() == 1;
    let recorded_python = recorded
        .python
        .as_deref()
        .filter(|p| is_name(p) || is_file(p));
    // Without a record (`--python` wasn't one before): what the application was loaded with
    let from_app = old.as_ref().filter(|old| !old.is_from_help());
    let is_updated = state_of(&path, &backup_path_for(&dir, cmd_name)) == State::Updated;
    let known_python = from_app
        .filter(|_| !is_updated) // the new script names its own
        .map(|old| old.python.as_str())
        .filter(is_file);
    let options = WrapOptions {
        cmd_name,
        bin_dir: Some(&dir),
        python: python.or(recorded_python),
        app_spec: recorded.app.as_deref(),
        allow_direct: !(no_direct || recorded.no_direct),
        from_help: from_help || recorded.from_help,
        force: true,
    };
    // Without the application, there's only the `--help` output, or even just a traceback
    let has_app = from_app.is_some();
    wrap_and_check(&options, known_python, |new| {
        if has_app && new.is_from_help() && !options.from_help {
            return Err(Error::Message(format!(
                "can't load the application of '{cmd_name}', so its manifest stays as it is \
                 (`clapshim refresh {cmd_name} --from-help` reads the `--help` output instead)"
            )));
        }
        Ok(())
    })
}

/// The clapshim a command can link to: this one, or the one it already links to if this one is only
/// there for a short time.
fn permanent_clapshim(target_path: &Path) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    // On Windows the command is a copy
    if cfg!(not(unix)) || !is_in_uv_cache(&exe) {
        return Ok(exe);
    }
    match target_path.canonicalize() {
        Ok(shim) if is_shim(target_path) && !is_in_uv_cache(&shim) => Ok(shim),
        _ => Err(Error::Message(
            "the command would link to this clapshim, which is in uv's cache and can be deleted \
             at any time (`uvx`); install it with `uv tool install clapshim`"
                .to_string(),
        )),
    }
}

/// Whether a program is in an environment that `uvx` or `uv run --with` has made for one call:
/// `~/.cache/uv/archive-v0/<id>/bin/clapshim`
fn is_in_uv_cache(exe: &Path) -> bool {
    let is_bucket = |name: &str| {
        let parts = name.split_once("-v");
        parts.is_some_and(|(kind, version)| {
            ["archive", "environments", "builds"].contains(&kind) && version.parse::<u32>().is_ok()
        })
    };
    exe.components()
        .any(|part| part.as_os_str().to_str().is_some_and(is_bucket))
}

/// A new shim for `target_path`, or none if the right one is there.
fn new_shim(shim_exe: &Path, target_path: &Path) -> Result<Option<TempFile>> {
    if is_same_shim(shim_exe, target_path) {
        return Ok(None);
    }
    let new_link = TempFile::next_to(target_path);
    #[cfg(unix)]
    std::os::unix::fs::symlink(shim_exe, &new_link.0)?;
    #[cfg(not(unix))]
    std::fs::copy(shim_exe, &new_link.0)?;
    Ok(Some(new_link))
}

fn is_same_shim(shim_exe: &Path, target_path: &Path) -> bool {
    let (Ok(exe), Ok(target)) = (shim_exe.canonicalize(), target_path.canonicalize()) else {
        return false;
    };
    // Without links it's a copy. The one that is running can't be replaced.
    let is_copy =
        || std::fs::read(&target).is_ok_and(|a| std::fs::read(&exe).is_ok_and(|b| a == b));
    exe == target || cfg!(not(unix)) && is_copy()
}

/// A new version of a file, in the same folder. It's removed unless it was renamed.
struct TempFile(PathBuf);

impl TempFile {
    fn next_to(path: &Path) -> Self {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let path = path.with_file_name(format!(".{name}.{}.clapshim-tmp", std::process::id()));
        let _ = std::fs::remove_file(&path); // of a killed process with this number
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Restore the original Python CLI script and remove the `clapshim` manifest.
pub fn unwrap_command(cmd_name: &str, bin_dir: Option<&Path>) -> Result<PathBuf> {
    let (target_path, dir) = locate_command(cmd_name, bin_dir)?;
    let backup_path = backup_path_for(&dir, cmd_name);
    let _lock = lock(&dir);
    match state_of(&target_path, &backup_path) {
        State::NotWrapped | State::NoOriginal => {
            return Err(Error::Message(format!(
                "'{}' does not appear to be wrapped (missing {})",
                cmd_name,
                backup_path.display()
            )));
        }
        State::Updated => std::fs::remove_file(&backup_path)?, // the script there is newer
        State::Wrapped => std::fs::rename(&backup_path, &target_path)?,
    }
    let manifest_path = manifest_path_for(&dir, cmd_name);
    if manifest_path.exists() {
        let _ = std::fs::remove_file(&manifest_path);
    }
    Ok(target_path)
}

/// Generate shell completions directly from a wrapped command's manifest.
pub fn print_completions(manifest: &Manifest, shell: Shell) -> Result<()> {
    escape::check_name(manifest)?;
    let mut cmd = escape::command_for_shell(manifest, &shell.to_string());
    let bin_name = manifest.name.clone();
    // `generate` panics if it can't write
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut cmd, bin_name, &mut script);
    crate::print_bytes(&script);
    Ok(())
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
    escape::check_name(manifest)?; // it's also the file name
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
        let mut cmd = escape::command_for_shell(manifest, &shell.to_string());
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

fn refresh_hint(name: &str, bin_dir: &Path) -> String {
    let bin_dir = shell_quote(&bin_dir.to_string_lossy());
    format!("clapshim refresh {name} --bin-dir {bin_dir}")
}

/// Check health of every wrapped command in `bin_dir` (symlink, backup, Python interpreter, freshness).
pub fn doctor(bin_dir: &Path) -> Result<Vec<DoctorEntry>> {
    let items = wrapped_manifests(bin_dir)?;
    let mut reports = Vec::with_capacity(items.len());
    for (name, path, manifest) in items {
        let mut issues = Vec::new();
        let manifest = match manifest {
            Ok(manifest) => manifest,
            Err(err) => {
                issues.push(format!(
                    "can't read {}: {err}; run `{}`",
                    path.display(),
                    refresh_hint(&name, bin_dir)
                ));
                reports.push(DoctorEntry { name, issues });
                continue;
            }
        };
        let cmd_path = command_in(bin_dir, &manifest.name, cfg!(windows));
        if cmd_path.symlink_metadata().is_err() {
            issues.push(format!("missing shim binary at {}", cmd_path.display()));
        } else if !cmd_path.exists() {
            issues.push(format!(
                "{} links to a clapshim that isn't there any more; run `{}`",
                cmd_path.display(),
                refresh_hint(&manifest.name, bin_dir)
            ));
        }
        let backup = backup_path_for(bin_dir, &manifest.name);
        if !has_original(&backup) {
            issues.push(format!("missing original backup at {}", backup.display()));
        }
        if state_of(&cmd_path, &backup) == State::Updated {
            issues.push(format!(
                "{} isn't clapshim any more, probably after an update of its package; run `{}`",
                cmd_path.display(),
                refresh_hint(&manifest.name, bin_dir)
            ));
        }
        let py_path = Path::new(&manifest.python);
        if py_path.is_absolute() && !py_path.is_file() {
            issues.push(format!("Python interpreter missing: {}", manifest.python));
        }
        if manifest.is_stale() {
            issues.push(format!(
                "manifest is stale (watched Python file changed); run `{}`",
                refresh_hint(&manifest.name, bin_dir)
            ));
        }
        reports.push(DoctorEntry {
            name: manifest.name,
            issues,
        });
    }
    Ok(reports)
}

/// List all wrapped commands whose manifests exist under `<bin_dir>/../share/clapshim/`.
pub fn list_wrapped(bin_dir: &Path) -> Result<Vec<(PathBuf, Manifest)>> {
    let mut items: Vec<_> = wrapped_manifests(bin_dir)?
        .into_iter()
        .filter_map(|(_, path, manifest)| Some((path, manifest.ok()?)))
        .collect();
    items.sort_by(|a, b| a.1.name.cmp(&b.1.name));
    Ok(items)
}

/// The commands with a manifest under `<bin_dir>/../share/clapshim/`: name, path and content,
/// also if the file can't be read as a manifest.
pub fn wrapped_manifests(bin_dir: &Path) -> Result<Vec<(String, PathBuf, Result<Manifest>)>> {
    let share_dir = share_dir_for(bin_dir);
    let mut items = Vec::new();
    if !share_dir.is_dir() {
        return Ok(items);
    }
    for entry in std::fs::read_dir(&share_dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("json")
            && let Some(name) = path.file_stem().and_then(|n| n.to_str())
        {
            items.push((name.to_string(), path.clone(), Manifest::load(&path)));
        }
    }
    items.sort_by(|a, b| a.0.cmp(&b.0));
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
        command_in(dir, cmd_name, cfg!(windows))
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn finds_the_exe_file_of_a_command() {
        // Failed before the fix: `refresh` and `--bin-dir` used `demo`, so `demo.exe` stayed as it was
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path();
        assert_eq!(command_in(dir, "demo", true), dir.join("demo"));
        std::fs::write(dir.join("demo.exe"), "").unwrap();
        std::fs::write(dir.join("demo"), "").unwrap();
        assert_eq!(command_in(dir, "demo", true), dir.join("demo.exe"));
        assert_eq!(command_in(dir, "demo", false), dir.join("demo"));
    }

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

    #[test]
    fn detects_the_interpreter_after_env() {
        let tmp = TempDir::new().unwrap();
        let script = tmp.path().join("cli");
        for (shebang, python) in [
            ("#!/usr/bin/env python3.14", "python3.14"),
            // Failed before the fix: `-S` was the interpreter
            ("#!/usr/bin/env -S python3 -u", "python3"),
            ("#!/usr/bin/env -S A=1 /opt/pypy3 -u", "/opt/pypy3"),
            ("#!/usr/bin/env -S uv run --script", "python3"),
        ] {
            std::fs::write(&script, format!("{shebang}\n")).unwrap();
            assert_eq!(detect_python_for_script(&script), python, "{shebang}");
        }
        // The one next to the script if `env` starts another program
        std::fs::write(tmp.path().join("python"), "").unwrap();
        let sibling = tmp.path().join("python");
        assert_eq!(detect_python_for_script(&script), sibling.to_string_lossy());
    }

    #[test]
    fn find_command_in_path_skips_directories_and_non_executable_files() {
        let tmp = TempDir::new().unwrap();
        let dir_with_subdir = tmp.path().join("d1");
        let dir_with_nonexec = tmp.path().join("d2");
        let dir_with_exec = tmp.path().join("d3");
        std::fs::create_dir_all(dir_with_subdir.join("mytool")).unwrap();
        std::fs::create_dir_all(&dir_with_nonexec).unwrap();
        std::fs::create_dir_all(&dir_with_exec).unwrap();

        let nonexec = dir_with_nonexec.join("mytool");
        std::fs::write(&nonexec, "not executable").unwrap();
        let exec = dir_with_exec.join("mytool");
        std::fs::write(&exec, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&nonexec, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let path_var =
            std::env::join_paths([&dir_with_subdir, &dir_with_nonexec, &dir_with_exec]).unwrap();
        let found = find_command_in_paths("mytool", &path_var).unwrap();
        #[cfg(unix)]
        assert_eq!(found, exec);
        #[cfg(not(unix))]
        assert_eq!(found, nonexec);

        #[cfg(unix)]
        {
            let only_bad = std::env::join_paths([&dir_with_subdir, &dir_with_nonexec]).unwrap();
            assert!(find_command_in_paths("mytool", &only_bad).is_err());
        }
    }
}
