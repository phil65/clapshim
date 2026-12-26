use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, ExitCode};

use serde_json::{Map, Value};

use crate::manifest::{Error, Manifest, Result};
use crate::shebang::Python;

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

// Runs the renamed original script under the name of the command. `runpy.run_path()` would set
// `sys.argv[0]` to the path of the file.
const SCRIPT_SNIPPET: &str = r#"
def _script():
    global __file__, _script
    import os, sys
    del _script
    __file__ = sys.argv[1]
    del sys.argv[:2]
    if not getattr(sys.flags, "safe_path", False):
        sys.path[0] = os.path.dirname(os.path.realpath(__file__))
    with open(__file__, "rb") as file:
        return compile(file.read(), __file__, "exec", dont_inherit=True)
exec(_script())
"#;

// Direct dispatch calls a Click / Typer callback; it mirrors their standalone mode: the
// return value is ignored (exit 0) and their exceptions end in their exit code and message
// instead of a traceback. In Cyclopts, the application decides what happens with a return value
// (by default it's printed or the exit code), so these programs run as a whole.
const DIRECT_DISPATCH_SNIPPET: &str = r#"
import sys
if not getattr(sys.flags, "safe_path", False) and sys.path and sys.path[0] == "":
    del sys.path[0]
import errno, importlib, importlib.util, inspect, json, pathlib
mod_name, qualname, raw_kwargs, raw_coercions, app_module, app_attr = sys.argv[1:7]
sys.argv = sys.argv[7:]
kwargs = json.loads(raw_kwargs)
coercions = json.loads(raw_coercions)

def _load(module, path):
    obj = importlib.import_module(module)
    for part in path.split("."):
        obj = getattr(obj, part)
    return obj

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
        return _load(emod, equal)(val)
    return val

def _load_app():
    try:
        return _load(app_module, app_attr)
    except Exception:
        return None

def _is_from(obj, *frameworks):
    return any(cls.__module__.partition(".")[0] in frameworks for cls in type(obj).__mro__)

def _run_program():
    raise SystemExit(_load(app_module, app_attr)())

def _has_same_types(first, second):
    """Whether a value has the type of another one, and a list also its item types"""
    if type(first) is not type(second):
        return False
    return not isinstance(first, list) or {*map(type, first)} <= {*map(type, second)}

def _value_if_not_given(func, name, value, tag, is_checked):
    """The default of a parameter that wasn't given; if only the program knows it, it runs.

    `value` is the default at the time of `clapshim wrap`, in the form that the function gets it.
    It can be outdated (`root: Path = Path.cwd()`), or have been None (then it's False or `[]`).
    With `is_checked`, the framework also checks or changes the value (ranges and choices).
    """
    try:
        param = inspect.signature(func, eval_str=True).parameters[name]
    except Exception:
        _run_program()
    default = param.default
    options = [default, *getattr(param.annotation, "__metadata__", ())]
    options = [obj for obj in options if type(obj).__module__ == "typer.models"]
    if options and default is options[0]:  # `tags = typer.Option(None)`
        default = default.default
    is_missing = default is inspect.Parameter.empty
    # Typer calls a function given as the default, and converts what it returns
    if default is ... or callable(default) and not is_missing or options and is_missing:
        _run_program()
    if tag.startswith("list:") and isinstance(default, str):
        _run_program()
    try:
        default = default if is_missing else _coerce(default, tag)
    except Exception:  # Another spelling of a choice, or a default that Click doesn't use
        _run_program()
    if default == value:
        return value
    # Click passes its own value (`()`), whatever default the function has. Typer passes that
    # default, and needs an annotation for a list.
    is_empty = is_missing or default is not None and not default
    is_unknown = param.annotation is inspect.Parameter.empty and not options
    if value == [] and (is_empty or is_unknown):
        return value
    if options or any(cls.__module__ == "typer.main" for cls in type(_load_app()).__mro__):
        if is_missing:
            return value
        # Typer converts and checks the others
        if default is None or not is_checked and _has_same_types(default, value):
            return default
    _run_program()

def _run_cyclopts_app():
    if "cyclopts" not in sys.modules:
        # A module with commands of Typer or Click: loading the whole application takes time
        typer = sys.modules.get("typer", object())
        values = [*getattr(func, "__globals__", {}).values()]
        if any(value is typer or _is_from(value, "typer", "click") for value in values):
            return
        if importlib.util.find_spec("cyclopts") is None:
            return
    app = _load_app()
    if app is not None and "cyclopts" in sys.modules and not _is_from(app, "typer", "click"):
        raise SystemExit(app())

class _ClosedPipe:
    """Click's `PacifyFlushWrapper`: no error for the closed pipe when Python exits"""
    def __init__(self, stream):
        self.stream = stream

    def flush(self):
        try:
            self.stream.flush()
        except BrokenPipeError:
            pass

    def __getattr__(self, name):
        return getattr(self.stream, name)

def _is_a(exc, name):
    # Typer has its own copies of Click's exceptions since 0.26
    modules = ("click.exceptions", "typer.exceptions", "typer._click.exceptions")
    classes = (getattr(sys.modules.get(module), name, None) for module in modules)
    return isinstance(exc, tuple(cls for cls in classes if cls is not None))

def _rich_utils(app):
    core = sys.modules.get("typer.core")
    has_rich = getattr(core, "HAS_RICH", getattr(core, "rich", None))
    if has_rich and getattr(app, "rich_markup_mode", "rich") is not None:
        return importlib.import_module("typer.rich_utils")
    return None

def _exit_code(exc):
    """The exit code for an exception, after its message; None if it isn't handled"""
    if _is_a(exc, "Exit"):
        return exc.exit_code
    if isinstance(exc, OSError) and exc.errno == errno.EPIPE:
        sys.stdout, sys.stderr = _ClosedPipe(sys.stdout), _ClosedPipe(sys.stderr)
        return 1
    is_interrupt = isinstance(exc, (EOFError, KeyboardInterrupt))
    if not (is_interrupt or _is_a(exc, "Abort") or _is_a(exc, "ClickException")):
        return None
    app = _load_app()
    is_typer = _is_from(app, "typer") or "typer.main" in sys.modules and not _is_from(app, "click")
    if is_typer and isinstance(exc, KeyboardInterrupt):
        return 130
    rich_utils = _rich_utils(app) if is_typer else None
    if _is_a(exc, "ClickException"):
        rich_utils.rich_format_error(exc) if rich_utils else exc.show()
        return exc.exit_code
    if is_interrupt:
        print(file=sys.stderr)
    rich_utils.rich_abort_error() if rich_utils else print("Aborted!", file=sys.stderr)
    return 1

try:
    func = _load(mod_name, qualname)
except Exception:
    if not app_module:
        raise
    func = None
if func is None:
    # The program imports the module of the application first, and this one can depend on that. If
    # there's another reason, the program shows the error.
    _run_program()
_run_cyclopts_app()
for k, tag in coercions.items():
    if k in kwargs:
        source, _, inner = tag.partition(":")
        is_given = source not in ("default", "checked")
        tag = tag if is_given else inner
        kwargs[k] = _coerce(kwargs[k], tag)
        if not is_given and app_module:
            kwargs[k] = _value_if_not_given(func, k, kwargs[k], tag, source == "checked")
try:
    func(**kwargs)
except (Exception, KeyboardInterrupt) as exc:
    code = _exit_code(exc)
    if code is None:
        raise
    raise SystemExit(code)
"#;

/// Execute the original Python CLI entrypoint verbatim with the raw `argv`.
///
/// If the manifest has no `entrypoint` module/attr (e.g. an opaque script wrapped via
/// `--from-help`), executes `original_script` directly instead.
pub fn exec_passthrough<S: AsRef<OsStr>>(manifest: &Manifest, raw_args: &[S]) -> Result<ExitCode> {
    if manifest.entrypoint.module.is_empty() || manifest.entrypoint.attr.is_empty() {
        if let Some(script) = &manifest.original_script {
            return exec_original(Path::new(script), &manifest.name, raw_args);
        }
        return Err(Error::Message(format!(
            "manifest for '{}' has no entrypoint module/attr or original_script for passthrough execution",
            manifest.name
        )));
    }
    let mut cmd = ProcessCommand::new(&manifest.python);
    cmd.args(&manifest.python_options)
        .arg("-c")
        .arg(PASSTHROUGH_SNIPPET)
        .arg(&manifest.entrypoint.module)
        .arg(&manifest.entrypoint.attr)
        .arg(program_path(&manifest.name))
        .args(raw_args);
    run_or_exec(cmd)
}

/// Execute the original script `.demo.clapshim-orig` as `demo`: usage texts and the completion
/// scripts of Click have the name in `sys.argv[0]`.
pub fn exec_original<S: AsRef<OsStr>>(
    script: &Path,
    name: &str,
    raw_args: &[S],
) -> Result<ExitCode> {
    let program = program_path(name);
    let mut cmd = match Python::of(script) {
        Some(python) => {
            let mut cmd = python.command();
            cmd.arg("-c").arg(SCRIPT_SNIPPET).arg(script).arg(program);
            cmd
        }
        None => {
            let mut cmd = ProcessCommand::new(script);
            #[cfg(unix)]
            std::os::unix::process::CommandExt::arg0(&mut cmd, program);
            cmd
        }
    };
    cmd.args(raw_args);
    run_or_exec(cmd)
}

/// The longest JSON for direct dispatch. Linux allows 128 KiB for a single argument, however long
/// the command line may be; Windows allows 32767 characters for all of them.
const MAX_KWARGS_LEN: usize = if cfg!(windows) { 8 * 1024 } else { 100_000 };

/// `sys.argv[0]` of the original console script: the path it was started with, which the shell
/// has looked up on the `PATH`.
fn program_path(name: &str) -> OsString {
    let path = PathBuf::from(std::env::args_os().next().unwrap_or_default());
    let is_name = path.components().count() == 1;
    let path = match path.file_name().and_then(OsStr::to_str) {
        None => return OsString::from(name),
        Some(name) if is_name => crate::wrap::find_command_in_path(name).unwrap_or(path),
        Some(_) => path,
    };
    // console scripts drop the ending of `demo.exe`
    let path = match path.extension() {
        Some(ext) if cfg!(windows) && ext.eq_ignore_ascii_case("exe") => path.with_extension(""),
        _ => path,
    };
    match path.file_name() {
        Some(called) if called != "clapshim" => path.into(),
        _ => OsString::from(name), // `clapshim run`
    }
}

/// Execute a direct-dispatch-eligible leaf function directly, skipping CLI framework parsing.
/// The program sees `raw_args` in `sys.argv`. With the coercion `default:TAG`, a parameter wasn't
/// given and gets the default of the function; the one in `kwargs` can be outdated. `checked:TAG` is
/// the same for a parameter with a range or choices, which only the program checks. Falls back to
/// [`exec_passthrough`] if `kwargs` are too long for a command line.
pub fn exec_direct<S: AsRef<OsStr>>(
    manifest: &Manifest,
    raw_args: &[S],
    module: &str,
    qualname: &str,
    kwargs: &Map<String, Value>,
    coercions: &BTreeMap<String, String>,
) -> Result<ExitCode> {
    let kwargs_json = serde_json::to_string(kwargs)?;
    let coercions_json = serde_json::to_string(coercions)?;
    if kwargs_json.len() > MAX_KWARGS_LEN {
        return exec_passthrough(manifest, raw_args);
    }
    let mut cmd = ProcessCommand::new(&manifest.python);
    cmd.args(&manifest.python_options)
        .arg("-c")
        .arg(DIRECT_DISPATCH_SNIPPET)
        .arg(module)
        .arg(qualname)
        .arg(kwargs_json)
        .arg(coercions_json)
        .arg(&manifest.entrypoint.module)
        .arg(&manifest.entrypoint.attr)
        .arg(program_path(&manifest.name))
        .args(raw_args);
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
        // `ExitCode` only has 8 bits: 256 would be a success
        std::process::exit(status.code().unwrap_or(1))
    }
}
