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
