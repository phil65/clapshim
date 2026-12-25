//! Defaults that a program takes from the environment (`default=os.environ.get("DEMO_TOKEN")`).

#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use clapshim::manifest::{DispatchSpec, Manifest};
use serde_json::{Value, json};
use tempfile::TempDir;

/// A folder with the wrapped command `demo` of a fake Python, which "exports" `params`.
struct Demo(TempDir);

impl Demo {
    /// Wraps the command with `DEMO_TOKEN=from-env`.
    fn wrap(params: Value) -> Self {
        let demo = Self(TempDir::new().unwrap());
        std::fs::create_dir(demo.path("bin")).unwrap();
        let manifest = json!({
            "schema_version": 1,
            "name": "demo",
            "python": "python3",
            "entrypoint": {"module": "demo", "attr": "main"},
            "command": {
                "name": "demo",
                "subcommands": {"push": {
                    "name": "push",
                    "dispatch": {"mode": "direct", "module": "demo", "qualname": "push"},
                    "params": params,
                }},
            },
        });
        std::fs::write(demo.path("export"), manifest.to_string()).unwrap();
        let python = demo.path("python");
        let export = "#!/bin/sh\n[ \"$1\" = -m ] || { echo \"original $2 $3\"; exit; }\n\
                      while [ \"$1\" != -o ]; do shift; done\n\
                      cat \"${0%/*}/export\" > \"$2\"; ls -l \"$2\" > \"${0%/*}/mode\"\n";
        demo.write_executable("python", export);
        demo.write_executable("bin/demo", &format!("#!{}\n", python.display()));
        let out = demo.clapshim(&["wrap", "demo", "--bin-dir", "bin"]);
        assert!(out.status.success(), "{out:?}");
        demo
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn write_executable(&self, name: &str, content: &str) {
        std::fs::write(self.path(name), content).unwrap();
        std::fs::set_permissions(self.path(name), PermissionsExt::from_mode(0o755)).unwrap();
    }

    fn clapshim(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_clapshim"))
            .args(args)
            .current_dir(self.0.path())
            .env("DEMO_TOKEN", "from-env")
            .env("DEMO_ROOT", std::env::temp_dir())
            .output()
            .unwrap()
    }

    fn manifest_path(&self) -> PathBuf {
        self.path("share/clapshim/demo.json")
    }

    fn push(&self) -> clapshim::manifest::CommandSpec {
        let manifest = Manifest::load(&self.manifest_path()).unwrap();
        manifest.command.subcommands["push"].clone()
    }

    fn help(&self) -> String {
        let manifest = self.manifest_path();
        let out = self.clapshim(&["run", manifest.to_str().unwrap(), "--", "push", "--help"]);
        String::from_utf8(out.stdout).unwrap()
    }
}

#[test]
fn a_default_from_the_environment_stays_there() {
    // Failed before the fix: the manifest and the help had the value from the time of the wrap
    let demo = Demo::wrap(json!([
        {"name": "token", "opts": ["--token"], "nargs": 1, "default": "from-env", "required": true,
         "help": "the token (default: from-env), not from-envy"},
        {"name": "tags", "opts": ["--tag"], "nargs": 1, "multiple": true,
         "default": ["a", "from-env"]},
    ]));
    let text = std::fs::read_to_string(demo.manifest_path()).unwrap();
    assert!(
        !text.replace("from-envy", "").contains("from-env"),
        "{text}"
    );
    let push = demo.push();
    assert!(!push.params[0].required);
    let DispatchSpec::Passthrough { reason } = push.dispatch else {
        panic!("{:?}", push.dispatch);
    };
    assert_eq!(
        reason.unwrap(),
        "default of parameter 'token' is the value of $DEMO_TOKEN"
    );
    let help = demo.help();
    assert!(
        help.contains("the token (default: $DEMO_TOKEN), not from-envy"),
        "{help}"
    );
}

#[test]
fn other_defaults_are_kept() {
    // Also an existing folder, like `Path.cwd()`
    let root = std::env::temp_dir();
    let demo = Demo::wrap(json!([
        {"name": "name", "opts": ["--name"], "nargs": 1, "default": "from-env-2"},
        {"name": "jobs", "opts": ["--jobs"], "nargs": 1, "default": 4},
        {"name": "root", "opts": ["--root"], "nargs": 1, "default": root},
    ]));
    let push = demo.push();
    assert!(matches!(push.dispatch, DispatchSpec::Direct { .. }));
    let defaults: Vec<_> = push.params.into_iter().map(|p| p.default).collect();
    assert_eq!(
        defaults,
        [Some(json!("from-env-2")), Some(json!(4)), Some(json!(root))]
    );
}

#[test]
fn only_the_finished_manifest_is_readable_for_others() {
    let demo = Demo::wrap(json!([]));
    let export = std::fs::read_to_string(demo.path("mode")).unwrap();
    assert!(export.starts_with("-rw-------"), "{export}");
    // The same as for other new files
    let mode = |name: &str| std::fs::metadata(demo.path(name)).unwrap().permissions();
    assert_eq!(mode("share/clapshim/demo.json"), mode("export"));
}
