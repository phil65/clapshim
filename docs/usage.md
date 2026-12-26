# Usage

--8<-- "README.md:usage"

## What `wrap` changes

For a command `mknodes` in `BIN` (the folder it is found in):

| Path | |
|---|---|
| `BIN/mknodes` | a symlink to `clapshim` (a copy on Windows) |
| `BIN/.mknodes.clapshim-orig` | the original script |
| `BIN/../share/clapshim/mknodes.json` | the manifest: options, subcommands, how to run each |

`clapshim unwrap` moves the script back and deletes the manifest.

The CLI is inspected with its own Python. If that is older than 3.14, or no supported CLI object is found,
the manifest is made from the `--help` output instead; `--app module:attr` names the object when it is not
found on its own.

## What happens on a call

1. If a watched source file has changed since `wrap`, the call goes to Python unchanged.
2. Calls that only the program itself can parse go to Python as well: without a subcommand, with an option
   like `--version` that the program handles before all others, with an option given twice or its name
   shortened, with a value that starts with `-`, with arguments on both sides of an option, or if an option takes
   its value or default from an environment variable. The manifest and `--help` don't contain such a default.
3. `--help` and wrong arguments are answered without Python, also `--version` if the program has no such
   option itself.
4. A valid command is run by Python, either directly (only the function's module is imported and the
   function is called) or through the original entry point. A default that is computed on import, like
   `Path.cwd()`, is the one of the call. If only the framework knows a default, as with Click's options, the
   call goes through the entry point.

If the manifest can't be read, for example because another version of clapshim has written it, the original
script runs and a message names the `clapshim refresh` call that repairs it.

`clapshim list --verbose` shows which way each subcommand takes, and why one is passed through:

```console
$ clapshim list --verbose
demoapp              1.2.3      fresh   (1 direct, 1 passthrough)
  ctx                      passthrough  (extra framework parameter 'ctx')
  hello                    direct       -> demoapp:hello
```

`clapshim wrap --no-direct` always uses the original entry point.

!!! note
    Only the files that define the commands are watched, and none with `--from-help`.
    Run `clapshim refresh` after upgrading a wrapped package.

## Environment variables

--8<-- "README.md:environment"

`CLAPSHIM_PASSTHROUGH`, `CLAPSHIM_NO_STALE_CHECK` and `CLAPSHIM_DEBUG` are on as soon as they are set,
whatever the value. With `CLAPSHIM_PASSTHROUGH`, help and argument errors still come from clapshim.
