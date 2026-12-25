//! `wrap`, `refresh` and `unwrap` must not lose working scripts and manifests.

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use clapshim::manifest::Manifest;
use tempfile::TempDir;

/// A folder with commands of a fake Python, which "exports" what its file `export` contains, or
/// fails without one. Before that, it runs `hook` once. The scripts print their content.
struct Env {
    dir: TempDir,
}

impl Env {
    fn new() -> Self {
        let env = Self {
            dir: TempDir::new().unwrap(),
        };
        std::fs::create_dir_all(env.bin()).unwrap();
        env.write_python("py");
        env.export(&manifest("object", "{}"));
        env
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn bin(&self) -> PathBuf {
        self.path().join("bin")
    }

    /// Writes a fake interpreter. `NAME.log` gets its arguments.
    fn write_python(&self, name: &str) -> PathBuf {
        let path = self.path().join(name);
        write_executable(
            &path,
            r#"#!/bin/sh
echo "$*" >> "$0.log"
[ "$1" = "-m" ] || { cat "$1"; exit; }
out=""; prev=""
for a in "$@"; do [ "$prev" = "-o" ] && out="$a"; prev="$a"; done
dir="$(dirname "$0")"
[ -e "$dir/hook" ] && { mv "$dir/hook" "$dir/hook.sh"; sh "$dir/hook.sh"; }
cat "$dir/export" > "$out" || { echo "export failed" >&2; exit 1; }
"#,
        );
        path
    }

    /// Sets the manifest that the next exports write.
    fn export(&self, manifest: &str) {
        std::fs::write(self.path().join("export"), manifest).unwrap();
    }

    /// Runs a shell script during the next export, as if something else happened at that moment.
    fn during_export(&self, script: &str) {
        std::fs::write(self.path().join("hook"), script).unwrap();
    }

    fn install(&self, name: &str, content: &str) -> PathBuf {
        let script = self.bin().join(name);
        let python = self.path().join("py");
        write_executable(&script, &format!("#!{}\n{content}\n", python.display()));
        script
    }

    fn clapshim(&self, args: &[&str]) -> Output {
        self.run(Path::new(env!("CARGO_BIN_EXE_clapshim")), args)
    }

    fn run(&self, clapshim: &Path, args: &[&str]) -> Output {
        Command::new(clapshim)
            .args(args)
            .args(["--bin-dir", self.bin().to_str().unwrap()])
            // no `uv` and `python3`, which the fallbacks would use
            .env("PATH", "/usr/bin:/bin")
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.clapshim(args);
        let text = output(&out);
        assert!(out.status.success(), "{args:?}: {text}");
        text
    }

    fn fails(&self, args: &[&str]) -> String {
        let out = self.clapshim(args);
        let text = output(&out);
        assert_eq!(out.status.code(), Some(1), "{args:?}: {text}");
        text
    }

    fn manifest_path(&self, name: &str) -> PathBuf {
        self.path().join(format!("share/clapshim/{name}.json"))
    }

    fn manifest(&self, name: &str) -> Manifest {
        Manifest::load(&self.manifest_path(name)).unwrap()
    }

    /// The last line of the script that a call of the command runs.
    fn call(&self, name: &str) -> String {
        let out = Command::new(self.bin().join(name))
            .current_dir("/")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", output(&out));
        output(&out).lines().last().unwrap_or_default().to_string()
    }
}

fn output(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn write_executable(path: &Path, content: &str) {
    let plain = path.with_extension("txt");
    std::fs::write(&plain, content).unwrap();
    std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o755)).unwrap();
    copy_executable(&plain, path);
    std::fs::remove_file(plain).unwrap();
}

/// With `cp`, so that this process never has the file open for writing: another test that starts a
/// program at that moment would pass it on ("Text file busy").
fn copy_executable(from: &Path, to: &Path) {
    let status = Command::new("cp").arg(from).arg(to).status().unwrap();
    assert!(status.success());
}

/// A manifest without entry point, so calls run the original script.
fn manifest(description: &str, dispatch: &str) -> String {
    let dispatch = match dispatch {
        "{}" => String::new(),
        other => format!(r#","dispatch":{other}"#),
    };
    format!(
        r#"{{"schema_version":1,"name":"tool","python":"python3","entrypoint":{{"module":"","attr":""}},"command":{{"name":"tool","description":"{description}"{dispatch}}}}}"#
    )
}

#[test]
fn a_relative_bin_dir_works_from_everywhere() {
    // Failed before the fix: the manifest had the relative path, so the command only worked in the
    // folder it was wrapped in.
    let env = Env::new();
    env.install("tool", "one");
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .args(["wrap", "tool", "--bin-dir", "bin"])
        .current_dir(env.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", output(&out));
    assert_eq!(env.call("tool"), "one");
    let script = env.manifest("tool").original_script.unwrap();
    assert!(Path::new(&script).is_absolute(), "{script}");
}

#[test]
fn a_failed_export_keeps_the_manifest() {
    // Failed before the fix: the exporter wrote to the manifest in use. After an export that isn't
    // valid (`"default": Infinity`), the command was unusable, and no command mentioned it.
    let env = Env::new();
    env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    let before = std::fs::read_to_string(env.manifest_path("tool")).unwrap();
    for broken in ["", "{\"default\": Infinity}"] {
        env.export(broken);
        env.fails(&["refresh", "tool"]);
        let after = std::fs::read_to_string(env.manifest_path("tool")).unwrap();
        assert_eq!(after, before);
        assert_eq!(env.call("tool"), "one");
    }
    let share = env.manifest_path("tool").parent().unwrap().to_path_buf();
    assert_eq!(std::fs::read_dir(share).unwrap().count(), 1);

    // A first `wrap` leaves nothing behind
    env.install("other", "two");
    env.fails(&["wrap", "other"]);
    assert!(!env.manifest_path("other").exists());
    assert_eq!(env.call("other"), "two");
}

#[test]
fn unreadable_manifests_are_reported() {
    // Failed before the fix: `list` and `doctor` skipped them.
    let env = Env::new();
    env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    std::fs::write(env.manifest_path("tool"), "").unwrap();
    assert!(
        env.ok(&["list"])
            .contains("tool                 -          unreadable")
    );
    let doctor = env.fails(&["doctor"]);
    assert!(doctor.contains("run `clapshim refresh tool"), "{doctor}");
    env.ok(&["refresh", "tool"]);
    env.ok(&["doctor"]);
}

#[test]
fn refresh_keeps_an_unchanged_link() {
    use std::os::unix::fs::MetadataExt;

    let env = Env::new();
    let link = env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    let inode = || std::fs::symlink_metadata(&link).unwrap().ino();
    let before = inode();
    // While this second name exists, a new link can't get the same inode number
    std::fs::hard_link(&link, link.with_extension("kept")).unwrap();
    env.ok(&["refresh", "tool"]);
    assert_eq!(inode(), before);
    // A link to another clapshim is replaced
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("/old/clapshim", &link).unwrap();
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "one");
}

const FROM_HELP: &str = r#"{"mode":"passthrough","reason":"parsed from --help"}"#;

#[test]
fn refresh_does_not_replace_the_application_with_its_help() {
    // Failed before the fix: while a source file had a syntax error, a (background) refresh made a
    // manifest from the traceback. It had no subcommands and no watched files, so it stayed.
    let env = Env::new();
    env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    env.export(&manifest("Traceback", FROM_HELP));
    let error = env.fails(&["refresh", "tool"]);
    assert!(
        error.contains("can't load the application of 'tool'"),
        "{error}"
    );
    assert_eq!(env.manifest("tool").command.description, "object");

    // On request, and from then on
    env.ok(&["refresh", "tool", "--from-help"]);
    env.export(&manifest("help", FROM_HELP));
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.manifest("tool").command.description, "help");

    // `wrap` has always made such manifests, and they can be refreshed
    env.install("other", "two");
    env.ok(&["wrap", "other"]);
    env.export(&manifest("new help", FROM_HELP));
    env.ok(&["refresh", "other"]);
    env.export(&manifest("object", "{}"));
    env.ok(&["refresh", "other"]);
    assert_eq!(env.manifest("other").command.description, "object");
}

#[test]
fn a_program_for_an_older_python_keeps_its_interpreter() {
    // Failed before the fix: the manifest had the interpreter of the temporary environment that
    // `uv` had made for the export, so the calls of the command failed.
    let env = Env::new();
    let script = env.install("tool", "one");
    let uv_dir = env.path().join("uv-bin");
    std::fs::create_dir_all(&uv_dir).unwrap();
    std::fs::remove_file(env.path().join("export")).unwrap();
    write_executable(
        &uv_dir.join("uv"),
        r#"#!/bin/sh
for a in "$@"; do out="$a"; done
[ "$1 $2 $3" = "run --no-project --python" ] || exit 1
printf '{"schema_version":1,"name":"tool","python":"/tmp/gone/python","entrypoint":{"module":"","attr":""},"command":{"name":"tool"}}' > "$out"
"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .args(["wrap", "tool", "--bin-dir", env.bin().to_str().unwrap()])
        .env("PATH", format!("{}:/usr/bin:/bin", uv_dir.display()))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", output(&out));
    assert!(script.is_symlink());
    let python = env.path().join("py");
    assert_eq!(env.manifest("tool").python, python.to_str().unwrap());
}

#[test]
fn an_interpreter_that_cannot_be_started_is_named() {
    // Failed before the fix: "i/o error: No such file or directory", without any name
    let env = Env::new();
    env.install("tool", "one");
    let error = env.fails(&["wrap", "tool", "--python", "/missing/python"]);
    assert!(error.contains("using `/missing/python`"), "{error}");
    assert!(error.contains("can't start the interpreter"), "{error}");
}

#[test]
fn refresh_remembers_the_interpreter() {
    // Failed before the fix: `refresh` looked for an interpreter again and found one in which the
    // program isn't installed.
    let env = Env::new();
    env.install("tool", "one");
    let other = env.write_python("other");
    let exports = |log: &str| {
        let log = std::fs::read_to_string(env.path().join(log)).unwrap_or_default();
        log.lines().filter(|l| l.starts_with("-m")).count()
    };
    // relative to another folder than the one of `refresh`
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .args(["wrap", "tool", "--python", "./other"])
        .args(["--bin-dir", env.bin().to_str().unwrap()])
        .current_dir(env.path())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", output(&out));
    env.ok(&["refresh", "tool"]);
    env.ok(&["refresh", "--all"]);
    assert_eq!((exports("other.log"), exports("py.log")), (3, 0));

    let third = env.write_python("third");
    env.ok(&["refresh", "tool", "--python", third.to_str().unwrap()]);
    env.ok(&["refresh", "tool"]);
    assert_eq!((exports("third.log"), exports("other.log")), (2, 3));

    // The one of the script if it's gone
    std::fs::remove_file(third).unwrap();
    env.ok(&["refresh", "tool"]);
    assert_eq!(exports("py.log"), 1);

    // An older manifest has no record, but the interpreter that worked
    let path = env.manifest_path("tool");
    let mut json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    json["python"] = serde_json::json!(other);
    json["wrap_options"]
        .as_object_mut()
        .unwrap()
        .remove("python");
    std::fs::write(&path, json.to_string()).unwrap();
    env.ok(&["refresh", "tool"]);
    assert_eq!((exports("other.log"), exports("py.log")), (4, 1));
}

#[test]
fn refresh_all_continues_after_an_error() {
    // Failed before the fix: it stopped at the first command that failed, and skipped commands
    // with an unreadable manifest without a word.
    let env = Env::new();
    for name in ["a", "b", "c"] {
        env.install(name, name);
        env.ok(&["wrap", name]);
    }
    std::fs::remove_file(env.bin().join(".a.clapshim-orig")).unwrap();
    std::fs::remove_file(env.bin().join("a")).unwrap();
    std::fs::write(env.manifest_path("b"), "").unwrap();
    env.export(&manifest("new", "{}"));
    let text = env.fails(&["refresh", "--all"]);
    assert!(text.contains("can't refresh 'a': "), "{text}");
    for name in ["b", "c"] {
        assert!(text.contains("Refreshed 'tool'"), "{text}");
        assert_eq!(env.manifest(name).command.description, "new");
    }
}

#[test]
fn an_updated_script_replaces_the_backup() {
    // Failed before the fix: pip and uv put a new script over the link. `refresh` and `unwrap`
    // deleted it and kept the old one, and `doctor` found nothing wrong.
    let env = Env::new();
    let script = env.install("tool", "one");
    let backup = env.bin().join(".tool.clapshim-orig");
    env.ok(&["wrap", "tool"]);
    let update = |content: &str| {
        std::fs::remove_file(&script).unwrap();
        env.install("tool", content);
    };

    update("two");
    let doctor = env.fails(&["doctor"]);
    assert!(doctor.contains("isn't clapshim any more"), "{doctor}");
    env.ok(&["refresh", "tool"]);
    assert!(script.is_symlink());
    assert_eq!(env.call("tool"), "two");
    env.ok(&["doctor"]);

    // `wrap` needs no `--force`, the new script isn't wrapped
    update("three");
    env.ok(&["wrap", "tool"]);
    assert_eq!(env.call("tool"), "three");
    env.fails(&["wrap", "tool"]);

    // A failed refresh keeps both
    update("four");
    env.export("");
    env.fails(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "four");
    assert!(backup.exists());

    env.ok(&["unwrap", "tool"]);
    assert_eq!(env.call("tool"), "four");
    assert!(!backup.exists() && !env.manifest_path("tool").exists());
}

#[test]
fn unwrap_restores_the_script_of_a_wrapped_command() {
    let env = Env::new();
    let script = env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    env.ok(&["wrap", "tool", "--force"]);
    env.ok(&["unwrap", "tool"]);
    assert!(!script.is_symlink());
    assert_eq!(env.call("tool"), "one");
    // also when the link is missing or broken
    for link in [None, Some("/old/venv/tool")] {
        env.ok(&["wrap", "tool"]);
        std::fs::remove_file(&script).unwrap();
        if let Some(link) = link {
            std::os::unix::fs::symlink(link, &script).unwrap();
        }
        env.ok(&["unwrap", "tool"]);
        assert_eq!(env.call("tool"), "one");
    }
}

#[test]
fn a_copy_of_clapshim_counts_as_wrapped() {
    // Windows has copies instead of links
    let env = Env::new();
    let script = env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    std::fs::remove_file(&script).unwrap();
    copy_executable(Path::new(env!("CARGO_BIN_EXE_clapshim")), &script);
    env.fails(&["wrap", "tool"]);
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "one");
    env.ok(&["unwrap", "tool"]);
    assert_eq!(env.call("tool"), "one");
}

#[test]
fn clapshim_without_an_original_is_not_wrapped_again() {
    // Failed before the fix: the link itself became the original, which started itself forever.
    let env = Env::new();
    env.install("tool", "one");
    env.ok(&["wrap", "tool"]);
    std::fs::remove_file(env.bin().join(".tool.clapshim-orig")).unwrap();
    for command in ["wrap", "refresh"] {
        let error = env.fails(&[command, "tool"]);
        assert!(error.contains("no original script"), "{error}");
    }
}

#[test]
fn an_update_of_clapshim_itself_keeps_the_scripts() {
    // `clapshim -> clapshim-1`, as some package managers do it: the commands are links to
    // `clapshim-1`. After an update, they counted as new scripts, and `unwrap` deleted the backup.
    let env = Env::new();
    let script = env.install("tool", "one");
    let update_clapshim = |version: &str| {
        let binary = env.path().join(version);
        copy_executable(Path::new(env!("CARGO_BIN_EXE_clapshim")), &binary);
        let link = env.path().join("clapshim");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(binary, &link).unwrap();
        link
    };
    let run = |clapshim: &Path, command: &str| {
        let out = env.run(clapshim, &[command, "tool"]);
        assert!(out.status.success(), "{}", output(&out));
    };
    run(&update_clapshim("clapshim-1"), "wrap");
    let clapshim = update_clapshim("clapshim-2");
    let out = env.run(&clapshim, &["doctor"]);
    assert!(out.status.success(), "{}", output(&out));
    run(&clapshim, "refresh");
    let link = std::fs::read_link(&script).unwrap();
    assert!(link.ends_with("clapshim-2"), "{}", link.display());
    assert_eq!(env.call("tool"), "one");
    run(&update_clapshim("clapshim-3"), "unwrap");
    assert!(!script.is_symlink());
    assert_eq!(env.call("tool"), "one");
}

#[test]
fn another_change_during_the_export_loses_no_script() {
    let env = Env::new();
    let script = env.install("tool", "one");
    let backup = env.bin().join(".tool.clapshim-orig");
    let clapshim = |command: &str| {
        let (exe, bin) = (env!("CARGO_BIN_EXE_clapshim"), env.bin());
        format!("'{exe}' {command} tool --bin-dir '{}'\n", bin.display())
    };
    // `install` is outside the folder until the hook moves it to its place
    let new_script = |content: &str| {
        let path = env.install("new", content);
        std::fs::rename(path, env.path().join("new")).unwrap();
        let (from, to) = (env.path().join("new"), script.display());
        format!("mv -f '{}' '{to}'\n", from.display())
    };

    // Two calls at once: the second one took the link of the first one for the script
    env.during_export(&clapshim("wrap"));
    env.ok(&["wrap", "tool"]);
    assert!(!backup.is_symlink());
    assert_eq!(env.call("tool"), "one");
    std::fs::remove_file(&script).unwrap();
    env.install("tool", "two");
    env.during_export(&clapshim("refresh"));
    env.ok(&["refresh", "tool"]);
    assert!(!backup.is_symlink());
    assert_eq!(env.call("tool"), "two");

    // An update of the package: its script was overwritten
    env.during_export(&new_script("three"));
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "three");

    // `unwrap`: the link replaced the restored script
    env.during_export(&clapshim("unwrap"));
    let error = env.fails(&["refresh", "tool"]);
    assert!(error.contains("changed by another call"), "{error}");
    assert!(!script.is_symlink() && !env.manifest_path("tool").exists());
    assert_eq!(env.call("tool"), "three");
}

#[test]
fn a_script_can_mention_the_backups_of_clapshim() {
    // Without the fix, it counted as clapshim, and `refresh` deleted the one of an update.
    let env = Env::new();
    let script = env.install("tool", "# removes .x.clapshim-orig\none");
    env.ok(&["wrap", "tool"]);
    std::fs::remove_file(&script).unwrap();
    env.install("tool", "# removes .x.clapshim-orig\ntwo");
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "two");
}

#[test]
fn only_a_script_counts_as_the_original() {
    let env = Env::new();
    let script = env.install("tool", "one");
    let backup = env.bin().join(".tool.clapshim-orig");
    env.ok(&["wrap", "tool"]);
    // An update that failed because the disk is full
    std::fs::remove_file(&script).unwrap();
    std::fs::write(&script, "").unwrap();
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "one");
    // A link to clapshim has replaced the backup
    std::fs::remove_file(&backup).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_clapshim"), &backup).unwrap();
    env.fails(&["doctor"]);
    env.fails(&["refresh", "tool"]);
    env.fails(&["unwrap", "tool"]);
    std::fs::remove_file(&script).unwrap();
    env.install("tool", "two");
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "two");
}

#[test]
fn a_command_that_is_a_link_stays_one() {
    // like the commands of `uv tool` and `pipx`
    let env = Env::new();
    let link = env.install("tool", "one");
    std::fs::rename(&link, env.path().join("tool")).unwrap();
    std::os::unix::fs::symlink("../tool", &link).unwrap();
    env.ok(&["wrap", "tool"]);
    env.ok(&["refresh", "tool"]);
    assert_eq!(env.call("tool"), "one");
    env.ok(&["unwrap", "tool"]);
    assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("../tool"));
    let names = std::fs::read_dir(env.bin()).unwrap();
    assert_eq!(names.count(), 1);
}
