use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::process::{Command as ProcessCommand, ExitCode};

use serde_json::{Map, Value};

use crate::manifest::{Error, Manifest, Result};

// Both snippets first drop the working directory that `python -c` puts in front of
// `sys.path` (unless safe-path mode already omits it): a console script never imports from
// the cwd, and a stray `json.py` there must not replace the stdlib or the CLI's own modules.
const PASSTHROUGH_SNIPPET: &str = r#"
import sys
if not getattr(sys.flags, "safe_path", False) and sys.path and sys.path[0] == "":
    del sys.path[0]
import importlib
mod_name, attr_path = sys.argv[1], sys.argv[2]
sys.argv = sys.argv[3:]
obj = importlib.import_module(mod_name)
for part in attr_path.split("."):
    obj = getattr(obj, part)
# Like the generated console script: `sys.exit(main())`
raise SystemExit(obj())
"#;

// Direct dispatch calls a Click / Typer callback; it mirrors Click's standalone mode: the
// return value is ignored (exit 0) and Click's exceptions end in their exit code and message
// instead of a traceback.
const DIRECT_DISPATCH_SNIPPET: &str = r#"
import sys
if not getattr(sys.flags, "safe_path", False) and sys.path and sys.path[0] == "":
    del sys.path[0]
import importlib, json, pathlib
mod_name, qualname, raw_kwargs, raw_coercions = sys.argv[1:5]
kwargs = json.loads(raw_kwargs)
coercions = json.loads(raw_coercions)

def _coerce(val, tag):
    if val is None:
        return None
    if tag == "path":
        return pathlib.Path(val)
    if tag.startswith("list:"):
        inner = tag[5:]
        return [_coerce(item, inner) for item in val]
    if tag.startswith("enum:"):
        _, emod, equal = tag.split(":", 2)
        cls = importlib.import_module(emod)
        for part in equal.split("."):
            cls = getattr(cls, part)
        return cls(val)
    return val

for k, tag in coercions.items():
    if k in kwargs:
        kwargs[k] = _coerce(kwargs[k], tag)

obj = importlib.import_module(mod_name)
for part in qualname.split("."):
    obj = getattr(obj, part)
try:
    obj(**kwargs)
except (EOFError, KeyboardInterrupt):
    print(file=sys.stderr)
    print("Aborted!", file=sys.stderr)
    raise SystemExit(1)
except Exception as exc:
    click_exc = sys.modules.get("click.exceptions")
    if click_exc is None:
        raise
    if isinstance(exc, click_exc.Exit):
        raise SystemExit(exc.exit_code)
    if isinstance(exc, click_exc.Abort):
        print("Aborted!", file=sys.stderr)
        raise SystemExit(1)
    if isinstance(exc, click_exc.ClickException):
        exc.show()
        raise SystemExit(exc.exit_code)
    raise
"#;

/// Execute the original Python CLI entrypoint verbatim with the raw `argv`.
///
/// If the manifest has no `entrypoint` module/attr (e.g. an opaque script wrapped via
/// `--from-help`), executes `original_script` directly instead.
pub fn exec_passthrough<S: AsRef<OsStr>>(manifest: &Manifest, raw_args: &[S]) -> Result<ExitCode> {
    if manifest.entrypoint.module.is_empty() || manifest.entrypoint.attr.is_empty() {
        if let Some(script) = &manifest.original_script {
            let mut cmd = ProcessCommand::new(script);
            cmd.args(raw_args);
            return run_or_exec(cmd);
        }
        return Err(Error::Message(format!(
            "manifest for '{}' has no entrypoint module/attr or original_script for passthrough execution",
            manifest.name
        )));
    }
    let mut cmd = ProcessCommand::new(&manifest.python);
    cmd.arg("-c")
        .arg(PASSTHROUGH_SNIPPET)
        .arg(&manifest.entrypoint.module)
        .arg(&manifest.entrypoint.attr)
        .arg(&manifest.name)
        .args(raw_args);
    run_or_exec(cmd)
}

/// Execute a direct-dispatch-eligible leaf function directly, skipping CLI framework parsing.
pub fn exec_direct(
    manifest: &Manifest,
    module: &str,
    qualname: &str,
    kwargs: &Map<String, Value>,
    coercions: &BTreeMap<String, String>,
) -> Result<ExitCode> {
    let kwargs_json = serde_json::to_string(kwargs)?;
    let coercions_json = serde_json::to_string(coercions)?;
    let mut cmd = ProcessCommand::new(&manifest.python);
    cmd.arg("-c")
        .arg(DIRECT_DISPATCH_SNIPPET)
        .arg(module)
        .arg(qualname)
        .arg(kwargs_json)
        .arg(coercions_json);
    run_or_exec(cmd)
}

fn run_or_exec(mut cmd: ProcessCommand) -> Result<ExitCode> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        Err(Error::Io(err))
    }
    #[cfg(not(unix))]
    {
        let status = cmd.status()?;
        let code = status.code().unwrap_or(1) as u8;
        Ok(ExitCode::from(code))
    }
}
