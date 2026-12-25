use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::{Value, json};
use tempfile::TempDir;

use clapshim::manifest::{
    CommandSpec, DispatchSpec, Entrypoint, Manifest, Nargs, ParamSpec, WatchedFile,
};

fn clapshim_bin() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_clapshim"))
}

fn write_demo_python_module(dir: &Path) -> std::path::PathBuf {
    let mod_path = dir.join("demo_cli_mod.py");
    std::fs::write(
        &mod_path,
        r#"import enum
import json
import pathlib
import sys


class Color(enum.StrEnum):
    RED = "red"
    BLUE = "blue"


def direct_cmd(
    target: pathlib.Path,
    color: Color = Color.RED,
    strict: bool = True,
    verbose: int = 0,
) -> None:
    print(json.dumps({
        "mode": "direct",
        "target_type": type(target).__name__,
        "target": str(target),
        "color_type": type(color).__name__,
        "color": str(color),
        "strict": strict,
        "verbose": verbose,
    }))


def passthrough_main() -> None:
    print(json.dumps({"mode": "passthrough", "argv": sys.argv}))
"#,
    )
    .expect("write demo_cli_mod.py");
    mod_path
}

fn build_test_manifest(py_dir: &Path, mod_path: &Path) -> Manifest {
    let mtime_ns = std::fs::metadata(mod_path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();

    let mut subcommands = BTreeMap::new();
    subcommands.insert(
        "build".to_string(),
        CommandSpec {
            name: "build".to_string(),
            description: "Build target directly".to_string(),
            usage: String::new(),
            epilog: None,
            deprecated: false,
            hidden: false,
            has_callback: true,
            dispatch: DispatchSpec::Direct {
                module: "demo_cli_mod".to_string(),
                qualname: "direct_cmd".to_string(),
                coercions: BTreeMap::from([
                    ("target".to_string(), "path".to_string()),
                    ("color".to_string(), "enum:demo_cli_mod:Color".to_string()),
                ]),
            },
            params: vec![
                ParamSpec {
                    name: "target".to_string(),
                    param_type_name: "argument".to_string(),
                    opts: vec![],
                    secondary_opts: vec![],
                    help: Some("Target path".to_string()),
                    help_heading: None,
                    default: None,
                    envvar: None,
                    value_type: Some("path".to_string()),
                    required: true,
                    is_flag: false,
                    flag_value: false,
                    count: false,
                    multiple: false,
                    nargs: Some(Nargs::Int(1)),
                    hidden: false,
                    metavar: None,
                    choices: None,
                    case_sensitive: true,
                    flag_value_json: None,
                    min: None,
                    max: None,
                    min_open: false,
                    max_open: false,
                    clamp: false,
                    is_eager: false,
                    expose_value: true,
                    allow_positional: false,
                },
                ParamSpec {
                    name: "color".to_string(),
                    param_type_name: "option".to_string(),
                    opts: vec!["--color".to_string()],
                    secondary_opts: vec![],
                    help: Some("Color choice".to_string()),
                    help_heading: Some("Appearance".to_string()),
                    default: Some(json!("red")),
                    envvar: None,
                    value_type: Some("choice".to_string()),
                    required: false,
                    is_flag: false,
                    flag_value: false,
                    count: false,
                    multiple: false,
                    nargs: Some(Nargs::Int(1)),
                    hidden: false,
                    metavar: None,
                    choices: Some(vec!["red".to_string(), "blue".to_string()]),
                    case_sensitive: true,
                    flag_value_json: None,
                    min: None,
                    max: None,
                    min_open: false,
                    max_open: false,
                    clamp: false,
                    is_eager: false,
                    expose_value: true,
                    allow_positional: false,
                },
                ParamSpec {
                    name: "strict".to_string(),
                    param_type_name: "option".to_string(),
                    opts: vec!["--strict".to_string()],
                    secondary_opts: vec!["--no-strict".to_string()],
                    help: Some("Strict mode".to_string()),
                    help_heading: None,
                    default: Some(json!(true)),
                    envvar: None,
                    value_type: Some("bool".to_string()),
                    required: false,
                    is_flag: true,
                    flag_value: true,
                    count: false,
                    multiple: false,
                    nargs: None,
                    hidden: false,
                    metavar: None,
                    choices: None,
                    case_sensitive: true,
                    flag_value_json: None,
                    min: None,
                    max: None,
                    min_open: false,
                    max_open: false,
                    clamp: false,
                    is_eager: false,
                    expose_value: true,
                    allow_positional: false,
                },
                ParamSpec {
                    name: "verbose".to_string(),
                    param_type_name: "option".to_string(),
                    opts: vec!["-v".to_string()],
                    secondary_opts: vec![],
                    help: Some("Verbosity".to_string()),
                    help_heading: None,
                    default: Some(json!(0)),
                    envvar: None,
                    value_type: Some("int".to_string()),
                    required: false,
                    is_flag: true,
                    flag_value: true,
                    count: true,
                    multiple: false,
                    nargs: None,
                    hidden: false,
                    metavar: None,
                    choices: None,
                    case_sensitive: true,
                    flag_value_json: None,
                    min: None,
                    max: None,
                    min_open: false,
                    max_open: false,
                    clamp: false,
                    is_eager: false,
                    expose_value: true,
                    allow_positional: false,
                },
            ],
            subcommands: BTreeMap::new(),
            ignore_unknown_options: false,
            allow_extra_args: false,
        },
    );
    subcommands.insert(
        "legacy".to_string(),
        CommandSpec {
            name: "legacy".to_string(),
            description: "Passthrough command".to_string(),
            usage: String::new(),
            epilog: None,
            deprecated: true,
            hidden: false,
            has_callback: true,
            dispatch: DispatchSpec::Passthrough {
                reason: Some("option has parameter callback".to_string()),
            },
            params: vec![ParamSpec {
                name: "flag".to_string(),
                param_type_name: "option".to_string(),
                opts: vec!["--flag".to_string()],
                secondary_opts: vec![],
                help: Some("Some flag".to_string()),
                help_heading: None,
                default: Some(json!(false)),
                envvar: None,
                value_type: Some("bool".to_string()),
                required: false,
                is_flag: true,
                flag_value: true,
                count: false,
                multiple: false,
                nargs: None,
                hidden: false,
                metavar: None,
                choices: None,
                case_sensitive: true,
                flag_value_json: None,
                min: None,
                max: None,
                min_open: false,
                max_open: false,
                clamp: false,
                is_eager: false,
                expose_value: true,
                allow_positional: false,
            }],
            subcommands: BTreeMap::new(),
            ignore_unknown_options: false,
            allow_extra_args: false,
        },
    );

    let _ = py_dir;
    Manifest {
        schema_version: 1,
        name: "mytool".to_string(),
        version: Some("2.3.4".to_string()),
        python: "python3".to_string(),
        python_options: Vec::new(),
        original_script: None,
        wrap_options: None,
        entrypoint: Entrypoint {
            module: "demo_cli_mod".to_string(),
            attr: "passthrough_main".to_string(),
        },
        watched_files: vec![WatchedFile {
            path: mod_path.to_string_lossy().into_owned(),
            mtime_ns,
        }],
        command: CommandSpec {
            name: "mytool".to_string(),
            description: "Test tool powered by clapshim".to_string(),
            usage: String::new(),
            epilog: None,
            deprecated: false,
            hidden: false,
            has_callback: false,
            dispatch: DispatchSpec::Passthrough { reason: None },
            params: vec![],
            subcommands,
            ignore_unknown_options: false,
            allow_extra_args: false,
        },
    }
}

#[test]
fn help_version_direct_passthrough_and_completions() {
    let tmp = TempDir::new().unwrap();
    let mod_path = write_demo_python_module(tmp.path());
    let manifest = build_test_manifest(tmp.path(), &mod_path);
    let manifest_path = tmp.path().join("mytool.json");
    std::fs::write(
        &manifest_path,
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();

    // 1. --help works natively without Python
    let help_out = Command::new(clapshim_bin())
        .args(["run", manifest_path.to_str().unwrap(), "--", "--help"])
        .output()
        .unwrap();
    assert!(help_out.status.success());
    let help_str = String::from_utf8_lossy(&help_out.stdout);
    assert!(help_str.contains("Test tool powered by clapshim"));
    assert!(help_str.contains("build"));
    assert!(help_str.contains("[deprecated] Passthrough command"));

    // 1b. Subcommand help renders grouped help_heading panels
    let sub_help = Command::new(clapshim_bin())
        .args(["run", manifest_path.to_str().unwrap(), "build", "--help"])
        .output()
        .unwrap();
    assert!(sub_help.status.success());
    assert!(String::from_utf8_lossy(&sub_help.stdout).contains("Appearance:"));

    // 2. --version works natively
    let ver_out = Command::new(clapshim_bin())
        .args(["run", manifest_path.to_str().unwrap(), "--", "--version"])
        .output()
        .unwrap();
    assert!(ver_out.status.success());
    assert!(String::from_utf8_lossy(&ver_out.stdout).contains("2.3.4"));

    // 3. Invalid choice rejected natively by clap (exit code 2)
    let bad_out = Command::new(clapshim_bin())
        .args([
            "run",
            manifest_path.to_str().unwrap(),
            "build",
            "out",
            "--color",
            "green",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad_out.stderr).contains("possible values: red, blue"));

    // 4. Direct dispatch coerces Path + StrEnum + negated --no-strict + count -vv
    let direct_out = Command::new(clapshim_bin())
        .env("PYTHONPATH", tmp.path())
        .args([
            "run",
            manifest_path.to_str().unwrap(),
            "build",
            "/tmp/out",
            "--color",
            "blue",
            "--no-strict",
            "-vv",
        ])
        .output()
        .unwrap();
    assert!(
        direct_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&direct_out.stderr)
    );
    let parsed: Value = serde_json::from_slice(&direct_out.stdout).unwrap();
    assert_eq!(parsed["mode"], "direct");
    assert_eq!(parsed["target_type"], "PosixPath");
    assert_eq!(parsed["target"], "/tmp/out");
    assert_eq!(parsed["color_type"], "Color");
    assert_eq!(parsed["color"], "blue");
    assert_eq!(parsed["strict"], false);
    assert_eq!(parsed["verbose"], 2);

    // 5. Passthrough command forwards raw argv verbatim
    let pass_out = Command::new(clapshim_bin())
        .env("PYTHONPATH", tmp.path())
        .args(["run", manifest_path.to_str().unwrap(), "legacy", "--flag"])
        .output()
        .unwrap();
    assert!(pass_out.status.success());
    let parsed: Value = serde_json::from_slice(&pass_out.stdout).unwrap();
    assert_eq!(parsed["mode"], "passthrough");
    assert_eq!(parsed["argv"], json!(["mytool", "legacy", "--flag"]));

    // 6. Native static & dynamic shell completions + --show-completion interception
    let comp_out = Command::new(clapshim_bin())
        .args(["completions", manifest_path.to_str().unwrap(), "zsh"])
        .output()
        .unwrap();
    assert!(comp_out.status.success());
    let comp_str = String::from_utf8_lossy(&comp_out.stdout);
    assert!(comp_str.contains("#compdef mytool"));
    assert!(comp_str.contains("build"));

    let dyn_hook = Command::new(clapshim_bin())
        .args([
            "completions",
            manifest_path.to_str().unwrap(),
            "zsh",
            "--dynamic",
        ])
        .output()
        .unwrap();
    assert!(dyn_hook.status.success());
    assert!(String::from_utf8_lossy(&dyn_hook.stdout).contains("COMPLETE=zsh mytool"));

    let dyn_live = Command::new(clapshim_bin())
        .env("COMPLETE", "zsh")
        .args(["run", manifest_path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(dyn_live.status.success());
    assert!(String::from_utf8_lossy(&dyn_live.stdout).contains("compdef"));

    let show_comp = Command::new(clapshim_bin())
        .args([
            "run",
            manifest_path.to_str().unwrap(),
            "--",
            "--show-completion",
            "zsh",
        ])
        .output()
        .unwrap();
    assert!(show_comp.status.success());
    assert!(String::from_utf8_lossy(&show_comp.stdout).contains("#compdef mytool"));

    // 7. Standalone codegen
    let gen_dir = tmp.path().join("standalone");
    let gen_out = Command::new(clapshim_bin())
        .args([
            "compile",
            manifest_path.to_str().unwrap(),
            "--out",
            gen_dir.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(gen_out.status.success());
    assert!(gen_dir.join("Cargo.toml").is_file());
    assert!(gen_dir.join("manifest.json").is_file());
    assert!(gen_dir.join("src").join("main.rs").is_file());
}

#[cfg(unix)]
#[test]
fn multicall_symlink_and_staleness_fallback() {
    let tmp = TempDir::new().unwrap();
    let bin_dir = tmp.path().join("bin");
    let share_dir = tmp.path().join("share").join("clapshim");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&share_dir).unwrap();

    let mod_path = write_demo_python_module(tmp.path());
    let manifest = build_test_manifest(tmp.path(), &mod_path);
    std::fs::write(
        share_dir.join("mytool.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();

    let link_path = bin_dir.join("mytool");
    std::os::unix::fs::symlink(clapshim_bin(), &link_path).unwrap();

    // Symlink invocation hits direct dispatch
    let out = Command::new(&link_path)
        .env("PYTHONPATH", tmp.path())
        .args(["build", "dist"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let parsed: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["mode"], "direct");
    assert_eq!(parsed["strict"], true);

    // Mutate watched Python file -> staleness check falls back to passthrough automatically!
    std::thread::sleep(Duration::from_millis(20));
    let mut src = std::fs::read_to_string(&mod_path).unwrap();
    src.push_str("\n# touched\n");
    std::fs::write(&mod_path, src).unwrap();

    let stale_out = Command::new(&link_path)
        .env("PYTHONPATH", tmp.path())
        .args(["build", "dist"])
        .output()
        .unwrap();
    assert!(stale_out.status.success());
    let parsed: Value = serde_json::from_slice(&stale_out.stdout).unwrap();
    assert_eq!(parsed["mode"], "passthrough");
    assert_eq!(parsed["argv"], json!([link_path, "build", "dist"]));
}
