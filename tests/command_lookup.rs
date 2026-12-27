//! `completions` and `compile` take the name of a command or the path of a manifest.

use std::path::Path;
use std::process::Command;

use serde_json::json;
use tempfile::TempDir;

fn write_manifest(path: &Path, option: &str) {
    let manifest = json!({
        "schema_version": 1,
        "name": "demo",
        "python": "python3",
        "entrypoint": {"module": "demo", "attr": "main"},
        "command": {"name": "demo", "params": [
            {"name": "option", "opts": [option], "is_flag": true}]},
    });
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, manifest.to_string()).unwrap();
}

#[test]
fn a_name_is_the_command_and_a_path_the_file() {
    let dir = TempDir::new().unwrap();
    write_manifest(&dir.path().join("share/clapshim/demo.json"), "--wrapped");
    let project = dir.path().join("project");
    write_manifest(&project.join("demo"), "--local-file");
    write_manifest(&project.join("other.json"), "--local-json");
    let completions = |target: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .current_dir(&project)
            .args(["completions", target, "bash", "--bin-dir"])
            .arg(dir.path().join("bin"))
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    // Failed before the fix: the file `demo` in the current folder was used
    let bash = completions("demo");
    assert!(bash.contains("--wrapped"), "{bash}");
    let absolute = project.join("demo");
    for (target, option) in [
        ("./demo", "--local-file"),
        (absolute.to_str().unwrap(), "--local-file"),
        ("other.json", "--local-json"),
    ] {
        let bash = completions(target);
        assert!(bash.contains(option), "{target}: {bash}");
    }
}

#[test]
fn explicit_bin_dir_does_not_fall_back_to_path() {
    let dir = TempDir::new().unwrap();
    let on_path = dir.path().join("on_path");
    let on_path_bin = on_path.join("bin");
    std::fs::create_dir_all(&on_path_bin).unwrap();
    write_manifest(&on_path.join("share/clapshim/demo.json"), "--from-path");
    let fake_cmd = on_path_bin.join("demo");
    std::fs::write(&fake_cmd, "#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_cmd, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let empty_bin = dir.path().join("empty/bin");
    std::fs::create_dir_all(&empty_bin).unwrap();

    // Failed before the fix: fell through to PATH and loaded `on_path`'s manifest
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .env("PATH", &on_path_bin)
        .args(["completions", "demo", "bash", "--bin-dir"])
        .arg(&empty_bin)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("manifest not found"), "{stderr}");

    let compile_out = dir.path().join("compiled");
    let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .env("PATH", &on_path_bin)
        .args(["compile", "demo", "--bin-dir"])
        .arg(&empty_bin)
        .arg("--out")
        .arg(&compile_out)
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("manifest not found"), "{stderr}");
}

#[test]
fn relative_dot_and_dotdot_bin_dir_find_share_manifests() {
    let dir = TempDir::new().unwrap();
    let bin = dir.path().join("bin");
    let sub = bin.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    write_manifest(&dir.path().join("share/clapshim/demo.json"), "--from-env");

    // From `<env>/bin` with `--bin-dir .`
    for args in [
        &["list", "--bin-dir", "."][..],
        &["completions", "demo", "bash", "--bin-dir", "."][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .current_dir(&bin)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("demo"), "{args:?}: {stdout}");
    }
    let doctor_out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
        .current_dir(&bin)
        .args(["doctor", "--bin-dir", "."])
        .output()
        .unwrap();
    let doctor_stdout = String::from_utf8(doctor_out.stdout).unwrap();
    assert!(
        doctor_stdout.contains("demo") && !doctor_stdout.contains("No wrapped commands"),
        "{doctor_stdout}"
    );

    // From `<env>/bin/sub` with `--bin-dir ..`
    for args in [
        &["list", "--bin-dir", ".."][..],
        &["completions", "demo", "bash", "--bin-dir", ".."][..],
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .current_dir(&sub)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8(out.stdout).unwrap();
        assert!(stdout.contains("demo"), "{args:?}: {stdout}");
    }
}
